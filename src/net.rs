//! Connexion au serveur (azalea) et compte Microsoft, sur un runtime tokio à part.

use azalea::auth::cache::ExpiringValue;
use azalea::auth::AccessTokenResponse;
use azalea::protocol::packets::game::ClientboundGamePacket;
use azalea::{Account, Client, Event};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Default)]
pub struct NetState {
    pub status: String,
    /// Étape de la connexion en cours (TCP, chiffrement, configuration…), pour les messages.
    pub phase: &'static str,
    pub client: Option<Client>,
    pub connected: bool,
    pub chat: VecDeque<crate::rich::Line>,
    /// Sections à remailler (x, y, z en coordonnées de section).
    pub dirty_blocks: Vec<[i32; 3]>,
    pub chunks_loaded: Vec<[i32; 2]>,
    pub chunks_unloaded: Vec<[i32; 2]>,
    /// Le monde a changé (connexion, réapparition, dimension) : tout jeter.
    pub world_reset: bool,
    /// Nombre de paquets Login reçus (1 + changements de serveur derrière un proxy).
    pub logins: u32,
    /// Code de connexion Microsoft à afficher.
    pub ms_code: Option<(String, String)>,
    pub ms_logged: Option<String>,
    /// Sections dont la lumière a changé : (chunk x, index de section brut, chunk z).
    pub light_dirty: Vec<[i32; 3]>,
    /// Blocs modifiés dont la lumière est à recalculer (avec l'heure de réception).
    pub light_changes: Vec<([i32; 3], std::time::Instant)>,
    /// Heure du monde (ticks de l'horloge principale), son débit et l'instant de réception.
    pub day_time: Option<(u64, f32, std::time::Instant)>,
    /// Resource packs proposés par le serveur (azalea répond « accepté » tout seul).
    pub pack_requests: Vec<crate::serverpack::PackRequest>,
    /// Retraits de packs demandés par le serveur (None = tous).
    pub pack_pops: Vec<Option<String>>,
    /// Texte au-dessus et au-dessous de la liste des joueurs (Tab).
    pub tab_header: String,
    pub sounds: Vec<SoundReq>,
    pub tab_footer: String,
    /// Entités d'affichage (ModelEngine, hologrammes…) et montures.
    pub displays: crate::display::Tracker,
    /// Barres de boss, dans l'ordre d'arrivée (comme le LinkedHashMap du jeu).
    pub boss_bars: Vec<(uuid::Uuid, BossBar)>,
    /// Message au-dessus de la hotbar et heure de réception.
    pub action_bar: Option<(crate::rich::Line, std::time::Instant)>,
    pub titles: Titles,
}

pub struct BossBar {
    pub name: crate::rich::Line,
    /// Progression affichée avant le dernier changement, cible et heure du changement
    /// (le jeu glisse de l'une à l'autre en 100 ms).
    pub from: f32,
    pub to: f32,
    pub set: std::time::Instant,
    /// Couleur (0 rose … 6 blanc) et découpage (0 continu, 1-4 : 6, 10, 12, 20 crans).
    pub color: u8,
    pub overlay: u8,
}

impl BossBar {
    pub fn progress(&self) -> f32 {
        let t = (self.set.elapsed().as_secs_f32() / 0.1).clamp(0.0, 1.0);
        self.from + (self.to - self.from) * t
    }
}

/// Titre et sous-titre (durées en ticks, comme le jeu).
pub struct Titles {
    pub title: Option<crate::rich::Line>,
    pub subtitle: Option<crate::rich::Line>,
    pub fade_in: u32,
    pub stay: u32,
    pub fade_out: u32,
    /// Début de l'affichage du titre en cours.
    pub start: Option<std::time::Instant>,
}

impl Default for Titles {
    fn default() -> Self {
        Titles { title: None, subtitle: None, fade_in: 10, stay: 70, fade_out: 20, start: None }
    }
}

/// Son demandé par le serveur : événement (ou état de bloc cassé), lieu ou entité source.
pub struct SoundReq {
    pub name: String,
    pub pos: Option<[f64; 3]>,
    pub entity: Option<i32>,
    /// LevelEvent 2001 : état du bloc cassé.
    pub broken: Option<u32>,
    pub volume: f32,
    pub pitch: f32,
}

pub type Shared = Arc<Mutex<NetState>>;

/// Ce qu'on a vu pendant la phase de configuration (diagnostic, code de conduite à accepter).
/// À part de NetState : rempli depuis l'ECS, lu par l'interface.
pub struct ConfigInfo {
    pub seen: Vec<&'static str>,
    /// Paquets envoyés par nous pendant la connexion (login + configuration).
    pub sent: Vec<&'static str>,
    /// Code de conduite envoyé par le serveur, en attente de la réponse du joueur.
    pub code_of_conduct: Option<String>,
}

pub static CONFIG: Mutex<ConfigInfo> = Mutex::new(ConfigInfo { seen: Vec::new(), sent: Vec::new(), code_of_conduct: None });

#[derive(Serialize, Deserialize, Default)]
struct AuthCache {
    refresh_token: String,
    name: String,
}

type LocalJob = Box<dyn FnOnce() -> std::pin::Pin<Box<dyn std::future::Future<Output = ()>>> + Send>;

pub struct Net {
    pub rt: tokio::runtime::Runtime,
    pub state: Shared,
    data: PathBuf,
    /// Thread réseau : azalea lance sa boucle ECS avec `spawn_local`, il lui faut un `LocalSet` qui tourne en continu.
    local: tokio::sync::mpsc::UnboundedSender<LocalJob>,
}

fn spawn_local_thread() -> tokio::sync::mpsc::UnboundedSender<LocalJob> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<LocalJob>();
    std::thread::Builder::new()
        .name("reseau".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime réseau");
            let local = tokio::task::LocalSet::new();
            local.block_on(&rt, async move {
                while let Some(job) = rx.recv().await {
                    tokio::task::spawn_local(job());
                }
            });
        })
        .expect("thread réseau");
    tx
}

impl Net {
    pub fn new(data: PathBuf) -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime tokio");
        let state = Shared::default();
        if let Ok(s) = std::fs::read(data.join("auth.json")) {
            if let Ok(a) = serde_json::from_slice::<AuthCache>(&s) {
                if !a.refresh_token.is_empty() {
                    state.lock().ms_logged = Some(a.name);
                }
            }
        }
        Net { rt, state, data, local: spawn_local_thread() }
    }

    fn auth_path(&self) -> PathBuf {
        self.data.join("auth.json")
    }

    /// Lance la connexion Microsoft par code (le code s'affiche à l'écran).
    pub fn microsoft_login(&self) {
        let st = self.state.clone();
        let path = self.auth_path();
        self.rt.spawn(async move {
            let http = reqwest::Client::new();
            st.lock().status = "Demande d'un code Microsoft…".into();
            let code = match azalea::auth::get_ms_link_code(&http, None, None).await {
                Ok(c) => c,
                Err(e) => {
                    st.lock().status = format!("Erreur Microsoft : {e}");
                    return;
                }
            };
            st.lock().ms_code = Some((code.verification_uri.clone(), code.user_code.clone()));
            let tok = match azalea::auth::get_ms_auth_token(&http, code, None).await {
                Ok(t) => t,
                Err(e) => {
                    let mut s = st.lock();
                    s.ms_code = None;
                    s.status = format!("Connexion Microsoft échouée : {e}");
                    return;
                }
            };
            st.lock().ms_code = None;
            match Account::with_microsoft_access_token(tok.clone()).await {
                Ok(acc) => {
                    let cache = AuthCache { refresh_token: tok.data.refresh_token.clone(), name: acc.username().to_string() };
                    let _ = std::fs::write(&path, serde_json::to_vec(&cache).unwrap_or_default());
                    let mut s = st.lock();
                    s.ms_logged = Some(cache.name.clone());
                    s.status = format!("Connecté en tant que {}", cache.name);
                }
                Err(e) => st.lock().status = format!("Compte Minecraft introuvable : {e}"),
            }
        });
    }

    pub fn logout(&self) {
        let _ = std::fs::remove_file(self.auth_path());
        self.state.lock().ms_logged = None;
    }

    /// Rejoint un serveur. `offline_name` : pseudo hors ligne (serveurs en offline-mode).
    pub fn connect(&self, address: String, offline_name: Option<String>) {
        let st = self.state.clone();
        let path = self.auth_path();
        if let Some(c) = st.lock().client.take() {
            c.disconnect();
        }
        let _ = self.local.send(Box::new(move || Box::pin(async move {
            let account = match offline_name {
                Some(n) => Account::offline(&n),
                None => match microsoft_account(&path).await {
                    Ok(a) => a,
                    Err(e) => {
                        st.lock().status = format!("Compte Microsoft : {e}");
                        return;
                    }
                },
            };
            st.lock().status = format!("Recherche de {address}…");
            let resolved = match resolve(address.trim()).await {
                Ok(r) => r,
                Err(e) => {
                    log::warn!("résolution de {address} : {e}");
                    st.lock().status = e;
                    return;
                }
            };
            log::info!("{address} -> {}", resolved.socket);
            crate::diag::clear();
            crate::diag::trace(true);
            {
                let mut c = CONFIG.lock();
                c.seen.clear();
                c.sent.clear();
                c.code_of_conduct = None;
            }
            {
                let mut s = st.lock();
                s.phase = "connexion TCP";
                s.status = format!("Connexion à {address} ({})…", resolved.socket);
            }
            let (client, mut rx) = match Client::join(account, &resolved).await {
                Ok(v) => v,
                Err(e) => {
                    st.lock().status = format!("Adresse invalide : {e}");
                    return;
                }
            };
            // Si rien ne répond (pare-feu, mauvais port), on le dit au lieu de rester bloqué.
            {
                let st2 = st.clone();
                let sock = resolved.socket;
                tokio::task::spawn_local(async move {
                    // 40 s sans avancer ; le délai repart tant que le code de conduite attend le joueur.
                    let mut left = 40;
                    while left > 0 {
                        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                        if CONFIG.lock().code_of_conduct.is_some() {
                            left = 40;
                        } else {
                            left -= 1;
                        }
                    }
                    let mut s = st2.lock();
                    if s.status.starts_with("Connexion à") {
                        s.status = stuck_message(s.phase, &sock.to_string(), crate::diag::last());
                    }
                });
            }
            {
                let mut s = st.lock();
                s.client = Some(client.clone());
                s.world_reset = true;
            }
            // Les packs proposés pendant la configuration n'arrivent pas en événement : on
            // ajoute un système à l'ECS du client pour les relever (avant la fin de la connexion).
            {
                use azalea::app::Update;
                use azalea::ecs::message::MessageReader;
                use azalea::ecs::query::Has;
                use azalea::packet::config::ReceiveConfigPacketEvent;
                use azalea::protocol::packets::config::ClientboundConfigPacket;
                use azalea::protocol::packets::ProtocolPacket;
                use azalea::ecs::schedule::Schedules;
                use azalea::ecs::system::Query;
                use azalea::packet::game::ResourcePackEvent;
                let st2 = st.clone();
                let sys = move |mut ev: MessageReader<ResourcePackEvent>, profiles: Query<&azalea::player::GameProfileComponent>| {
                    for e in ev.read() {
                        log::info!("pack proposé par le serveur : {} (obligatoire : {})", e.url, e.required);
                        // Le jeu officiel s'identifie (pseudo, UUID) : CraftEngine & co refusent sinon.
                        let (user, uuid) = profiles
                            .get(e.entity)
                            .map(|p| (p.name.clone(), p.uuid.simple().to_string()))
                            .unwrap_or_default();
                        st2.lock().pack_requests.push(crate::serverpack::PackRequest { id: e.id.to_string(), url: e.url.clone(), hash: e.hash.clone(), user, uuid });
                    }
                };
                // Suivi de l'étape : azalea ne prévient qu'à l'entrée dans le monde (Login), et
                // une authentification Mojang ratée est seulement journalisée.
                let st3 = st.clone();
                let entity = client.entity;
                let phase = move |q: Query<(
                    Has<azalea::join::CreateConnectionTask>,
                    Has<azalea::packet::login::InLoginState>,
                    Has<azalea::login::AuthTask>,
                    Has<azalea::login::IsAuthenticated>,
                    Has<azalea::InConfigState>,
                    Has<azalea::InGameState>,
                )>| {
                    crate::diag::beat();
                    let Ok((tcp, login, auth, authed, config, game)) = q.get(entity) else { return };
                    let phase = if tcp {
                        "connexion TCP"
                    } else if auth {
                        "authentification Mojang"
                    } else if config {
                        "configuration"
                    } else if login && authed {
                        "chiffrement"
                    } else if login {
                        "identification"
                    } else if game {
                        "entrée dans le monde"
                    } else {
                        return;
                    };
                    // try_lock : le jeu peut tenir NetState en lisant l'ECS ; attendre ici bloquerait tout.
                    let Some(mut s) = st3.try_lock() else { return };
                    if s.phase != phase && s.status.starts_with("Connexion à") {
                        s.phase = phase;
                        if let Some(i) = s.status.rfind(')') {
                            s.status.truncate(i + 1);
                            s.status += &format!(" : {phase}…");
                        }
                    }
                    // Échec d'authentification : azalea abandonne sans rien dire, le serveur finira
                    // par couper ; on l'affiche tout de suite.
                    if authed && login && s.status.starts_with("Connexion à") {
                        if let Some(e) = crate::diag::last().filter(|e| e.contains("authentication")) {
                            s.status = format!("Authentification Mojang refusée : {e}");
                        }
                    }
                };
                // Paquets de configuration : relevé pour le diagnostic, et code de conduite
                // (azalea l'ignore, alors que le serveur attend qu'on l'accepte pour continuer).
                let cfg_sys = move |mut ev: MessageReader<ReceiveConfigPacketEvent>| {
                    for e in ev.read() {
                        if e.entity != entity {
                            continue;
                        }
                        let mut c = CONFIG.lock();
                        c.seen.push(e.packet.name());
                        if c.seen.len() > 40 {
                            c.seen.remove(0);
                        }
                        if let ClientboundConfigPacket::CodeOfConduct(p) = &*e.packet {
                            log::info!("code de conduite reçu ({} caractères)", p.code_of_conduct.len());
                            c.code_of_conduct = Some(p.code_of_conduct.clone());
                        }
                    }
                };
                let mut ecs = client.ecs.write();
                {
                    let mut schedules = ecs.resource_mut::<Schedules>();
                    schedules.add_systems(Update, sys);
                    schedules.add_systems(Update, cfg_sys);
                    schedules.add_systems(Update, phase);
                }
                // Ce qu'on envoie, pour voir qui attend qui si la connexion se bloque.
                use azalea::ecs::prelude::On;
                use azalea::packet::config::SendConfigPacketEvent;
                use azalea::packet::login::SendLoginPacketEvent;
                let sent = |name: &'static str| {
                    let mut c = CONFIG.lock();
                    c.sent.push(name);
                    if c.sent.len() > 40 {
                        c.sent.remove(0);
                    }
                };
                ecs.add_observer(move |e: On<SendConfigPacketEvent>| {
                    if e.sent_by == entity {
                        sent(e.packet.name());
                    }
                });
                ecs.add_observer(move |e: On<SendLoginPacketEvent>| {
                    if e.sent_by == entity {
                        sent(e.packet.name());
                    }
                });
            }
            while let Some(ev) = rx.recv().await {
                handle_event(&st, ev);
            }
            crate::diag::trace(false);
            let mut s = st.lock();
            s.connected = false;
            s.client = None;
        })));
    }

    /// Réponse au code de conduite du serveur : accepter le fait continuer, refuser déconnecte.
    pub fn answer_code_of_conduct(&self, accept: bool) {
        CONFIG.lock().code_of_conduct = None;
        if !accept {
            self.disconnect();
            return;
        }
        let client = self.state.lock().client.clone();
        if let Some(c) = client {
            use azalea::packet::config::SendConfigPacketEvent;
            use azalea::protocol::packets::config::ServerboundAcceptCodeOfConduct;
            log::info!("code de conduite accepté");
            c.ecs.write().trigger(SendConfigPacketEvent::new(c.entity, ServerboundAcceptCodeOfConduct));
        }
    }

    pub fn disconnect(&self) {
        let mut s = self.state.lock();
        if let Some(c) = s.client.take() {
            c.disconnect();
        }
        s.connected = false;
        s.world_reset = true;
    }
}

/// Message affiché quand la connexion n'aboutit pas, selon l'étape où elle s'est arrêtée.
fn stuck_message(phase: &str, sock: &str, err: Option<String>) -> String {
    let detail = err.map(|e| format!(" Détail : {e}")).unwrap_or_default();
    match phase {
        "connexion TCP" => format!(
            "Pas de réponse de {sock} : serveur éteint, mauvais port, ou réseau (Wi-Fi) qui bloque ce port.{detail}"
        ),
        "authentification Mojang" => format!("Authentification Mojang trop longue (session.minecraft.net).{detail}"),
        "configuration" => {
            let mut seen = CONFIG.lock().seen.clone();
            seen.dedup();
            let last = seen.iter().rev().take(6).rev().copied().collect::<Vec<_>>().join(", ");
            let sent = CONFIG.lock().sent.join(", ");
            let (recv_n, sent_n, lines) = crate::diag::trace_dump(5);
            let lines: Vec<String> = lines.iter().map(|l| l.chars().take(80).collect()).collect();
            let ecs = match (crate::diag::panic_msg(), crate::diag::since_beat()) {
                (Some(p), _) => format!("Moteur réseau PLANTÉ : {}\n", p.chars().take(300).collect::<String>()),
                (None, Some(s)) if s > 2 => format!("Moteur réseau figé depuis {s} s.\n"),
                (None, Some(_)) => "Moteur réseau actif.\n".to_string(),
                (None, None) => "Moteur réseau jamais passé.\n".to_string(),
            };
            let last = if last.is_empty() { "aucun".to_string() } else { last };
            format!(
                "Connexion bloquée à l'étape « configuration » avec {sock}.{detail}\n{}\n{ecs}\
                 Reçus : {recv_n} paquets bruts ; config : {last}.\n\
                 Envoyés ({sent_n} bruts) : {sent}.\n{}",
                crate::diag::startup(),
                lines.join("\n")
            )
        }
        _ => format!("Connexion bloquée à l'étape « {phase} » avec {sock}.{detail}"),
    }
}

/// Résout l'adresse comme le jeu officiel : enregistrement SRV si le port n'est pas donné,
/// puis A/AAAA. Le résolveur d'azalea (hickory) lit /etc/resolv.conf, absent sur Android :
/// en secours on passe par le résolveur du système (getaddrinfo), en préférant l'IPv4.
async fn resolve(address: &str) -> Result<azalea::protocol::address::ResolvedAddr, String> {
    use azalea::protocol::address::{ResolvedAddr, ServerAddr};
    use std::time::Duration;
    if address.is_empty() {
        return Err("Adresse vide".into());
    }
    let server = ServerAddr::try_from(address).map_err(|_| format!("Adresse invalide : « {address} » (forme attendue : hôte ou hôte:port)"))?;
    let via_azalea = tokio::time::timeout(Duration::from_secs(6), ResolvedAddr::new(server.clone())).await;
    match via_azalea {
        Ok(Ok(r)) => return Ok(r),
        Ok(Err(e)) => log::warn!("résolveur azalea : {e}"),
        Err(_) => log::warn!("résolveur azalea : délai dépassé"),
    }
    let found = tokio::time::timeout(Duration::from_secs(10), tokio::net::lookup_host((server.host.as_str(), server.port)))
        .await
        .map_err(|_| format!("Impossible de trouver {} (DNS sans réponse)", server.host))?
        .map_err(|e| format!("Impossible de trouver {} : {e}", server.host))?
        .collect::<Vec<_>>();
    let socket = found
        .iter()
        .find(|a| a.is_ipv4())
        .or(found.first())
        .copied()
        .ok_or_else(|| format!("Aucune adresse IP pour {}", server.host))?;
    Ok(ResolvedAddr { server, socket })
}

async fn microsoft_account(path: &PathBuf) -> anyhow::Result<Account> {
    let raw = std::fs::read(path).map_err(|_| anyhow::anyhow!("pas encore connecté (bouton Compte Microsoft)"))?;
    let mut cache: AuthCache = serde_json::from_slice(&raw)?;
    let http = reqwest::Client::new();
    let tok: ExpiringValue<AccessTokenResponse> =
        azalea::auth::refresh_ms_auth_token(&http, &cache.refresh_token, None, None).await?;
    cache.refresh_token = tok.data.refresh_token.clone();
    let _ = std::fs::write(path, serde_json::to_vec(&cache)?);
    Ok(Account::with_microsoft_access_token(tok).await?)
}

fn push_chat(s: &mut NetState, line: String) {
    push_chat_rich(s, crate::rich::text(line, 0xFFFFFF));
}

fn push_chat_rich(s: &mut NetState, line: crate::rich::Line) {
    log::info!("[chat] {}", crate::rich::plain(&line));
    s.chat.push_back(line);
    while s.chat.len() > 100 {
        s.chat.pop_front();
    }
}

fn handle_event(st: &Shared, ev: Event) {
    let mut s = st.lock();
    if let Event::Packet(p) = &ev {
        s.displays.packet(p);
    }
    match ev {
        Event::Login => {
            crate::diag::trace(false);
            s.status = "Connecté".into();
        }
        Event::Spawn => {
            s.connected = true;
            s.status.clear();
        }
        Event::Chat(m) => push_chat_rich(&mut s, crate::rich::line(&m.message(), 0xFFFFFF)),
        Event::ReceiveChunk(p) => s.chunks_loaded.push([p.x, p.z]),
        Event::Disconnect(reason) => {
            let r = reason.map(|r| r.to_string()).unwrap_or_default();
            s.status = format!("Déconnecté : {r}");
            s.connected = false;
            // comme Hud.onDisconnected du jeu (pas au changement de monde)
            s.boss_bars.clear();
            s.action_bar = None;
            s.titles = Titles::default();
            push_chat(&mut s, format!("Déconnecté : {r}"));
        }
        Event::ConnectionFailed(e) => {
            s.status = format!("Connexion impossible : {e}");
            s.connected = false;
        }
        Event::Death(_) => push_chat(&mut s, "Vous êtes mort, réapparition…".into()),
        Event::Packet(p) => match &*p {
            ClientboundGamePacket::BlockUpdate(b) => {
                let (x, y, z) = (b.pos.x, b.pos.y, b.pos.z);
                mark_block(&mut s, x, y, z);
                s.light_changes.push(([x, y, z], std::time::Instant::now()));
            }
            ClientboundGamePacket::SectionBlocksUpdate(b) => {
                let sp = &b.section_pos;
                let now = std::time::Instant::now();
                for st in &b.states {
                    let p = [sp.x * 16 + st.pos.x as i32, sp.y * 16 + st.pos.y as i32, sp.z * 16 + st.pos.z as i32];
                    s.light_changes.push((p, now));
                }
                for dx in -1..=1 {
                    for dy in -1..=1 {
                        for dz in -1..=1 {
                            s.dirty_blocks.push([sp.x + dx, sp.y + dy, sp.z + dz]);
                        }
                    }
                }
            }
            ClientboundGamePacket::ForgetLevelChunk(f) => {
                crate::light::remove(f.pos.x, f.pos.z);
                s.chunks_unloaded.push([f.pos.x, f.pos.z]);
            }
            ClientboundGamePacket::LevelChunkWithLight(c) => {
                crate::light::remove(c.x, c.z);
                crate::light::apply(c.x, c.z, &c.light_data);
            }
            ClientboundGamePacket::LightUpdate(l) => {
                if std::env::var_os("RC_DEBUG").is_some() {
                    let lit: usize = l.light_data.block_updates.iter().map(|a| a.iter().filter(|b| **b != 0).count()).sum();
                    eprintln!(
                        "[light] {} {} block_mask={:?} sky_mask={:?} block_arrays={} octets_non_nuls={lit}",
                        l.x, l.z, l.light_data.block_y_mask, l.light_data.sky_y_mask, l.light_data.block_updates.len()
                    );
                }
                for i in crate::light::apply(l.x, l.z, &l.light_data) {
                    s.light_dirty.push([l.x, i as i32, l.z]);
                }
            }
            ClientboundGamePacket::SetTime(t) => {
                if std::env::var_os("RC_DEBUG").is_some() && !t.clock_updates.is_empty() {
                    eprintln!("[time] game={} clocks={:?}", t.game_time, t.clock_updates);
                }
                // Le paquet périodique arrive sans horloge : on garde la dernière connue (elle avance d'elle-même).
                // L'horloge de l'Overworld a le plus petit identifiant.
                if let Some((_, c)) = t.clock_updates.iter().min_by_key(|(k, _)| **k) {
                    s.day_time = Some((c.total_ticks, c.rate, std::time::Instant::now()));
                }
            }
            ClientboundGamePacket::Sound(p) => {
                let pos = Some([p.x as f64 / 8.0, p.y as f64 / 8.0, p.z as f64 / 8.0]);
                s.sounds.push(SoundReq { name: sound_name(&p.sound), pos, entity: None, broken: None, volume: p.volume, pitch: p.pitch });
            }
            ClientboundGamePacket::SoundEntity(p) => {
                s.sounds.push(SoundReq { name: sound_name(&p.sound), pos: None, entity: Some(p.id.0), broken: None, volume: p.volume, pitch: p.pitch });
            }
            ClientboundGamePacket::LevelEvent(e) if e.event_type == 2001 => {
                let pos = Some([e.pos.x as f64 + 0.5, e.pos.y as f64 + 0.5, e.pos.z as f64 + 0.5]);
                s.sounds.push(SoundReq { name: String::new(), pos, entity: None, broken: Some(e.data), volume: 1.0, pitch: 0.8 });
            }
            ClientboundGamePacket::TabList(t) => {
                s.tab_header = t.header.to_string();
                s.tab_footer = t.footer.to_string();
            }
            ClientboundGamePacket::BossEvent(b) => boss_event(&mut s, b),
            ClientboundGamePacket::SetActionBarText(t) => {
                s.action_bar = Some((crate::rich::line(&t.text, 0xFFFFFF), std::time::Instant::now()));
            }
            ClientboundGamePacket::SetTitleText(t) => {
                s.titles.title = Some(crate::rich::line(&t.text, 0xFFFFFF));
                s.titles.start = Some(std::time::Instant::now());
            }
            ClientboundGamePacket::SetSubtitleText(t) => s.titles.subtitle = Some(crate::rich::line(&t.text, 0xFFFFFF)),
            ClientboundGamePacket::SetTitlesAnimation(a) => {
                let t = &mut s.titles;
                (t.fade_in, t.stay, t.fade_out) = (a.fade_in, a.stay, a.fade_out);
                if t.title.is_some() {
                    t.start = Some(std::time::Instant::now());
                }
            }
            ClientboundGamePacket::ClearTitles(c) => {
                let t = &mut s.titles;
                (t.title, t.subtitle, t.start) = (None, None, None);
                if c.reset_times {
                    *t = Titles::default();
                }
            }
            ClientboundGamePacket::ResourcePackPop(p) => {
                s.pack_pops.push(p.id.map(|u| u.to_string()));
            }
            ClientboundGamePacket::Respawn(_) | ClientboundGamePacket::Login(_) => {
                if matches!(&*p, ClientboundGamePacket::Login(_)) {
                    s.logins += 1;
                    log::info!("nouveau monde (Login n°{})", s.logins);
                    s.tab_header.clear();
                    s.tab_footer.clear();
                }
                crate::light::clear();
                s.displays.clear();
                s.world_reset = true;
                s.day_time = None;
            }
            _ => {}
        },
        _ => {}
    }
}

fn boss_event(s: &mut NetState, b: &azalea::protocol::packets::game::c_boss_event::ClientboundBossEvent) {
    use azalea::protocol::packets::game::c_boss_event::Operation;
    let now = std::time::Instant::now();
    let pos = s.boss_bars.iter().position(|(id, _)| *id == b.id);
    match (&b.operation, pos) {
        (Operation::Add(a), _) => {
            let bar = BossBar {
                name: crate::rich::line(&a.name, 0xFFFFFF),
                from: a.progress,
                to: a.progress,
                set: now,
                color: a.style.color as u8,
                overlay: a.style.overlay as u8,
            };
            match pos {
                Some(i) => s.boss_bars[i].1 = bar,
                None => s.boss_bars.push((b.id, bar)),
            }
        }
        (Operation::Remove, Some(i)) => {
            s.boss_bars.remove(i);
        }
        (Operation::UpdateProgress(p), Some(i)) => {
            let bar = &mut s.boss_bars[i].1;
            bar.from = bar.progress();
            bar.to = *p;
            bar.set = now;
        }
        (Operation::UpdateName(n), Some(i)) => s.boss_bars[i].1.name = crate::rich::line(n, 0xFFFFFF),
        (Operation::UpdateStyle(st), Some(i)) => {
            let bar = &mut s.boss_bars[i].1;
            (bar.color, bar.overlay) = (st.color as u8, st.overlay as u8);
        }
        _ => {}
    }
}

fn sound_name(h: &azalea::registry::Holder<azalea::registry::builtin::SoundEvent, azalea::core::sound::CustomSound>) -> String {
    match h {
        azalea::registry::Holder::Reference(e) => e.to_str().to_string(),
        azalea::registry::Holder::Direct(c) => c.sound_id.to_string(),
    }
}

fn mark_block(s: &mut NetState, x: i32, y: i32, z: i32) {
    let (sx, sy, sz) = (x.div_euclid(16), y.div_euclid(16), z.div_euclid(16));
    s.dirty_blocks.push([sx, sy, sz]);
    let (lx, ly, lz) = (x.rem_euclid(16), y.rem_euclid(16), z.rem_euclid(16));
    if lx == 0 { s.dirty_blocks.push([sx - 1, sy, sz]) }
    if lx == 15 { s.dirty_blocks.push([sx + 1, sy, sz]) }
    if ly == 0 { s.dirty_blocks.push([sx, sy - 1, sz]) }
    if ly == 15 { s.dirty_blocks.push([sx, sy + 1, sz]) }
    if lz == 0 { s.dirty_blocks.push([sx, sy, sz - 1]) }
    if lz == 15 { s.dirty_blocks.push([sx, sy, sz + 1]) }
}
