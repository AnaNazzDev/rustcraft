//! État du jeu, indépendant de la fenêtre : écrans, contrôles, caméra,
//! file de maillage.

use crate::assets::{self, Resources};
use crate::atlas::Atlas;
use crate::mesh::{mesh_section, BlockRegistry, MeshData, Neighborhood};
use crate::models::{self, ModelBaker};
use crate::net::Net;
use crate::render::DispMeshes;
use crate::render::{Camera, Renderer};
use crate::ui::{self, Rect, Ui, UiAtlas};
use azalea::block::BlockState;
use azalea::{SprintDirection, WalkDirection};
use glam::{IVec3, Vec2, Vec3};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Instant;

#[derive(Serialize, Deserialize, Clone)]
pub struct Config {
    pub address: String,
    pub offline_name: String,
    pub render_distance: i32,
    pub sensitivity: f32,
}

impl Default for Config {
    fn default() -> Self {
        Config { address: "localhost".into(), offline_name: "Ana".into(), render_distance: 8, sensitivity: 0.25 }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Screen {
    Loading,
    Menu,
    Game,
    Chat,
    Pause,
    /// Inventaire du joueur ou conteneur ouvert par le serveur (coffre, four…).
    Inventory,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Field {
    Address,
    Offline,
    Chat,
}

/// Ligne de la liste des joueurs.
struct TabEntry {
    name: String,
    skin: crate::skins::Skin,
    latency: i32,
    spectator: bool,
}

pub struct Loaded {
    pub reg: Arc<BlockRegistry>,
    pub res: Arc<Resources>,
    pub ui: UiAtlas,
}

/// Rôle d'un doigt posé sur l'écran.
#[derive(Clone, Debug)]
enum Touch {
    Look { start: Instant, sx: f32, sy: f32, lx: f32, ly: f32, moved: bool, mining: bool },
    Dpad,
    Button(String),
    Ignore,
}

#[derive(Default)]
pub struct Keys {
    pub forward: bool,
    pub back: bool,
    pub left: bool,
    pub right: bool,
    pub jump: bool,
    pub sneak: bool,
    pub sprint: bool,
    pub mine: bool,
}

type MeshJob = ([i32; 3], Arc<parking_lot::RwLock<azalea::world::World>>, Vec3);

pub struct Game {
    pub data: PathBuf,
    pub cfg: Config,
    pub net: Net,
    pub screen: Screen,
    pub loading: Arc<Mutex<String>>,
    loaded_rx: mpsc::Receiver<anyhow::Result<Loaded>>,
    pub loaded: Option<Loaded>,
    ui_uploaded: bool,
    boot_ui: UiAtlas,
    boot_uploaded: bool,
    // Resource packs du serveur
    server_packs: Vec<(String, PathBuf)>,
    pack_downloads: usize,
    pack_done_tx: mpsc::Sender<(String, anyhow::Result<PathBuf>)>,
    pack_done_rx: mpsc::Receiver<(String, anyhow::Result<PathBuf>)>,
    pack_status: Arc<Mutex<Option<String>>>,
    skins: crate::skins::Skins,
    icons: Mutex<crate::icons::Icons>,
    /// Modèles 3D des entités d'affichage et leur atlas.
    dmodels: crate::display::Models,
    /// Liste des joueurs affichée (Tab maintenu, ou bouton tactile).
    pub show_tab: bool,
    sound: crate::sound::Sounds,
    /// Bloc visé au dernier tour et case de pose (pour les sons de casse et de pose).
    last_hit: Option<(azalea::BlockPos, BlockState, azalea::BlockPos, BlockState)>,
    /// Distance parcourue au sol depuis le dernier bruit de pas.
    step_dist: (f32, Vec3),
    /// Skin du joueur local (personnage de l'inventaire).
    my_skin: Option<crate::skins::Skin>,
    tab: Vec<TabEntry>,
    packs_dirty: bool,
    reloading: bool,
    // Saisie
    focus: Option<Field>,
    shift: bool,
    chat_text: String,
    pub touch_mode: bool,
    touches: HashMap<u64, Touch>,
    dpad: (f32, f32),
    pub keys: Keys,
    zones: Vec<(String, Rect)>,
    pub yaw: f32,
    pub pitch: f32,
    slot: u8,
    /// Dernière position du pointeur (souris ou doigt), pour l'objet tenu dans l'inventaire.
    pub pointer: (f32, f32),
    /// Mode de clic tactile dans l'inventaire : 0 normal, 1 moitié (clic droit), 2 rapide (maj+clic).
    inv_mode: u8,
    /// Case dont l'infobulle est affichée en tactile (mode « ? »).
    inv_info: Option<usize>,
    /// Nom de l'objet en main et moment où il a changé (affiché 2 s au-dessus du hotbar).
    held_name: Mutex<(String, Instant)>,
    /// L'écran d'inventaire a été ouvert par le serveur (coffre…).
    inv_server: bool,
    // Monde
    anchor: Option<Vec3>,
    pending: HashSet<[i32; 3]>,
    in_flight: HashSet<[i32; 3]>,
    /// Sections en file qu'on peut mailler tout de suite (à portée, lumière reçue).
    pending_ready: usize,
    job_tx: mpsc::Sender<MeshJob>,
    done_rx: mpsc::Receiver<([i32; 3], Option<MeshData>)>,
    pos_prev: Vec3,
    pos_cur: Vec3,
    /// Couleur du ciel du biome courant (fondu).
    sky_base: Vec3,
    pos_time: Instant,
    /// Suivi des autres entités : position interpolée et balancement des membres.
    ents: HashMap<azalea::ecs::entity::Entity, EntTrack>,
    last_frame: Instant,
    fps: f32,
    sent_dir: (f32, f32),
    last_walk: (WalkDirection, bool),
    pub status_override: Option<String>,
    reg_slot: Arc<Mutex<Option<Arc<BlockRegistry>>>>,
}

impl Game {
    pub fn new(data: PathBuf) -> Game {
        std::fs::create_dir_all(data.join("resourcepacks")).ok();
        let cfg: Config = std::fs::read(data.join("config.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let net = Net::new(data.clone());
        let sound = crate::sound::Sounds::new(data.clone(), net.rt.handle().clone());
        let loading = Arc::new(Mutex::new("Préparation…".to_string()));
        let (tx, loaded_rx) = mpsc::channel();
        let (pack_done_tx, pack_done_rx) = mpsc::channel();
        {
            let data = data.clone();
            let loading = loading.clone();
            let handle = net.rt.handle().clone();
            std::thread::spawn(move || {
                let r = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| load_assets(&data, &loading, &handle, &[]))) {
                    Ok(r) => r,
                    Err(p) => {
                        let m = p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
                        Err(anyhow::anyhow!("plantage : {m}"))
                    }
                };
                if let Err(e) = &r {
                    log::error!("chargement : {e:#}");
                    *loading.lock() = format!("Erreur : {e:#}");
                }
                let _ = tx.send(r);
            });
        }
        // Fils de maillage.
        let (job_tx, job_rx) = mpsc::channel::<MeshJob>();
        let (done_tx, done_rx) = mpsc::channel();
        let job_rx = Arc::new(Mutex::new(job_rx));
        let reg_slot: Arc<Mutex<Option<Arc<BlockRegistry>>>> = Arc::new(Mutex::new(None));
        let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).saturating_sub(2).clamp(1, 4);
        for _ in 0..workers {
            let rx = job_rx.clone();
            let tx = done_tx.clone();
            let reg_slot = reg_slot.clone();
            std::thread::spawn(move || loop {
                let job = { rx.lock().recv() };
                let Ok((key, world, anchor)) = job else { break };
                let reg = reg_slot.lock().clone();
                let Some(reg) = reg else {
                    let _ = tx.send((key, None));
                    continue;
                };
                let nb = {
                    let w = world.read();
                    Neighborhood::gather(&reg, &w, key[0], key[1], key[2])
                };
                let origin = Vec3::new(key[0] as f32, key[1] as f32, key[2] as f32) * 16.0 - anchor;
                let mesh = nb.map(|nb| mesh_section(&reg, &nb, origin)).unwrap_or_default();
                if tx.send((key, Some(mesh))).is_err() {
                    break;
                }
            });
        }
        let now = Instant::now();
        let g = Game {
            data,
            cfg,
            net,
            sound,
            last_hit: None,
            step_dist: (0.0, Vec3::ZERO),
            screen: Screen::Loading,
            loading,
            loaded_rx,
            loaded: None,
            ui_uploaded: false,
            boot_ui: UiAtlas::basic(),
            boot_uploaded: false,
            server_packs: Vec::new(),
            pack_downloads: 0,
            pack_done_tx,
            pack_done_rx,
            pack_status: Arc::new(Mutex::new(None)),
            skins: Default::default(),
            icons: Default::default(),
            dmodels: Default::default(),
            show_tab: false,
            my_skin: None,
            tab: Vec::new(),
            packs_dirty: false,
            reloading: false,
            focus: None,
            shift: false,
            chat_text: String::new(),
            touch_mode: cfg!(target_os = "android"),
            touches: HashMap::new(),
            dpad: (0.0, 0.0),
            keys: Keys::default(),
            zones: Vec::new(),
            yaw: 0.0,
            pitch: 0.0,
            slot: 0,
            pointer: (0.0, 0.0),
            inv_mode: 0,
            inv_info: None,
            held_name: Mutex::new((String::new(), Instant::now())),
            inv_server: false,
            anchor: None,
            pending: HashSet::new(),
            in_flight: HashSet::new(),
            pending_ready: 0,
            job_tx,
            done_rx,
            pos_prev: Vec3::ZERO,
            pos_cur: Vec3::ZERO,
            sky_base: Vec3::new(0.47, 0.65, 1.0),
            ents: HashMap::new(),
            pos_time: now,
            last_frame: now,
            fps: 0.0,
            sent_dir: (f32::NAN, f32::NAN),
            last_walk: (WalkDirection::None, false),
            status_override: None,
            reg_slot,
        };
        g
    }

    pub fn save_config(&self) {
        let _ = std::fs::write(self.data.join("config.json"), serde_json::to_vec_pretty(&self.cfg).unwrap_or_default());
    }

    pub fn connect(&mut self, offline: bool) {
        self.save_config();
        let name = offline.then(|| self.cfg.offline_name.clone());
        self.net.connect(self.cfg.address.clone(), name);
        self.anchor = None;
        self.screen = Screen::Game;
        self.focus = None;
    }

    fn client(&self) -> Option<azalea::Client> {
        self.net.state.lock().client.clone()
    }

    // ------------------------------------------------------------------
    // Monde et maillage
    // ------------------------------------------------------------------

    /// Ciel et lumière du jour d'après l'heure du serveur (formules du jeu) : [r, g, b, lumière du ciel].
    /// Heure du jour (ticks) et angle céleste du jeu (0 = midi, 0,5 = minuit).
    fn day_now(&self) -> Option<(f64, f32)> {
        let (ticks, rate, at) = self.net.state.lock().day_time?;
        let t = ticks as f64 + at.elapsed().as_secs_f64() * 20.0 * rate as f64;
        let d = (t / 24000.0 - 0.25).rem_euclid(1.0);
        let e = 0.5 - (d * std::f64::consts::PI).cos() / 2.0;
        Some((t, ((d * 2.0 + e) / 3.0) as f32))
    }

    /// Soleil et lune (comme le jeu : soleil de 30 et lune de 20 à 100 blocs, la lune change de phase chaque nuit).
    fn celestial(&self, atlas: &crate::ui::UiAtlas, far: f32) -> Vec<crate::mesh::Vertex> {
        let Some((t, angle)) = self.day_now() else { return Vec::new() };
        let a = angle * std::f32::consts::TAU;
        // Le soleil se lève à l'est (+X) et passe au zénith à midi.
        let dir = Vec3::new(-a.sin(), a.cos(), 0.0);
        let side = Vec3::new(a.cos(), a.sin(), 0.0);
        let dist = (far * 0.5).min(100.0);
        let phase = ((t / 24000.0).floor() as i64).rem_euclid(8) as usize;
        let moons = ["full_moon", "waning_gibbous", "third_quarter", "waning_crescent", "new_moon", "waxing_crescent", "first_quarter", "waxing_gibbous"];
        let mut out = Vec::new();
        // Étoiles (1500, comme le jeu), visibles la nuit, tournant avec le ciel.
        let star = ((1.0 - (a.cos() * 2.0 + 0.25)).clamp(0.0, 1.0)).powi(2) * 0.5;
        if let (true, Some(uv)) = (star > 0.0, atlas.uv("white")) {
            let al = (star * 255.0) as u8;
            let (ca, sa) = (a.cos(), a.sin());
            let rot = |v: Vec3| Vec3::new(v.x * ca - v.y * sa, v.x * sa + v.y * ca, v.z);
            for &(d, size, spin) in stars() {
                let u = rot(d.any_orthonormal_vector());
                let w = rot(d).cross(u);
                let (u, w) = (u * spin.cos() + w * spin.sin(), w * spin.cos() - u * spin.sin());
                let k = size * dist / 100.0;
                let c = rot(d) * dist;
                for q in [c - u * k - w * k, c + u * k - w * k, c + u * k + w * k, c - u * k + w * k] {
                    out.push(crate::mesh::Vertex { pos: q.to_array(), uv: [(uv[0] + uv[2]) / 2.0, (uv[1] + uv[3]) / 2.0], color: [255, 255, 255, al], light: [0; 4] });
                }
            }
        }
        for (name, d, size) in [("celestial/sun".to_string(), dir, 30.0), (format!("celestial/moon/{}", moons[phase]), -dir, 20.0)] {
            let Some(uv) = atlas.uv(&name) else { continue };
            let k = dist / 100.0 * size;
            let c = d * dist;
            let (s, z) = (side * k, Vec3::Z * k);
            let corners = [c - s - z, c + s - z, c + s + z, c - s + z];
            let uvs = [[uv[0], uv[1]], [uv[2], uv[1]], [uv[2], uv[3]], [uv[0], uv[3]]];
            for i in 0..4 {
                out.push(crate::mesh::Vertex { pos: corners[i].to_array(), uv: uvs[i], color: [255; 4], light: [0; 4] });
            }
        }
        out
    }

    /// Couleur du ciel du biome où se trouve le joueur, avec un fondu (comme les transitions du jeu).
    /// Sons du serveur (position, entité ou bloc cassé) et sons locaux : pas, casse et pose.
    fn update_sounds(&mut self) {
        let reqs = std::mem::take(&mut self.net.state.lock().sounds);
        let Some(client) = self.client() else { return };
        let t = (self.pos_time.elapsed().as_secs_f32() / 0.05).min(1.0);
        let eye = self.pos_prev.lerp(self.pos_cur, t);
        self.sound.listener = (eye, self.yaw);
        let block_name = |st: BlockState| st.to_trait().id().trim_start_matches("minecraft:").to_string();
        let mut entity_pos: HashMap<i32, Vec3> = HashMap::new();
        if reqs.iter().any(|r| r.entity.is_some()) {
            use azalea::core::entity_id::MinecraftEntityId;
            use azalea::entity::Position;
            let mut ecs = client.ecs.write();
            let mut q = ecs.query::<(&MinecraftEntityId, &Position)>();
            for (id, p) in q.iter(&ecs) {
                entity_pos.insert(id.0, Vec3::new(p.x as f32, p.y as f32, p.z as f32));
            }
        }
        for r in reqs {
            let pos = r.pos.map(|p| Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32)).or_else(|| r.entity.and_then(|e| entity_pos.get(&e).copied()));
            if let Some(id) = r.broken {
                if let Ok(st) = BlockState::try_from(id) {
                    let g = crate::sound::block_group(&block_name(st));
                    self.sound.play(&format!("block.{g}.break"), pos, r.volume, r.pitch);
                }
            } else if pos.is_some() || r.entity.is_none() {
                self.sound.play(&r.name, pos, r.volume, r.pitch);
            }
        }
        if self.screen == Screen::Loading || self.screen == Screen::Menu {
            return;
        }
        let Ok(world) = client.world() else { return };
        // Pas : un bruit tous les 1,7 bloc parcourus sur un bloc solide.
        let feet = eye - Vec3::new(0.0, 1.62, 0.0);
        let under = {
            let w = world.read();
            w.get_block_state(azalea::BlockPos::new(feet.x.floor() as i32, (feet.y - 0.2).floor() as i32, feet.z.floor() as i32))
        };
        let (dist, last) = self.step_dist;
        let moved = Vec2::new(self.pos_cur.x - last.x, self.pos_cur.z - last.z).length();
        self.step_dist = (dist, self.pos_cur);
        if let Some(st) = under.filter(|s| !s.is_air()) {
            if moved < 2.0 && !self.keys.sneak {
                let d = dist + moved;
                if d > 1.7 {
                    let g = crate::sound::block_group(&block_name(st));
                    self.sound.play(&format!("block.{g}.step"), Some(feet), 0.15, 1.0);
                    self.step_dist.0 = 0.0;
                } else {
                    self.step_dist.0 = d;
                }
            }
        }
        let hit = client.component::<azalea::interact::pick::HitResultComponent>().ok().and_then(|h| match &**h {
            azalea::core::hit_result::HitResult::Block(b) if !b.miss => Some((b.block_pos, b.block_pos.offset_with_direction(b.direction))),
            _ => None,
        });
        let w = world.read();
        if let Some((pos, old, side, old_side)) = self.last_hit.take() {
            let center = |p: azalea::BlockPos| Some(Vec3::new(p.x as f32 + 0.5, p.y as f32 + 0.5, p.z as f32 + 0.5));
            if let Some(now) = w.get_block_state(pos) {
                if !old.is_air() && now.is_air() {
                    let g = crate::sound::block_group(&block_name(old));
                    self.sound.play(&format!("block.{g}.break"), center(pos), 1.0, 0.8);
                }
            }
            if let Some(now) = w.get_block_state(side) {
                if old_side.is_air() && !now.is_air() {
                    let g = crate::sound::block_group(&block_name(now));
                    self.sound.play(&format!("block.{g}.place"), center(side), 1.0, 0.8);
                }
            }
        }
        if let Some((pos, side)) = hit {
            if let (Some(a), Some(b)) = (w.get_block_state(pos), w.get_block_state(side)) {
                self.last_hit = Some((pos, a, side, b));
            }
        }
    }

    fn update_sky_base(&mut self, dt: f32) {
        let target = (|| {
            let loaded = self.loaded.as_ref()?;
            let world = self.client()?.world().ok()?;
            let w = world.read();
            let p = self.pos_cur.floor().as_ivec3();
            // Moyenne de 5 points (centre + 4 à 8 blocs), pour adoucir les frontières.
            let mut acc = Vec3::ZERO;
            let mut n = 0.0;
            for o in [IVec3::ZERO, IVec3::new(8, 0, 0), IVec3::new(-8, 0, 0), IVec3::new(0, 0, 8), IVec3::new(0, 0, -8)] {
                if let Some(t) = loaded.reg.biome_at(&w, p + o) {
                    acc += Vec3::from_array(t.sky);
                    n += 1.0;
                }
            }
            (n > 0.0).then(|| acc / n)
        })();
        let target = target.unwrap_or(Vec3::new(0.47, 0.65, 1.0));
        let k = 1.0 - (-dt.max(0.0) * 1.5).exp();
        self.sky_base = self.sky_base.lerp(target, k.min(1.0));
    }

    fn sky_now(&self) -> [f32; 4] {
        let base = self.sky_base.to_array();
        let Some((_, angle)) = self.day_now() else {
            return [base[0], base[1], base[2], 1.0];
        };
        let c = (angle * std::f32::consts::TAU).cos();
        // Assombrissement du ciel (getSkyDarken) et couleur du ciel (getSkyColor).
        let dark = (c * 2.0 + 0.2).clamp(0.0, 1.0);
        let sky_light = dark * 0.8 + 0.2;
        let h = (c * 2.0 + 0.5).clamp(0.0, 1.0);
        let k = h * 0.94 + 0.06;
        [base[0] * k, base[1] * k, base[2] * k, sky_light * 0.95 + 0.05]
    }

    /// Entités visibles (sauf soi), positions relatives à `anchor`, interpolées entre deux ticks.
    fn gather_entities(&mut self, anchor: Vec3) -> (Vec<crate::entities::View>, Vec<DispInst>) {
        use azalea::ecs::prelude::{Entity, With, Without};
        use azalea::entity::{dimensions::EntityDimensions, metadata::{Invisible, ItemItem}, Dead, EntityKindComponent, EntityUuid, LocalEntity, LookDirection, Position};
        use azalea::core::entity_id::MinecraftEntityId;
        use azalea::player::GameProfileComponent;
        use azalea::world::WorldName;
        let Some(client) = self.client() else {
            self.ents.clear();
            return (Vec::new(), Vec::new());
        };
        // Montures et durées d'interpolation de position des entités d'affichage (copiées
        // avant de prendre l'ECS).
        let (passengers, posrot) = {
            let st = self.net.state.lock();
            let d = &st.displays;
            (d.passengers.clone(), d.displays.iter().map(|(k, v)| (*k, v.posrot)).collect::<HashMap<i32, i32>>())
        };
        if let Ok(me) = client.component::<GameProfileComponent>() {
            let custom = crate::skins::from_profile(&me.properties);
            let uuid = me.uuid;
            drop(me);
            self.my_skin = custom
                .and_then(|(url, slim)| self.skins.sprite(&url, &self.net.rt, &self.data).map(|sprite| crate::skins::Skin { sprite, slim }))
                .or_else(|| Some(crate::skins::default_for(uuid)));
        }
        let world_arc = client.world().ok();
        let min_y = world_arc.as_ref().map(|w| w.read().chunks.min_y()).unwrap_or(-64);
        let mut ecs = client.ecs.write();
        let me = ecs.get::<WorldName>(client.entity).cloned();
        let mut q = ecs.query_filtered::<
            (Entity, &Position, &EntityKindComponent, &LookDirection, &EntityDimensions, &WorldName, Option<&ItemItem>, Option<&EntityUuid>, Option<&GameProfileComponent>, Option<&MinecraftEntityId>),
            (Without<LocalEntity>, Without<Dead>, With<Position>),
        >();
        // Pour les montures : position (monde), lacet, type et hauteur de chaque entité.
        let mut bodies: HashMap<i32, (Vec3, f32, String, f32)> = HashMap::new();
        let mut slots: HashMap<i32, (bool, usize)> = HashMap::new();
        let mut disps: Vec<DispInst> = Vec::new();
        if let (Some(id), Some(p), Some(look)) = (ecs.get::<MinecraftEntityId>(client.entity), ecs.get::<Position>(client.entity), ecs.get::<LookDirection>(client.entity)) {
            let h = ecs.get::<EntityDimensions>(client.entity).map(|d| d.height).unwrap_or(1.8);
            bodies.insert(id.0, (Vec3::new(p.x as f32, p.y as f32, p.z as f32), look.y_rot(), "player".into(), h));
        }
        self.skins.poll();
        let now = Instant::now();
        let mut seen = Vec::new();
        let mut out = Vec::new();
        for (e, pos, kind, look, dims, world, item, uuid, profile, net_id) in q.iter(&ecs) {
            if Some(world) != me.as_ref() {
                continue;
            }
            let p = Vec3::new(pos.x as f32, pos.y as f32, pos.z as f32);
            if p.distance(self.pos_cur) > self.cfg.render_distance as f32 * 16.0 {
                continue;
            }
            seen.push(e);
            let tr = self.ents.entry(e).or_insert(EntTrack { prev: p, cur: p, at: now, limb: 0.0, amount: 0.0 });
            if tr.cur != p {
                let step = Vec2::new(p.x - tr.cur.x, p.z - tr.cur.z).length();
                tr.prev = if tr.cur.distance(p) > 8.0 { p } else { tr.cur };
                tr.cur = p;
                tr.at = now;
                // Comme le jeu : amplitude = vitesse × 4 (bornée), la phase avance d'autant.
                tr.amount += ((step * 4.0).min(1.0) - tr.amount) * 0.4;
                tr.limb += tr.amount;
            } else if tr.at.elapsed().as_secs_f32() > 0.1 {
                tr.amount *= 0.9;
            }
            // Entités d'affichage : la position glisse sur « teleport_duration » ticks.
            let ticks = net_id.and_then(|i| posrot.get(&i.0)).map(|d| (*d).max(1) as f32).unwrap_or(1.0);
            let t = (tr.at.elapsed().as_secs_f32() / (0.05 * ticks)).min(1.0);
            let ip = tr.prev.lerp(tr.cur, t);
            let light = crate::light::at(ip.x.floor() as i32, (ip.y + 0.5).floor() as i32, ip.z.floor() as i32, min_y);
            let kind = kind.0.to_str().trim_start_matches("minecraft:");
            if let Some(id) = net_id {
                bodies.insert(id.0, (ip, look.y_rot(), kind.to_string(), dims.height));
            }
            if let Some(id) = net_id.filter(|i| posrot.contains_key(&i.0)) {
                slots.insert(id.0, (true, disps.len()));
                disps.push(DispInst { id: id.0, pos: ip - anchor, yaw: look.y_rot(), pitch: look.x_rot(), light });
                continue;
            }
            // Invisibles (support des modèles ModelEngine…), boîtes d'interaction et marqueurs : rien à dessiner.
            if matches!(kind, "interaction" | "marker" | "area_effect_cloud") || ecs.get::<Invisible>(e).is_some_and(|i| i.0) {
                continue;
            }
            if let Some(id) = net_id {
                slots.insert(id.0, (false, out.len()));
            }
            let skin = if kind == "player" {
                let uuid = profile.map(|p| p.uuid).or(uuid.map(|u| **u)).unwrap_or_default();
                let custom = profile.and_then(|p| crate::skins::from_profile(&p.properties));
                custom
                    .and_then(|(url, slim)| self.skins.sprite(&url, &self.net.rt, &self.data).map(|sprite| crate::skins::Skin { sprite, slim }))
                    .or_else(|| Some(crate::skins::default_for(uuid)))
            } else {
                None
            };
            use azalea::entity::metadata::{AbstractAgeableBaby, ChickenVariant, CowVariant, PigVariant, ZombieBaby};
            use azalea::registry::DataRegistry;
            let baby = ecs.get::<AbstractAgeableBaby>(e).is_some_and(|b| b.0) || ecs.get::<ZombieBaby>(e).is_some_and(|b| b.0);
            let variant_id = match kind {
                "pig" => ecs.get::<PigVariant>(e).map(|v| ("minecraft:pig_variant", v.0.protocol_id())),
                "cow" => ecs.get::<CowVariant>(e).map(|v| ("minecraft:cow_variant", v.0.protocol_id())),
                "chicken" => ecs.get::<ChickenVariant>(e).map(|v| ("minecraft:chicken_variant", v.0.protocol_id())),
                _ => None,
            };
            let variant = variant_id.and_then(|(reg, id)| {
                let w = world_arc.as_ref()?.read();
                let entry = w.registries.extra.get(&azalea::Identifier::new(reg))?.map.get_index(id as usize)?.1;
                let tex = entry.string(if baby { "baby_asset_id" } else { "asset_id" })?.to_str();
                let model = entry.string("model").map(|m| m.to_str().into_owned()).unwrap_or_default();
                Some((tex.trim_start_matches("minecraft:").to_string(), model))
            });
            out.push(crate::entities::View {
                kind,
                skin,
                baby,
                variant,
                pos: ip - anchor,
                yaw: look.y_rot(),
                pitch: look.x_rot(),
                width: dims.width,
                height: dims.height,
                limb: tr.limb,
                limb_amount: tr.amount,
                light,
                icon: item.filter(|i| !i.0.is_empty()).map(|i| format!("item:{}", i.0.kind().to_str())),
                seed: (e.to_bits() & 0xFFFF) as f32 * 1.7,
            });
        }
        self.ents.retain(|e, _| seen.contains(e));
        // Passagers : placés sur le point d'attache de leur monture (Entity.positionRider),
        // en plusieurs passes pour les montures elles-mêmes montées.
        for _ in 0..4 {
            let mut moved = false;
            for (veh, list) in &passengers {
                let Some((vp, vyaw, vkind, vh)) = bodies.get(veh).cloned() else { continue };
                let at = vp + crate::display::rotate_attach(crate::display::passenger_attachment(&vkind, vh), vyaw);
                for pid in list {
                    let Some(b) = bodies.get_mut(pid) else { continue };
                    let np = at - crate::display::vehicle_attachment(&b.2);
                    if b.0 != np {
                        b.0 = np;
                        moved = true;
                    }
                }
            }
            if !moved {
                break;
            }
        }
        for (id, (is_disp, i)) in &slots {
            let Some(b) = bodies.get(id) else { continue };
            if *is_disp {
                disps[*i].pos = b.0 - anchor;
            } else {
                out[*i].pos = b.0 - anchor;
            }
        }
        (out, disps)
    }

    fn world_bounds(world: &azalea::world::World) -> (i32, i32) {
        let min = world.chunks.min_y().div_euclid(16);
        let max = (world.chunks.min_y() + world.chunks.height() as i32).div_euclid(16);
        (min, max)
    }

    /// Packs du serveur : téléchargements, retraits, puis rechargement des ressources.
    pub fn server_pack_count(&self) -> usize {
        self.server_packs.len()
    }

    fn update_server_packs(&mut self) {
        let (reqs, pops, connected) = {
            let mut s = self.net.state.lock();
            (std::mem::take(&mut s.pack_requests), std::mem::take(&mut s.pack_pops), s.client.is_some())
        };
        for req in reqs {
            self.server_packs.retain(|(id, _)| *id != req.id);
            self.pack_downloads += 1;
            let (tx, data, status) = (self.pack_done_tx.clone(), self.data.clone(), self.pack_status.clone());
            self.net.rt.spawn(async move {
                let r = crate::serverpack::fetch(&data, &req, |m| *status.lock() = Some(m)).await;
                let _ = tx.send((req.id, r));
            });
        }
        for pop in pops {
            let before = self.server_packs.len();
            match pop {
                Some(id) => self.server_packs.retain(|(i, _)| *i != id),
                None => self.server_packs.clear(),
            }
            self.packs_dirty |= self.server_packs.len() != before;
        }
        // Déconnecté : on revient aux ressources du joueur.
        if !connected && !self.server_packs.is_empty() && self.pack_downloads == 0 {
            self.server_packs.clear();
            self.packs_dirty = true;
        }
        while let Ok((id, res)) = self.pack_done_rx.try_recv() {
            self.pack_downloads = self.pack_downloads.saturating_sub(1);
            match res {
                Ok(path) => {
                    self.server_packs.push((id, path));
                    self.packs_dirty = true;
                }
                Err(e) => {
                    log::warn!("pack du serveur : {e:#}");
                    *self.pack_status.lock() = None;
                    self.net.state.lock().chat.push_back(crate::rich::text(format!("Échec du pack du serveur : {e:#}"), 0xFF5555));
                }
            }
        }
        if self.packs_dirty && self.pack_downloads == 0 && !self.reloading && self.loaded.is_some() {
            self.packs_dirty = false;
            self.reloading = true;
            let paths: Vec<PathBuf> = self.server_packs.iter().map(|(_, p)| p.clone()).collect();
            *self.pack_status.lock() = Some(if paths.is_empty() { "Retour aux ressources du jeu…".into() } else { "Application du pack du serveur…".into() });
            let (data, handle, status) = (self.data.clone(), self.net.rt.handle().clone(), self.pack_status.clone());
            let (tx, rx) = mpsc::channel();
            self.loaded_rx = rx;
            std::thread::spawn(move || {
                let st = Mutex::new(String::new());
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| load_assets(&data, &st, &handle, &paths)))
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("plantage pendant le chargement")));
                if r.is_err() {
                    *status.lock() = None;
                }
                let _ = tx.send(r);
            });
        }
    }

    fn update_world(&mut self, r: &mut Renderer) {
        // Ressources chargées ?
        if let Ok(res) = self.loaded_rx.try_recv() {
            let reload = self.loaded.is_some();
            self.reloading = false;
            match res {
                Ok(l) => {
                    r.set_atlas(&l.reg.atlas.image);
                    *self.reg_slot.lock() = Some(l.reg.clone());
                    self.sound.set_resources(l.res.clone());
                    self.icons.lock().set_resources(l.res.clone());
                    self.dmodels.set_resources(l.res.clone());
                    self.loaded = Some(l);
                    self.ui_uploaded = false;
                    self.skins.mark_all_dirty();
                    if self.screen == Screen::Loading {
                        self.screen = Screen::Menu;
                    }
                    if reload {
                        // Nouvelles textures : tout le terrain est à remailler.
                        self.anchor = None;
                        *self.pack_status.lock() = None;
                    }
                }
                Err(e) if reload => {
                    *self.pack_status.lock() = None;
                    self.net.state.lock().chat.push_back(crate::rich::text(format!("Pack du serveur inutilisable : {e:#}"), 0xFF5555));
                }
                Err(_) => {}
            }
        }
        self.update_server_packs();
        if self.show_tab {
            self.tab = self.build_tab();
        }
        if let Some(l) = &mut self.loaded {
            if self.skins.blit(&mut l.ui) {
                self.ui_uploaded = false;
            }
            let mut icons = self.icons.lock();
            icons.poll();
            if icons.blit(&mut l.ui) {
                self.ui_uploaded = false;
            }
            drop(icons);
            if l.ui.sync_fonts() {
                self.ui_uploaded = false;
            }
            if !self.ui_uploaded {
                r.set_ui_atlas(&l.ui.image);
                self.ui_uploaded = true;
            }
        }

        let client = self.client();
        let (reset, loaded, unloaded, dirty, mut light_dirty, light_changes) = {
            let mut s = self.net.state.lock();
            // On laisse à azalea le temps d'appliquer le changement de bloc avant de relire le monde.
            let ready = |t: &Instant| t.elapsed().as_millis() >= 60;
            let changes: Vec<[i32; 3]> = s.light_changes.iter().filter(|c| ready(&c.1)).map(|c| c.0).collect();
            s.light_changes.retain(|c| !ready(&c.1));
            (
                std::mem::take(&mut s.world_reset),
                std::mem::take(&mut s.chunks_loaded),
                std::mem::take(&mut s.chunks_unloaded),
                std::mem::take(&mut s.dirty_blocks),
                std::mem::take(&mut s.light_dirty),
                changes,
            )
        };
        if reset {
            if let Some(l) = &self.loaded {
                l.reg.reset_biomes();
            }
            r.clear_sections();
            self.pending.clear();
            self.anchor = None;
        }
        let Some(client) = client else { return };
        let Ok(world) = client.world() else { return };

        // Position du joueur, interpolée entre deux ticks.
        if let Ok(p) = client.entity().eye_position() {
            let p = Vec3::new(p.x as f32, p.y as f32, p.z as f32);
            if p != self.pos_cur {
                self.pos_prev = self.pos_cur;
                self.pos_cur = p;
                self.pos_time = Instant::now();
                if self.pos_prev == Vec3::ZERO || self.pos_prev.distance(p) > 8.0 {
                    self.pos_prev = p;
                }
            }
            if self.anchor.is_none() {
                self.anchor = Some(Vec3::new((p.x / 16.0).floor() * 16.0, 0.0, (p.z / 16.0).floor() * 16.0));
                r.clear_sections();
                // Tout ce qui est déjà chargé est à mailler.
                let w = world.read();
                let (ymin, ymax) = Self::world_bounds(&w);
                for c in w.chunks.chunks().iter() {
                    for y in ymin..ymax {
                        self.pending.insert([c.x, y, c.z]);
                    }
                }
            }
        }
        let Some(anchor) = self.anchor else { return };
        let (ymin, ymax) = Self::world_bounds(&world.read());
        if !light_changes.is_empty() {
            if let Some(l) = &self.loaded {
                let w = world.read();
                let (min_y, height) = (w.chunks.min_y(), w.chunks.height() as i32);
                let touched = crate::light::relight(&light_changes, min_y, height, |x, y, z| {
                    let st = w.get_block_state(azalea::BlockPos::new(x, y, z))?;
                    let b = l.reg.get(st);
                    Some((b.emit, b.damp))
                });
                light_dirty.extend(touched);
            }
        }
        for [cx, cz] in loaded {
            for y in ymin..ymax {
                self.pending.insert([cx, y, cz]);
                // les voisins déjà maillés ont une bordure à refaire
                for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    self.pending.insert([cx + dx, y, cz + dz]);
                }
            }
        }
        for [cx, cz] in unloaded {
            r.remove_column(cx, cz);
            self.pending.retain(|k| !(k[0] == cx && k[2] == cz));
        }
        for d in dirty {
            self.pending.insert(d);
        }
        // Lumière modifiée : la section et ses voisines (sommets de bordure lissés).
        for [cx, si, cz] in light_dirty {
            let sy = ymin + si - 1;
            for dx in -1..=1 {
                for dy in -1..=1 {
                    for dz in -1..=1 {
                        if (ymin..ymax).contains(&(sy + dy)) {
                            self.pending.insert([cx + dx, sy + dy, cz + dz]);
                        }
                    }
                }
            }
        }

        // Résultats prêts.
        let mut uploads = 0;
        while let Ok((key, mesh)) = self.done_rx.try_recv() {
            self.in_flight.remove(&key);
            if let Some(m) = mesh {
                r.upload_section(key, m);
            }
            uploads += 1;
            if uploads > 64 {
                break;
            }
        }
        // Nouveaux travaux, les plus proches d'abord.
        let max_in_flight = 12;
        if self.in_flight.len() < max_in_flight && !self.pending.is_empty() {
            let pc = [(self.pos_cur.x / 16.0).floor() as i32, (self.pos_cur.y / 16.0).floor() as i32, (self.pos_cur.z / 16.0).floor() as i32];
            let rd = self.cfg.render_distance + 1;
            let mut keys: Vec<[i32; 3]> = self.pending.iter().copied().collect();
            keys.retain(|k| (k[0] - pc[0]).abs() <= rd && (k[2] - pc[2]).abs() <= rd);
            // On attend la lumière du chunk avant de le mailler (elle arrive avec lui).
            keys.retain(|k| crate::light::has(k[0], k[2]));
            keys.sort_by_key(|k| (k[0] - pc[0]).pow(2) + (k[2] - pc[2]).pow(2) + (k[1] - pc[1]).pow(2));
            self.pending_ready = keys.len();
            for k in keys.into_iter().take(max_in_flight - self.in_flight.len()) {
                if self.in_flight.contains(&k) {
                    continue;
                }
                self.pending_ready -= 1;
                self.pending.remove(&k);
                self.in_flight.insert(k);
                let _ = self.job_tx.send((k, world.clone(), anchor));
            }
        }
    }

    /// Mode test : attend que toutes les sections en file soient maillées.
    pub fn flush_meshes(&mut self, r: &mut Renderer, timeout_s: f32) {
        let t0 = Instant::now();
        loop {
            self.update_world(r);
            // Les sections hors de portée ou sans lumière (bords du monde chargé) restent en
            // file sans pouvoir être maillées : on ne les attend pas.
            if self.pending.is_empty() {
                self.pending_ready = 0;
            }
            if (self.pending_ready == 0 && self.in_flight.is_empty()) || t0.elapsed().as_secs_f32() > timeout_s {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    // ------------------------------------------------------------------
    // Commandes envoyées au client
    // ------------------------------------------------------------------

    fn apply_controls(&mut self) {
        let Some(c) = self.client() else { return };
        if self.screen != Screen::Game {
            if self.last_walk.0 != WalkDirection::None {
                c.walk(WalkDirection::None);
                self.last_walk = (WalkDirection::None, false);
            }
            return;
        }
        let k = &self.keys;
        let mut f = (k.forward as i32 - k.back as i32) as f32;
        let mut s = (k.right as i32 - k.left as i32) as f32;
        if self.dpad != (0.0, 0.0) {
            f = -self.dpad.1;
            s = self.dpad.0;
        }
        let fw = f > 0.3;
        let bw = f < -0.3;
        let rt = s > 0.3;
        let lf = s < -0.3;
        let dir = match (fw, bw, lf, rt) {
            (true, _, true, _) => WalkDirection::ForwardLeft,
            (true, _, _, true) => WalkDirection::ForwardRight,
            (true, _, _, _) => WalkDirection::Forward,
            (_, true, true, _) => WalkDirection::BackwardLeft,
            (_, true, _, true) => WalkDirection::BackwardRight,
            (_, true, _, _) => WalkDirection::Backward,
            (_, _, true, _) => WalkDirection::Left,
            (_, _, _, true) => WalkDirection::Right,
            _ => WalkDirection::None,
        };
        let sprint = self.keys.sprint && fw;
        if (dir, sprint) != self.last_walk {
            if sprint {
                let sd = match dir {
                    WalkDirection::ForwardLeft => SprintDirection::ForwardLeft,
                    WalkDirection::ForwardRight => SprintDirection::ForwardRight,
                    _ => SprintDirection::Forward,
                };
                c.sprint(sd);
            } else {
                c.walk(dir);
            }
            self.last_walk = (dir, sprint);
        }
        let _ = c.set_jumping(self.keys.jump);
        let _ = c.set_crouching(self.keys.sneak);
        if (self.yaw, self.pitch) != self.sent_dir {
            let _ = c.set_direction(self.yaw, self.pitch);
            self.sent_dir = (self.yaw, self.pitch);
        }
        let mining = self.keys.mine || self.touches.values().any(|t| matches!(t, Touch::Look { mining: true, .. }));
        if mining != c.is_mining() {
            c.left_click_mine(mining);
        }
    }

    fn use_item(&self) {
        if let Some(c) = self.client() {
            c.start_use_item();
        }
    }

    pub fn select_slot(&mut self, slot: u8) {
        self.slot = slot.min(8);
        if let Some(c) = self.client() {
            c.set_selected_hotbar_slot(self.slot);
        }
    }

    pub fn scroll_slot(&mut self, delta: i32) {
        let s = (self.slot as i32 - delta).rem_euclid(9) as u8;
        self.select_slot(s);
    }

    pub fn look(&mut self, dx: f32, dy: f32) {
        if self.screen != Screen::Game {
            return;
        }
        self.yaw = (self.yaw + dx * self.cfg.sensitivity).rem_euclid(360.0);
        self.pitch = (self.pitch + dy * self.cfg.sensitivity).clamp(-90.0, 90.0);
    }

    // ------------------------------------------------------------------
    // Saisie
    // ------------------------------------------------------------------

    fn zone_at(&self, x: f32, y: f32) -> Option<String> {
        self.zones.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(id, _)| id.clone())
    }

    pub fn touch_start(&mut self, id: u64, x: f32, y: f32, w: f32) {
        self.touch_mode = true;
        self.pointer = (x, y);
        let role = match self.zone_at(x, y) {
            Some(z) if z == "dpad" => {
                self.update_dpad(x, y);
                Touch::Dpad
            }
            Some(z) => {
                self.press(&z, true);
                Touch::Button(z)
            }
            None if self.screen == Screen::Game && x > w * 0.35 => {
                Touch::Look { start: Instant::now(), sx: x, sy: y, lx: x, ly: y, moved: false, mining: false }
            }
            None => {
                if self.focus.is_some() && self.screen == Screen::Menu {
                    self.focus = None;
                }
                Touch::Ignore
            }
        };
        self.touches.insert(id, role);
    }

    pub fn touch_move(&mut self, id: u64, x: f32, y: f32) {
        self.pointer = (x, y);
        let Some(t) = self.touches.get(&id).cloned() else { return };
        match t {
            Touch::Look { start, sx, sy, lx, ly, mut moved, mining } => {
                if (x - sx).abs() + (y - sy).abs() > 18.0 {
                    moved = true;
                }
                self.look((x - lx) * 0.6, (y - ly) * 0.6);
                self.touches.insert(id, Touch::Look { start, sx, sy, lx: x, ly: y, moved, mining });
            }
            Touch::Dpad => self.update_dpad(x, y),
            _ => {}
        }
    }

    pub fn touch_end(&mut self, id: u64) {
        match self.touches.remove(&id) {
            Some(Touch::Look { start, moved, mining, .. }) => {
                if !moved && !mining && start.elapsed().as_millis() < 300 {
                    self.use_item();
                }
            }
            Some(Touch::Dpad) => self.dpad = (0.0, 0.0),
            Some(Touch::Button(z)) => self.press(&z, false),
            _ => {}
        }
    }

    fn update_dpad(&mut self, x: f32, y: f32) {
        if let Some((_, r)) = self.zones.iter().find(|(id, _)| id == "dpad") {
            let (cx, cy) = r.center();
            let dx = ((x - cx) / (r.w / 2.0)).clamp(-1.0, 1.0);
            let dy = ((y - cy) / (r.h / 2.0)).clamp(-1.0, 1.0);
            self.dpad = (dx, dy);
        }
    }

    /// Mise à jour des appuis longs (minage tactile façon Bedrock).
    fn update_touches(&mut self) {
        for t in self.touches.values_mut() {
            if let Touch::Look { start, moved, mining, .. } = t {
                if !*moved && !*mining && start.elapsed().as_millis() >= 300 {
                    *mining = true;
                }
            }
        }
    }

    /// Bouton (tactile ou souris) appuyé / relâché.
    pub fn press(&mut self, id: &str, down: bool) {
        match id {
            "jump" => self.keys.jump = down,
            "sneak" if down => self.keys.sneak = !self.keys.sneak,
            "sprint" if down => self.keys.sprint = !self.keys.sprint,
            "chat" if down => self.open_chat(),
            "pause" if down => self.screen = Screen::Pause,
            "inv" if down => self.toggle_inventory(),
            "tab" if down => self.show_tab = !self.show_tab,
            "inv_close" if down => self.close_inventory(),
            "inv_mode:1" if down => self.inv_mode = if self.inv_mode == 1 { 0 } else { 1 },
            "inv_mode:2" if down => self.inv_mode = if self.inv_mode == 2 { 0 } else { 2 },
            "inv_mode:3" if down => {
                self.inv_mode = if self.inv_mode == 3 { 0 } else { 3 };
                self.inv_info = None;
            }
            "inv_out" if down && self.inv_mode == 3 => self.inv_info = None,
            "inv_out" if down => self.inv_click(None, self.inv_mode != 1),
            s if down && s.starts_with("inv:") => {
                if let Ok(n) = s[4..].parse() {
                    // Mode « ? » : un appui montre l'infobulle de la case sans rien déplacer.
                    if self.inv_mode == 3 {
                        self.inv_info = if self.inv_info == Some(n) { None } else { Some(n) };
                    } else {
                        self.inv_click(Some(n), self.inv_mode != 1);
                    }
                }
            }
            _ if !down => {}
            s if s.starts_with("slot:") => {
                if let Ok(n) = s[5..].parse() {
                    self.select_slot(n)
                }
            }
            s if s.starts_with("key:") => self.virtual_key(&s[4..]),
            "field:address" => self.focus = Some(Field::Address),
            "field:offline" => self.focus = Some(Field::Offline),
            "ms" => {
                if self.net.state.lock().ms_logged.is_some() {
                    self.net.logout();
                } else {
                    self.net.microsoft_login();
                }
            }
            "join_ms" => self.connect(false),
            "join_offline" => self.connect(true),
            "resume" => self.screen = Screen::Game,
            "disconnect" => {
                self.net.disconnect();
                self.screen = Screen::Menu;
            }
            "coc_accept" => self.net.answer_code_of_conduct(true),
            "coc_refuse" => {
                self.net.answer_code_of_conduct(false);
                self.screen = Screen::Menu;
            }
            "rd_minus" => self.cfg.render_distance = (self.cfg.render_distance - 2).max(2),
            "rd_plus" => self.cfg.render_distance = (self.cfg.render_distance + 2).min(24),
            "send" => self.send_chat(),
            "close_chat" => {
                self.screen = Screen::Game;
                self.focus = None;
            }
            _ => {}
        }
    }

    pub fn open_chat(&mut self) {
        if self.screen == Screen::Game {
            self.screen = Screen::Chat;
            self.focus = Some(Field::Chat);
            self.chat_text.clear();
        }
    }

    fn send_chat(&mut self) {
        let t = std::mem::take(&mut self.chat_text);
        if !t.trim().is_empty() {
            if let Some(c) = self.client() {
                c.chat(t);
            }
        }
        self.screen = Screen::Game;
        self.focus = None;
    }

    fn field_mut(&mut self) -> Option<&mut String> {
        match self.focus? {
            Field::Address => Some(&mut self.cfg.address),
            Field::Offline => Some(&mut self.cfg.offline_name),
            Field::Chat => Some(&mut self.chat_text),
        }
    }

    fn virtual_key(&mut self, k: &str) {
        match k {
            "MAJ" => self.shift = !self.shift,
            "<-" => self.backspace(),
            "OK" => self.enter(),
            "SPACE" => self.type_text(" "),
            k => {
                let t = if self.shift { k.to_uppercase() } else { k.to_string() };
                self.type_text(&t);
                self.shift = false;
            }
        }
    }

    pub fn type_text(&mut self, t: &str) {
        if let Some(f) = self.field_mut() {
            for c in t.chars().filter(|c| !c.is_control()) {
                if f.chars().count() < 256 {
                    f.push(c);
                }
            }
        }
    }

    pub fn backspace(&mut self) {
        if let Some(f) = self.field_mut() {
            f.pop();
        }
    }

    pub fn enter(&mut self) {
        match self.focus {
            Some(Field::Chat) => self.send_chat(),
            Some(_) => {
                self.focus = None;
                self.save_config();
            }
            None => {}
        }
    }

    pub fn escape(&mut self) {
        match self.screen {
            Screen::Inventory => self.close_inventory(),
            Screen::Game => self.screen = Screen::Pause,
            Screen::Pause => self.screen = Screen::Game,
            Screen::Chat => {
                self.screen = Screen::Game;
                self.focus = None;
            }
            _ => self.focus = None,
        }
    }

    pub fn typing(&self) -> bool {
        self.focus.is_some()
    }

    pub fn mouse_click(&mut self, x: f32, y: f32, left: bool, down: bool) {
        self.pointer = (x, y);
        if self.screen == Screen::Inventory && !self.touch_mode {
            if down {
                match self.zone_at(x, y) {
                    Some(z) if z.starts_with("inv:") => {
                        if let Ok(n) = z[4..].parse() {
                            self.inv_click(Some(n), left);
                        }
                    }
                    Some(z) if z == "inv_out" => self.inv_click(None, left),
                    Some(z) => self.press(&z, true),
                    None => {}
                }
            }
            return;
        }
        if self.screen == Screen::Game && self.zone_at(x, y).is_none() || self.screen == Screen::Game && !self.touch_mode {
            if left {
                self.keys.mine = down;
            } else if down {
                self.use_item();
            }
            return;
        }
        if let Some(z) = self.zone_at(x, y) {
            self.press(&z, down);
        } else if down && self.screen == Screen::Menu {
            self.focus = None;
        }
    }

    pub fn wants_cursor_grab(&self) -> bool {
        self.screen == Screen::Game && !self.touch_mode
    }

    // ------------------------------------------------------------------
    // Image
    // ------------------------------------------------------------------

    /// Prépare et dessine une image ; renvoie la capture en mode hors écran.
    pub fn frame(&mut self, r: &mut Renderer) -> Option<image::RgbaImage> {
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32();
        self.last_frame = now;
        if dt > 0.0 {
            self.fps = self.fps * 0.95 + (1.0 / dt) * 0.05;
        }
        self.update_world(r);
        self.update_touches();
        self.sync_inventory_screen();
        self.apply_controls();

        let t = (self.pos_time.elapsed().as_secs_f32() / 0.05).min(1.0);
        let eye = self.pos_prev.lerp(self.pos_cur, t);
        let cam = Camera { eye, yaw: self.yaw, pitch: self.pitch, fov_deg: 70.0, far: (self.cfg.render_distance as f32 + 1.0) * 16.0 };
        self.update_sky_base(dt);
        self.update_sounds();
        let sky = self.sky_now();

        let (views, disps) = match self.anchor {
            Some(a) if matches!(self.screen, Screen::Game | Screen::Chat | Screen::Pause | Screen::Inventory) => self.gather_entities(a),
            _ => (Vec::new(), Vec::new()),
        };
        let (w, h) = (r.size.0 as f32, r.size.1 as f32);
        let Some(loaded) = &self.loaded else {
            // Pas encore les ressources du jeu : police de secours pour suivre le chargement.
            if !self.boot_uploaded {
                r.set_ui_atlas(&self.boot_ui.image);
                self.boot_uploaded = true;
            }
            let msg = self.loading.lock().clone();
            let mut ui = Ui::new(&self.boot_ui, w, h);
            let s = ui.scale;
            ui.text_centered("Rustcraft", w / 2.0, h * 0.3, 16.0 * s, 0xFFFFFFFF);
            let size = 8.0 * s;
            let max_chars = ((w * 0.9) / (7.0 * s)).max(10.0) as usize;
            let color = if msg.starts_with("Erreur") { 0xFF8080FF } else { 0xE0E0E0FF };
            let mut y = h * 0.5;
            for line in wrap(&msg, max_chars) {
                ui.text_centered(&line, w / 2.0, y, size, color);
                y += size * 1.4;
            }
            let (verts, idx) = (std::mem::take(&mut ui.verts), std::mem::take(&mut ui.idx));
            return r.render(&cam, Vec3::ZERO, [0.1, 0.1, 0.12, 1.0], &[], &DispMeshes::default(), (&verts, &idx));
        };
        let mut ui = Ui::new(&loaded.ui, w, h);
        let in_world = matches!(self.screen, Screen::Game | Screen::Chat | Screen::Pause | Screen::Inventory) && self.anchor.is_some();
        match self.screen {
            Screen::Loading => {
                ui.tiled("dirt", Rect::new(0.0, 0.0, w, h), 32.0 * ui.scale, 0x404040FF);
                let msg = self.loading.lock().clone();
                let size = 8.0 * ui.scale;
                centered_lines(&mut ui, &msg, w / 2.0, h / 2.0, w * 0.9, size, 0xFFFFFFFF, false);
            }
            Screen::Menu => self.draw_menu(&mut ui),
            Screen::Game | Screen::Chat | Screen::Pause | Screen::Inventory => self.draw_hud(&mut ui, in_world),
        }
        if self.screen == Screen::Inventory {
            self.draw_inventory(&mut ui);
        }
        if self.screen == Screen::Pause {
            let s = ui.scale;
            ui.fill(Rect::new(0.0, 0.0, w, h), 0x00000090);
            ui.text_centered("Menu du jeu", w / 2.0, h * 0.2, 8.0 * s, 0xFFFFFFFF);
            let bw = 200.0 * s;
            let bh = 20.0 * s;
            ui.button("resume", "Reprendre la partie", Rect::new(w / 2.0 - bw / 2.0, h * 0.35, bw, bh), false);
            ui.button("rd_minus", "-", Rect::new(w / 2.0 - bw / 2.0, h * 0.35 + bh * 1.4, bh, bh), false);
            let rd = format!("Distance d'affichage : {}", self.cfg.render_distance);
            ui.text_centered(&rd, w / 2.0, h * 0.35 + bh * 1.4 + 6.0 * s, 8.0 * s, 0xFFFFFFFF);
            ui.button("rd_plus", "+", Rect::new(w / 2.0 + bw / 2.0 - bh, h * 0.35 + bh * 1.4, bh, bh), false);
            ui.button("disconnect", "Se déconnecter", Rect::new(w / 2.0 - bw / 2.0, h * 0.35 + bh * 2.8, bw, bh), false);
        }
        if self.focus.is_some() && self.touch_mode {
            ui::draw_keyboard(&mut ui, self.shift);
        }
        self.zones = std::mem::take(&mut ui.zones);
        let anchor = if in_world { self.anchor.unwrap_or(Vec3::ZERO) } else { Vec3::ZERO };
        if !in_world {
            r.clear_sections();
        }
        let verts = std::mem::take(&mut ui.verts);
        let idx = std::mem::take(&mut ui.idx);
        let celestial = if in_world { self.celestial(&loaded.ui, cam.far) } else { Vec::new() };
        let mut ents = (Vec::new(), Vec::new());
        crate::entities::build(&views, &loaded.ui, &mut ents);
        let mut dm = DispMeshes::default();
        if !disps.is_empty() {
            let st = self.net.state.lock();
            build_displays(&st.displays, &mut self.dmodels, loaded, &disps, (self.yaw, self.pitch), &mut dm);
        }
        if self.dmodels.dirty {
            r.set_model_atlas(&self.dmodels.image);
            self.dmodels.dirty = false;
        }
        dm.ui = ents;
        r.render(&cam, anchor, sky, &celestial, &dm, (&verts, &idx))
    }

    fn draw_field(&self, ui: &mut Ui, id: &str, label: &str, value: &str, r: Rect, focused: bool) {
        let s = ui.scale;
        ui.text(label, r.x, r.y - 11.0 * s, 8.0 * s, 0xA0A0A0FF, true);
        ui.fill(r, if focused { 0xFFFFFFFF } else { 0xA0A0A0FF });
        ui.fill(Rect::new(r.x + s, r.y + s, r.w - 2.0 * s, r.h - 2.0 * s), 0x000000FF);
        let caret = if focused { "_" } else { "" };
        ui.text(&format!("{value}{caret}"), r.x + 4.0 * s, r.y + (r.h - 8.0 * s) / 2.0, 8.0 * s, 0xE0E0E0FF, true);
        ui.zone(id, r);
    }

    fn draw_menu(&self, ui: &mut Ui) {
        let (w, h, s) = (ui.width, ui.height, ui.scale);
        ui.tiled("dirt", Rect::new(0.0, 0.0, w, h), 32.0 * s, 0x404040FF);
        let top = if self.focus.is_some() && self.touch_mode { h * 0.04 } else { h * 0.12 };
        ui.text_centered("RUSTCRAFT", w / 2.0, top, 16.0 * s, 0xFFFFFFFF);
        ui.text_centered(&format!("Client Java {} en Rust", assets::MC_VERSION), w / 2.0, top + 20.0 * s, 8.0 * s, 0xFFFF55FF);
        let fw = 240.0 * s;
        let fh = 20.0 * s;
        let x = w / 2.0 - fw / 2.0;
        let mut y = top + 52.0 * s;
        self.draw_field(ui, "field:address", "Adresse du serveur", &self.cfg.address, Rect::new(x, y, fw, fh), self.focus == Some(Field::Address));
        y += fh + 16.0 * s;
        self.draw_field(ui, "field:offline", "Pseudo (serveurs hors ligne)", &self.cfg.offline_name, Rect::new(x, y, fw, fh), self.focus == Some(Field::Offline));
        y += fh + 8.0 * s;
        let st = self.net.state.lock();
        let ms_label = match &st.ms_logged {
            Some(n) => format!("Compte : {n} (se déconnecter)"),
            None => "Se connecter avec Microsoft".to_string(),
        };
        let logged = st.ms_logged.is_some();
        let code = st.ms_code.clone();
        let status = st.status.clone();
        drop(st);
        let half = (fw - 4.0 * s) / 2.0;
        ui.button("join_ms", "Jouer (Microsoft)", Rect::new(x, y, half, fh), logged);
        ui.button("join_offline", "Jouer (hors ligne)", Rect::new(x + half + 4.0 * s, y, half, fh), false);
        y += fh + 4.0 * s;
        ui.button("ms", &ms_label, Rect::new(x, y, fw, fh), false);
        y += fh + 8.0 * s;
        if let Some((url, code)) = code {
            ui.fill(Rect::new(x - 10.0 * s, y - 2.0 * s, fw + 20.0 * s, 34.0 * s), 0x000000C0);
            ui.text_centered(&format!("Va sur {url}"), w / 2.0, y + 2.0 * s, 8.0 * s, 0xFFFFFFFF);
            ui.text_centered(&format!("Code : {code}"), w / 2.0, y + 14.0 * s, 12.0 * s, 0x55FF55FF);
            y += 36.0 * s;
        }
        if !status.is_empty() {
            centered_lines(ui, &status, w / 2.0, y, w * 0.9, 8.0 * s, 0xFFFF55FF, false);
        }
        let ver = format!("Rustcraft {}  ·  usage privé  ·  {}", env!("CARGO_PKG_VERSION"), crate::diag::startup());
        ui.text(&ver, 2.0 * s, h - 10.0 * s, 8.0 * s, 0xFFFFFF90, true);
    }

    /// Objets de la barre, cœurs, faim et expérience (positions du jeu, en pixels d'interface).
    // ------------------------------------------------------------------
    // Inventaire
    // ------------------------------------------------------------------

    pub fn toggle_inventory(&mut self) {
        match self.screen {
            Screen::Game if self.client().is_some() => {
                self.screen = Screen::Inventory;
                self.inv_server = false;
                self.inv_mode = 0;
                self.keys = Keys::default();
                self.touches.clear();
                self.dpad = (0.0, 0.0);
            }
            Screen::Inventory => self.close_inventory(),
            _ => {}
        }
    }

    fn close_inventory(&mut self) {
        if let Some(c) = self.client() {
            if let Ok(h) = c.get_inventory() {
                h.close();
            }
        }
        self.screen = Screen::Game;
        self.inv_server = false;
    }

    /// Ouvre l'écran quand le serveur ouvre un conteneur, le ferme quand il le referme.
    fn sync_inventory_screen(&mut self) {
        let Some(c) = self.client() else { return };
        let id = c.component::<azalea::entity::inventory::Inventory>().map(|i| i.id).unwrap_or(0);
        if id != 0 && matches!(self.screen, Screen::Game | Screen::Chat) {
            self.screen = Screen::Inventory;
            self.inv_server = true;
            self.inv_mode = 0;
            self.keys = Keys::default();
            self.touches.clear();
            self.dpad = (0.0, 0.0);
            self.focus = None;
        } else if id == 0 && self.screen == Screen::Inventory && self.inv_server {
            self.screen = Screen::Game;
            self.inv_server = false;
        }
    }

    /// Clic sur une case (None = hors de la fenêtre : jeter l'objet tenu).
    fn inv_click(&mut self, slot: Option<usize>, left: bool) {
        use azalea_inventory::operations::{PickupClick, QuickMoveClick};
        let Some(c) = self.client() else { return };
        let Ok(h) = c.get_inventory() else { return };
        let quick = self.inv_mode == 2 || (!self.touch_mode && self.keys.sneak);
        match slot {
            None => h.click(if left { PickupClick::LeftOutside } else { PickupClick::RightOutside }),
            Some(n) if quick => h.click(QuickMoveClick::Left { slot: n as u16 }),
            Some(n) if left => h.left_click(n),
            Some(n) => h.right_click(n),
        }
    }

    /// Dessine une pile : icône propre à ses composants si le pack en définit une
    /// (`selected` : case active du hotbar, `carried` : sous le pointeur), sinon celle de l'objet.
    fn draw_stack(&self, ui: &mut Ui, stack: &azalea_inventory::ItemStack, r: Rect, selected: bool, carried: bool) {
        if stack.is_empty() {
            return;
        }
        let s = r.w / 16.0;
        let own = self.icons.lock().sprite(stack, selected, carried);
        let drawn = own.is_some_and(|n| ui.sprite(&n, r, 0xFFFFFFFF)) || ui.sprite(&format!("item:{}", stack.kind().to_str()), r, 0xFFFFFFFF);
        if !drawn {
            ui.fill(Rect::new(r.x + 4.0 * s, r.y + 4.0 * s, 8.0 * s, 8.0 * s), 0xFF00FFC0);
        }
        let n = stack.count();
        if n > 1 {
            let t = n.to_string();
            let tw = ui.text_width(&t, 8.0 * s);
            ui.text(&t, r.x + 17.0 * s - tw, r.y + 9.0 * s, 8.0 * s, 0xFFFFFFFF, true);
        }
    }

    fn draw_inventory(&self, ui: &mut Ui) {
        let Some(c) = self.client() else { return };
        let Ok(inv) = c.component::<azalea::entity::inventory::Inventory>() else { return };
        let menu = inv.menu().clone();
        let carried = inv.carried.clone();
        let title = inv.container_menu_title.as_ref().map(|t| t.to_string());
        drop(inv);
        let (w, h) = (ui.width, ui.height);
        let lay = crate::inv::layout(&menu);
        // Échelle : la fenêtre doit tenir en hauteur (et laisser la place aux boutons tactiles).
        let room = if self.touch_mode { h - 30.0 * ui.scale } else { h };
        let s = (room / lay.h).floor().clamp(1.0, ui.scale.max(1.0) + 1.0).min((w / (lay.w + 70.0)).floor().max(1.0));
        ui.fill(Rect::new(0.0, 0.0, w, h), 0x000000A0);
        ui.zone("inv_out", Rect::new(0.0, 0.0, w, h));
        let x0 = ((w - lay.w * s) / 2.0).floor();
        let y0 = ((h - lay.h * s) / 2.0).floor();
        let tex = format!("container/{}", lay.tex);
        for (src, dst) in &lay.parts {
            ui.sprite_src(&tex, *src, 256.0, Rect::new(x0 + dst[0] * s, y0 + dst[1] * s, src[2] * s, src[3] * s), 0xFFFFFFFF);
        }
        ui.zone("inv_panel", Rect::new(x0, y0, lay.w * s, lay.h * s));
        if lay.tex == "inventory" {
            // Personnage qui suit le pointeur (InventoryScreen.renderEntityInInventoryFollowsMouse).
            let (bx, by, bw, bh) = (x0 + 26.0 * s, y0 + 8.0 * s, 49.0 * s, 70.0 * s);
            let (cx, cy) = (bx + bw / 2.0, by + bh / 2.0);
            let dx = ((self.pointer.0 - cx) / s / 40.0).atan();
            let dy = ((self.pointer.1 - (cy - 25.0 * s)) / s / 40.0).atan();
            let v = crate::entities::View {
                kind: "player",
                pos: Vec3::new(0.0, -0.9 - 0.0625, 0.0),
                yaw: -dx * 40.0,
                pitch: dy * 20.0,
                width: 0.6,
                height: 1.8,
                limb: 0.0,
                limb_amount: 0.0,
                light: (15, 15),
                icon: None,
                seed: 0.0,
                skin: self.my_skin.clone(),
                baby: false,
                variant: None,
            };
            let mut out = (std::mem::take(&mut ui.verts), std::mem::take(&mut ui.idx));
            crate::entities::figure(&v, ui.atlas, (cx, cy), 30.0 * s, &mut out);
            (ui.verts, ui.idx) = out;
        }
        if let Some(t) = title {
            ui.text(&t, x0 + 8.0 * s, y0 + 6.0 * s, 8.0 * s, 0x404040FF, false);
        }
        let hover = self.zones.iter().rev().find(|(_, r)| r.contains(self.pointer.0, self.pointer.1)).map(|(id, _)| id.clone());
        for (i, sx, sy) in &lay.slots {
            let r = Rect::new(x0 + sx * s, y0 + sy * s, 16.0 * s, 16.0 * s);
            let id = format!("inv:{i}");
            ui.zone(&id, Rect::new(r.x - s, r.y - s, 18.0 * s, 18.0 * s));
            if let Some(st) = menu.slot(*i) {
                self.draw_stack(ui, st, r, false, false);
            }
            if !self.touch_mode && hover.as_deref() == Some(id.as_str()) {
                ui.fill(r, 0xFFFFFF80);
            }
        }
        // Infobulle (nom, lore) : case survolée à la souris, ou touchée en mode « ? ».
        let info = if self.touch_mode {
            self.inv_info.filter(|_| self.inv_mode == 3)
        } else {
            hover.as_deref().and_then(|z| z.strip_prefix("inv:")).and_then(|n| n.parse::<usize>().ok())
        };
        let tip = info.and_then(|n| menu.slot(n)).filter(|st| !st.is_empty() && carried.is_empty()).map(crate::rich::tooltip);
        if let (Some(n), true) = (info, self.touch_mode) {
            if let Some((_, sx, sy)) = lay.slots.iter().find(|(i, _, _)| *i == n) {
                ui.frame(Rect::new(x0 + sx * s - s, y0 + sy * s - s, 18.0 * s, 18.0 * s), s, 0xFFFF55FF);
            }
        }
        // Boutons tactiles : modes de clic et fermeture.
        if self.touch_mode {
            let bs = ui.scale;
            let bx = x0 + lay.w * s + 4.0 * bs;
            ui.touch_button("inv_close", "X", Rect::new(bx, y0, 22.0 * bs, 18.0 * bs), false);
            ui.touch_button("inv_mode:1", "1/2", Rect::new(bx, y0 + 22.0 * bs, 30.0 * bs, 18.0 * bs), self.inv_mode == 1);
            ui.touch_button("inv_mode:2", ">>", Rect::new(bx, y0 + 44.0 * bs, 30.0 * bs, 18.0 * bs), self.inv_mode == 2);
            ui.touch_button("inv_mode:3", "?", Rect::new(bx, y0 + 66.0 * bs, 30.0 * bs, 18.0 * bs), self.inv_mode == 3);
            if !carried.is_empty() {
                let l = crate::rich::name(&carried);
                let tw = ui.rich_width(&l, 8.0 * bs);
                ui.rich(&l, (w - tw) / 2.0, y0 - 11.0 * bs, 8.0 * bs);
            }
        }
        // Objet tenu : sous le pointeur.
        if !carried.is_empty() {
            let r = Rect::new(self.pointer.0 - 8.0 * s, self.pointer.1 - 8.0 * s, 16.0 * s, 16.0 * s);
            self.draw_stack(ui, &carried, r, false, true);
        }
        if let Some(lines) = tip {
            // En tactile, l'infobulle se place au-dessus de la fenêtre (le doigt cache le reste).
            let (tx, ty) = if self.touch_mode { (x0 - 12.0 * s, y0 + 12.0 * s) } else { self.pointer };
            ui.tooltip(&lines, tx, ty, s.min(ui.scale.max(1.0)));
        }
    }

    fn build_tab(&mut self) -> Vec<TabEntry> {
        let Some(client) = self.client() else { return Vec::new() };
        let Ok(list) = client.tab_list() else { return Vec::new() };
        let mut out: Vec<TabEntry> = list
            .values()
            .map(|p| {
                let custom = crate::skins::from_profile(&p.profile.properties);
                let skin = custom
                    .and_then(|(url, slim)| self.skins.sprite(&url, &self.net.rt, &self.data).map(|sprite| crate::skins::Skin { sprite, slim }))
                    .unwrap_or_else(|| crate::skins::default_for(p.uuid));
                TabEntry {
                    name: p.display_name.as_ref().map(|d| d.to_string()).unwrap_or_else(|| p.profile.name.clone()),
                    skin,
                    latency: p.latency,
                    spectator: p.gamemode == azalea::core::game_type::GameMode::Spectator,
                }
            })
            .collect();
        // Comme le jeu : spectateurs en dernier, puis ordre alphabétique.
        out.sort_by(|a, b| (a.spectator, a.name.to_lowercase()).cmp(&(b.spectator, b.name.to_lowercase())));
        out
    }

    /// Liste des joueurs façon PlayerTabOverlay : colonnes de 20, tête, nom, ping.
    fn draw_tab(&self, ui: &mut Ui) {
        let (w, s) = (ui.width, ui.scale);
        let (header, footer) = {
            let st = self.net.state.lock();
            (st.tab_header.clone(), st.tab_footer.clone())
        };
        let n = self.tab.len().max(1);
        let cols = n.div_ceil(20);
        let rows = n.div_ceil(cols);
        let name_w = self.tab.iter().map(|e| ui.text_width(&e.name, 8.0 * s)).fold(0.0f32, f32::max);
        let col_w = (9.0 * s + name_w + 13.0 * s + 4.0 * s).min((w - 20.0 * s) / cols as f32);
        let lines = |t: &str| -> Vec<String> { t.lines().map(|l| l.to_string()).filter(|l| !l.trim().is_empty()).collect() };
        let (hl, fl) = (lines(&header), lines(&footer));
        let text_w = hl.iter().chain(fl.iter()).map(|l| ui.text_width(l, 8.0 * s)).fold(0.0f32, f32::max);
        let total_w = (col_w * cols as f32 + (cols - 1) as f32 * 5.0 * s).max(text_w);
        let x0 = w / 2.0 - total_w / 2.0;
        let top = 10.0 * s;
        let height = hl.len() as f32 * 9.0 * s + rows as f32 * 9.0 * s + fl.len() as f32 * 9.0 * s + 2.0 * s;
        ui.fill(Rect::new(x0 - s, top - s, total_w + 2.0 * s, height + 2.0 * s), 0x00000080);
        let mut y = top;
        for l in &hl {
            ui.text_centered(l, w / 2.0, y, 8.0 * s, 0xFFFFFFFF);
            y += 9.0 * s;
        }
        let gx = w / 2.0 - (col_w * cols as f32 + (cols - 1) as f32 * 5.0 * s) / 2.0;
        for (i, e) in self.tab.iter().enumerate() {
            let (c, r) = (i / rows, i % rows);
            let x = gx + c as f32 * (col_w + 5.0 * s);
            let yy = y + r as f32 * 9.0 * s;
            ui.fill(Rect::new(x, yy, col_w, 8.0 * s), 0xFFFFFF20);
            let head = Rect::new(x, yy, 8.0 * s, 8.0 * s);
            ui.sprite_src(&e.skin.sprite, [8.0, 8.0, 8.0, 8.0], 64.0, head, if e.spectator { 0xFFFFFF80 } else { 0xFFFFFFFF });
            ui.sprite_src(&e.skin.sprite, [40.0, 8.0, 8.0, 8.0], 64.0, head, if e.spectator { 0xFFFFFF80 } else { 0xFFFFFFFF });
            ui.text(&e.name, x + 9.0 * s, yy, 8.0 * s, if e.spectator { 0xAAAAAAFF } else { 0xFFFFFFFF }, true);
            let ping = match e.latency {
                l if l < 0 => "icon/ping_unknown",
                l if l < 150 => "icon/ping_5",
                l if l < 300 => "icon/ping_4",
                l if l < 600 => "icon/ping_3",
                l if l < 1000 => "icon/ping_2",
                _ => "icon/ping_1",
            };
            ui.sprite(ping, Rect::new(x + col_w - 11.0 * s, yy, 10.0 * s, 8.0 * s), 0xFFFFFFFF);
        }
        y += rows as f32 * 9.0 * s + 2.0 * s;
        for l in &fl {
            ui.text_centered(l, w / 2.0, y, 8.0 * s, 0xFFFFFFFF);
            y += 9.0 * s;
        }
    }

    fn draw_status(&self, ui: &mut Ui, client: &azalea::Client, hb: Rect) {
        use azalea::core::game_type::GameMode;
        let s = ui.scale;
        if let Ok(menu) = client.menu() {
            let start = *menu.hotbar_slots_range().start();
            for i in 0..9 {
                let Some(stack) = menu.slot(start + i) else { continue };
                let r = Rect::new(hb.x + (3.0 + i as f32 * 20.0) * s, hb.y + 3.0 * s, 16.0 * s, 16.0 * s);
                self.draw_stack(ui, stack, r, i == self.slot as usize, false);
            }
            // Nom de l'objet en main quand il change (comme le jeu : 2 s puis fondu).
            if let Some(stack) = menu.slot(start + self.slot as usize).filter(|st| !st.is_empty()) {
                let l = crate::rich::name(stack);
                let key = format!("{:?}{}", stack.kind(), crate::rich::plain(&l));
                let mut held = self.held_name.lock();
                if held.0 != key {
                    *held = (key, Instant::now());
                }
                let t = held.1.elapsed().as_secs_f32();
                if t < 2.5 {
                    let tw = ui.rich_width(&l, 8.0 * s);
                    let creative = matches!(client.component::<GameMode>().map(|g| *g), Ok(GameMode::Creative | GameMode::Spectator));
                    let y = hb.y - (if creative { 14.0 } else { 30.0 }) * s;
                    ui.rich(&l, w_center(hb) - tw / 2.0, y, 8.0 * s);
                }
            } else {
                self.held_name.lock().0.clear();
            }
        }
        let mode = client.component::<GameMode>().map(|g| *g).unwrap_or(GameMode::Survival);
        if !matches!(mode, GameMode::Survival | GameMode::Adventure) {
            return;
        }
        let base_y = hb.y + hb.h;
        // Barre d'expérience
        if let Ok(xp) = client.experience() {
            let bar = Rect::new(hb.x, base_y - 29.0 * s, 182.0 * s, 5.0 * s);
            ui.sprite("hud/experience_bar_background", bar, 0xFFFFFFFF);
            ui.sprite_part("hud/experience_bar_progress", bar, xp.progress, 0xFFFFFFFF);
            if xp.level > 0 {
                let t = xp.level.to_string();
                let tw = ui.text_width(&t, 8.0 * s);
                ui.text(&t, hb.x + 91.0 * s - tw / 2.0, base_y - 35.0 * s, 8.0 * s, 0x80FF20FF, true);
            }
        }
        // Cœurs
        let hp = client.entity().health().unwrap_or(20.0).max(0.0).ceil() as i32;
        for i in 0..10 {
            let r = Rect::new(hb.x + i as f32 * 8.0 * s, base_y - 39.0 * s, 9.0 * s, 9.0 * s);
            ui.sprite("hud/heart/container", r, 0xFFFFFFFF);
            let v = hp - i * 2;
            if v >= 2 {
                ui.sprite("hud/heart/full", r, 0xFFFFFFFF);
            } else if v == 1 {
                ui.sprite("hud/heart/half", r, 0xFFFFFFFF);
            }
        }
        // Faim
        if let Ok(h) = client.hunger() {
            let food = h.food as i32;
            for i in 0..10 {
                let r = Rect::new(hb.x + (182.0 - 9.0 - i as f32 * 8.0) * s, base_y - 39.0 * s, 9.0 * s, 9.0 * s);
                ui.sprite("hud/food_empty", r, 0xFFFFFFFF);
                let v = food - i * 2;
                if v >= 2 {
                    ui.sprite("hud/food_full", r, 0xFFFFFFFF);
                } else if v == 1 {
                    ui.sprite("hud/food_half", r, 0xFFFFFFFF);
                }
            }
        }
    }

    /// Barres de boss, titres et actionbar, placés comme dans le jeu (Hud, BossHealthOverlay).
    fn draw_overlays(&self, ui: &mut Ui) {
        let s = ui.scale;
        let (gw, gh) = ((ui.width / s).ceil(), (ui.height / s).ceil());
        let st = self.net.state.lock();
        // Largeur d'un texte en pixels GUI, arrondie au-dessus comme Font.width.
        let width = |ui: &Ui, l: &crate::rich::Line| (ui.rich_width(l, 8.0 * s) / s).ceil();
        let fade = |t: f32| -> u8 { t.clamp(0.0, 255.0) as u8 };

        // Actionbar : 60 ticks, fondu sur les 20 derniers.
        if let Some((l, at)) = &st.action_bar {
            let left = 60.0 - at.elapsed().as_secs_f32() * 20.0;
            let a = fade(left * 255.0 / 20.0);
            if a > 8 {
                let w = width(ui, l);
                ui.rich_alpha(l, (gw / 2.0 - w / 2.0) * s, (gh - 68.0 - 4.0) * s, 8.0 * s, a);
            }
        }
        // Titre (×4) et sous-titre (×2) au centre.
        let t = &st.titles;
        if let (Some(title), Some(start)) = (&t.title, t.start) {
            let total = (t.fade_in + t.stay + t.fade_out) as f32;
            let left = total - start.elapsed().as_secs_f32() * 20.0;
            if left > 0.0 {
                let mut a = 255.0;
                if left > (t.fade_out + t.stay) as f32 {
                    a = (total - left) * 255.0 / t.fade_in.max(1) as f32;
                }
                if left <= t.fade_out as f32 {
                    a = left * 255.0 / t.fade_out.max(1) as f32;
                }
                let a = fade(a);
                if a > 8 {
                    let (cx, cy) = (gw / 2.0 * s, gh / 2.0 * s);
                    let w = width(ui, title);
                    ui.rich_alpha(title, cx - w / 2.0 * 4.0 * s, cy - 10.0 * 4.0 * s, 32.0 * s, a);
                    if let Some(sub) = &t.subtitle {
                        let w = width(ui, sub);
                        ui.rich_alpha(sub, cx - w / 2.0 * 2.0 * s, cy + 5.0 * 2.0 * s, 16.0 * s, a);
                    }
                }
            }
        }
        // Barres de boss : 182×5 à partir de y = 12, nom 9 px au-dessus, 19 px d'écart.
        const COLORS: [&str; 7] = ["pink", "blue", "red", "green", "yellow", "purple", "white"];
        const NOTCHES: [&str; 4] = ["6", "10", "12", "20"];
        let mut yo = 12.0;
        for (_, b) in &st.boss_bars {
            let x = (gw / 2.0).floor() - 91.0;
            let r = Rect::new(x * s, yo * s, 182.0 * s, 5.0 * s);
            let color = COLORS[(b.color as usize).min(6)];
            let notch = (b.overlay as usize).checked_sub(1).and_then(|i| NOTCHES.get(i));
            ui.sprite(&format!("boss_bar/{color}_background"), r, 0xFFFFFFFF);
            if let Some(n) = notch {
                ui.sprite(&format!("boss_bar/notched_{n}_background"), r, 0xFFFFFFFF);
            }
            let p = b.progress().clamp(0.0, 1.0);
            let pw = if p > 0.0 { (p * 181.0).floor() + 1.0 } else { 0.0 };
            if pw > 0.0 {
                ui.sprite_part(&format!("boss_bar/{color}_progress"), r, pw / 182.0, 0xFFFFFFFF);
                if let Some(n) = notch {
                    ui.sprite_part(&format!("boss_bar/notched_{n}_progress"), r, pw / 182.0, 0xFFFFFFFF);
                }
            }
            let w = width(ui, &b.name);
            ui.rich(&b.name, ((gw / 2.0).floor() - (w / 2.0).floor()) * s, (yo - 9.0) * s, 8.0 * s);
            yo += 19.0;
            if yo >= gh / 3.0 {
                break;
            }
        }
    }

    fn draw_hud(&self, ui: &mut Ui, in_world: bool) {
        let (w, h, s) = (ui.width, ui.height, ui.scale);
        if !in_world {
            ui.tiled("dirt", Rect::new(0.0, 0.0, w, h), 32.0 * s, 0x404040FF);
            let coc = crate::net::CONFIG.lock().code_of_conduct.clone();
            if let Some(text) = coc {
                // Code de conduite du serveur : à lire puis accepter, comme dans le jeu officiel.
                ui.text_centered("Code de conduite du serveur", w / 2.0, 12.0 * s, 8.0 * s, 0xFFFF80FF);
                let lines = wrap_text(ui, &text, w * 0.84, 8.0 * s);
                let max = ((h - 70.0 * s) / (10.0 * s)).max(1.0) as usize;
                for (i, l) in lines.iter().take(max).enumerate() {
                    ui.text(l, w * 0.08, 30.0 * s + i as f32 * 10.0 * s, 8.0 * s, 0xFFFFFFFF, true);
                }
                let y = h - 30.0 * s;
                ui.button("coc_accept", "Accepter", Rect::new(w / 2.0 - 105.0 * s, y, 100.0 * s, 20.0 * s), false);
                ui.button("coc_refuse", "Refuser", Rect::new(w / 2.0 + 5.0 * s, y, 100.0 * s, 20.0 * s), false);
                return;
            }
            let status = self.net.state.lock().status.clone();
            let msg = if status.is_empty() { "Chargement du terrain…".to_string() } else { status };
            centered_lines(ui, &msg, w / 2.0, h / 2.0 - 10.0 * s, w * 0.9, 8.0 * s, 0xFFFFFFFF, true);
            ui.button("disconnect", "Annuler", Rect::new(w / 2.0 - 50.0 * s, h / 2.0 + 10.0 * s, 100.0 * s, 20.0 * s), false);
            return;
        }
        if let Some(m) = self.pack_status.lock().clone() {
            centered_lines(ui, &m, w / 2.0, 6.0 * s, w * 0.9, 8.0 * s, 0xFFFF80FF, false);
        }
        // Viseur
        let c = 15.0 * s;
        if !ui.sprite("hud/crosshair", Rect::new(w / 2.0 - c / 2.0, h / 2.0 - c / 2.0, c, c), 0xFFFFFFFF) {
            ui.fill(Rect::new(w / 2.0 - s / 2.0, h / 2.0 - 5.0 * s, s, 10.0 * s), 0xFFFFFFC0);
            ui.fill(Rect::new(w / 2.0 - 5.0 * s, h / 2.0 - s / 2.0, 10.0 * s, s), 0xFFFFFFC0);
        }
        // Hotbar
        let hb = Rect::new(w / 2.0 - 91.0 * s, h - 22.0 * s, 182.0 * s, 22.0 * s);
        ui.sprite("hud/hotbar", hb, 0xFFFFFFFF);
        let sel = Rect::new(hb.x - s + self.slot as f32 * 20.0 * s, hb.y - s, 24.0 * s, 23.0 * s);
        ui.sprite("hud/hotbar_selection", sel, 0xFFFFFFFF);
        for i in 0..9 {
            ui.zone(&format!("slot:{i}"), Rect::new(hb.x + i as f32 * 20.0 * s, hb.y, 20.0 * s, 22.0 * s));
        }
        if let Some(client) = self.client() {
            self.draw_status(ui, &client, hb);
        }
        self.draw_overlays(ui);
        // Chat (les 10 dernières lignes)
        let chat: Vec<crate::rich::Line> = self.net.state.lock().chat.iter().rev().take(10).cloned().collect();
        let line = 9.0 * s;
        // En tactile, le chat va en haut à gauche (comme Bedrock) pour ne pas passer sous la croix.
        let top_chat = self.touch_mode;
        let shown: Vec<&crate::rich::Line> = if top_chat { chat.iter().take(6).rev().collect() } else { chat.iter().collect() };
        let mut y = if top_chat { 14.0 * s } else { h - 40.0 * s };
        for l in shown {
            let tw = ui.rich_width(l, 8.0 * s);
            ui.fill(Rect::new(2.0 * s, y - s, tw + 4.0 * s, line), 0x00000070);
            ui.rich(l, 4.0 * s, y, 8.0 * s);
            y += if top_chat { line } else { -line };
        }
        if self.screen == Screen::Chat {
            let r = Rect::new(2.0 * s, h - 36.0 * s, w - 4.0 * s, 12.0 * s);
            ui.fill(r, 0x000000A0);
            ui.text(&format!("{}_", self.chat_text), r.x + 2.0 * s, r.y + 2.0 * s, 8.0 * s, 0xFFFFFFFF, true);
            if self.touch_mode {
                ui.touch_button("send", "Envoyer", Rect::new(w - 70.0 * s, 4.0 * s, 66.0 * s, 18.0 * s), false);
                ui.touch_button("close_chat", "Fermer", Rect::new(w - 140.0 * s, 4.0 * s, 66.0 * s, 18.0 * s), false);
            }
        }
        if self.show_tab && self.screen == Screen::Game {
            self.draw_tab(ui);
        }
        // Infos (coordonnées, fps)
        let info = format!("{:.0} ips  XYZ {:.1} / {:.1} / {:.1}", self.fps, self.pos_cur.x, self.pos_cur.y - 1.62, self.pos_cur.z);
        ui.text(&info, 2.0 * s, 2.0 * s, 8.0 * s, 0xFFFFFFFF, true);

        if self.touch_mode && self.screen == Screen::Game {
            // Croix directionnelle façon Bedrock (en bas à gauche).
            let b = 26.0 * s;
            let pad = Rect::new(12.0 * s, h - 3.0 * b - 12.0 * s, 3.0 * b, 3.0 * b);
            ui.zone("dpad", pad);
            let (dx, dy) = self.dpad;
            let arrows = [("^", 1.0, 0.0, dy < -0.3), ("<", 0.0, 1.0, dx < -0.3), (">", 2.0, 1.0, dx > 0.3), ("v", 1.0, 2.0, dy > 0.3)];
            for (label, cx, cy, on) in arrows {
                let r = Rect::new(pad.x + cx * b + 2.0, pad.y + cy * b + 2.0, b - 4.0, b - 4.0);
                ui.fill(r, if on { 0xFFFFFF70 } else { 0x00000060 });
                ui.frame(r, 1.0 * s, 0xFFFFFF90);
                ui.text_centered(label, r.x + r.w / 2.0, r.y + (r.h - 8.0 * s) / 2.0, 8.0 * s, 0xFFFFFFFF);
            }
            // Accroupi au centre (bascule), sprint en haut à gauche de la croix.
            let center = Rect::new(pad.x + b + 2.0, pad.y + b + 2.0, b - 4.0, b - 4.0);
            ui.touch_button("sneak", "s", center, self.keys.sneak);
            ui.touch_button("sprint", ">>", Rect::new(pad.x + 2.0, pad.y + 2.0, b - 4.0, b - 4.0), self.keys.sprint);
            // Saut en bas à droite.
            ui.touch_button("jump", "Saut", Rect::new(w - 12.0 * s - b * 1.4, h - 12.0 * s - b * 1.4, b * 1.4, b * 1.4), self.keys.jump);
            // Inventaire : bouton « … » à droite de la barre d'objets, comme Bedrock.
            let hb = Rect::new(w / 2.0 - 91.0 * s, h - 22.0 * s, 182.0 * s, 22.0 * s);
            ui.touch_button("inv", "...", Rect::new(hb.x + hb.w + 2.0 * s, hb.y, 22.0 * s, 22.0 * s), false);
            // Haut d'écran : chat et pause.
            ui.touch_button("chat", "Chat", Rect::new(w / 2.0 - 60.0 * s, 4.0 * s, 56.0 * s, 16.0 * s), false);
            ui.touch_button("pause", "II", Rect::new(w - 24.0 * s, 4.0 * s, 20.0 * s, 16.0 * s), false);
            ui.touch_button("tab", "Joueurs", Rect::new(w / 2.0 + 4.0 * s, 4.0 * s, 56.0 * s, 16.0 * s), self.show_tab);
        }
    }
}

fn load_assets(data: &PathBuf, status: &Mutex<String>, rt: &tokio::runtime::Handle, server_packs: &[PathBuf]) -> anyhow::Result<Loaded> {
    let jar = rt.block_on(assets::ensure_client_jar(data, |m| *status.lock() = m))?;
    *status.lock() = "Lecture des ressources…".into();
    let res = Resources::open(&jar, &data.join("resourcepacks"), server_packs)?;
    *status.lock() = "Traductions…".into();
    if let Err(e) = rt.block_on(crate::lang::ensure(data)) {
        log::warn!("langue {} indisponible : {e}", crate::lang::LANG);
    }
    crate::lang::load(data, &res);
    *status.lock() = "Sons…".into();
    if let Err(e) = rt.block_on(crate::sound::ensure_index(data)) {
        log::warn!("index des sons indisponible : {e}");
    }
    *status.lock() = "Préparation des modèles de blocs…".into();
    let t0 = Instant::now();
    let mut baker = ModelBaker::new(&res);
    let mut baked = Vec::with_capacity(BlockState::MAX_STATE as usize + 1);
    for id in 0..=BlockState::MAX_STATE {
        let st = BlockState::try_from(id).unwrap_or(BlockState::AIR);
        baked.push(baker.bake(st));
    }
    // Modèles d'objets (avant l'atlas : leurs textures de bloc doivent y être).
    let mut item_models = Vec::new();
    {
        use azalea::registry::builtin::ItemKind;
        use azalea::registry::Registry;
        let mut id = 1;
        while let Some(k) = ItemKind::from_u32(id) {
            let ms = baker.item_layers(k.to_str(), &crate::itemdef::Ctx::default());
            if !ms.is_empty() {
                item_models.push((k.to_str().to_string(), ms));
            }
            id += 1;
        }
    }
    *status.lock() = "Assemblage des textures…".into();
    let mut atlas = Atlas::build(&res, &baker.textures.names);
    for &t in &baker.textures.forced_translucent {
        if let Some(v) = atlas.translucent.get_mut(t as usize) {
            *v = true;
        }
    }
    for b in baked.iter_mut() {
        models::finalize(b, &atlas.opaque, &atlas.translucent);
    }
    *status.lock() = "Icônes des objets…".into();
    let icons: Vec<(String, image::RgbaImage)> = item_models
        .iter()
        .filter_map(|(name, ms)| crate::items::render_layers(&res, &atlas, ms, None).map(|img| (format!("item:{name}"), img)))
        .collect();
    log::info!("{} icônes d'objets sur {} objets", icons.len(), item_models.len());
    log::info!(
        "{} états de bloc, {} textures (atlas {}x{}) en {:.1} s",
        baked.len(),
        baker.textures.names.len(),
        atlas.image.width(),
        atlas.image.height(),
        t0.elapsed().as_secs_f32()
    );
    let res = Arc::new(res);
    let ui = UiAtlas::build(&res, icons);
    let reg = BlockRegistry {
        baked,
        atlas,
        fluid_tex: [0, 1],
        grass_map: res.read_png("minecraft/textures/colormap/grass.png"),
        foliage_map: res.read_png("minecraft/textures/colormap/foliage.png"),
        biomes: Default::default(),
    };
    Ok(Loaded { reg: Arc::new(reg), res, ui })
}

fn w_center(r: Rect) -> f32 {
    r.x + r.w / 2.0
}

/// Positions des étoiles (directions unitaires), taille et rotation, tirées une fois pour toutes.
fn stars() -> &'static [(Vec3, f32, f32)] {
    static STARS: std::sync::OnceLock<Vec<(Vec3, f32, f32)>> = std::sync::OnceLock::new();
    STARS.get_or_init(|| {
        let mut seed: u64 = 10842;
        let mut rnd = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 40) as f32) / (1u64 << 24) as f32
        };
        let mut out = Vec::new();
        while out.len() < 1500 {
            let v = Vec3::new(rnd() * 2.0 - 1.0, rnd() * 2.0 - 1.0, rnd() * 2.0 - 1.0);
            let size = 0.15 + rnd() * 0.1;
            let spin = rnd() * std::f32::consts::TAU;
            let l = v.length_squared();
            if l > 0.01 && l < 1.0 {
                out.push((v.normalize(), size, spin));
            }
        }
        out
    })
}

/// Entité d'affichage à dessiner (position relative à l'ancre du rendu).
pub struct DispInst {
    pub id: i32,
    pub pos: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub light: (u8, u8),
}

struct EntTrack {
    prev: Vec3,
    cur: Vec3,
    at: Instant,
    limb: f32,
    amount: f32,
}

/// Coupe un texte en lignes d'au plus `n` caractères (aux espaces si possible).
fn wrap(s: &str, n: usize) -> Vec<String> {
    let mut out = Vec::new();
    for para in s.lines() {
        let mut line = String::new();
        for word in para.split(' ') {
            let mut word = word.to_string();
            while word.chars().count() > n {
                if !line.is_empty() {
                    out.push(std::mem::take(&mut line));
                }
                let head: String = word.chars().take(n).collect();
                word = word.chars().skip(n).collect();
                out.push(head);
            }
            if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > n {
                out.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(&word);
        }
        out.push(line);
    }
    out
}

/// Texte centré, découpé à `max_w` ; `up` : le bloc finit à `y` (il remonte) au lieu d'y commencer.
fn centered_lines(ui: &mut Ui, text: &str, cx: f32, y: f32, max_w: f32, size: f32, color: u32, up: bool) {
    let lines = wrap_text(ui, text, max_w, size);
    let step = size * 1.4;
    // Vers le haut, sans sortir de l'écran.
    let mut y = if up { (y - step * (lines.len().saturating_sub(1)) as f32).max(size * 0.5) } else { y };
    for l in &lines {
        ui.text_centered(l, cx, y, size, color);
        y += step;
    }
}

/// Découpe un texte en lignes de largeur `max_w` (mots entiers, sauts de ligne conservés).
fn wrap_text(ui: &Ui, text: &str, max_w: f32, size: f32) -> Vec<String> {
    let mut out = Vec::new();
    for para in text.lines() {
        let mut line = String::new();
        for word in para.split_whitespace() {
            let cand = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if !line.is_empty() && ui.text_width(&cand, size) > max_w {
                out.push(std::mem::replace(&mut line, word.to_string()));
            } else {
                line = cand;
            }
        }
        out.push(line);
    }
    out
}

/// Maillages des entités d'affichage (repère relatif à l'ancre du rendu).
fn build_displays(tr: &crate::display::Tracker, models: &mut crate::display::Models, loaded: &Loaded, disps: &[DispInst], cam: (f32, f32), out: &mut DispMeshes) {
    use crate::display::{block_shade, entity_shade, orientation, Kind};
    use crate::mesh::Vertex;
    use glam::Mat4;
    let now = Instant::now();
    let push = |m: &mut (Vec<Vertex>, Vec<u32>), pos: [Vec3; 4], uv: [[f32; 2]; 4], color: [u8; 4], light: [u8; 4]| {
        let base = m.0.len() as u32;
        for i in 0..4 {
            m.0.push(Vertex { pos: pos[i].to_array(), uv: uv[i], color, light });
        }
        m.1.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    };
    for d in disps {
        let Some(net) = tr.displays.get(&d.id) else { continue };
        let base = Mat4::from_translation(d.pos) * orientation(net.billboard, d.yaw, d.pitch, cam.0, cam.1) * net.tf_at(now).mat();
        let (sky, blk) = crate::display::light(net.brightness, d.light);
        let light = [sky * 17, blk * 17, 0, 0];
        match net.kind {
            Kind::Item => {
                let Some(stack) = &net.item else { continue };
                let Some(mesh) = models.item_mesh(stack, net.item_ctx) else { continue };
                let m = base * Mat4::from_rotation_y(std::f32::consts::PI);
                let nm = glam::Mat3::from_mat4(m);
                for q in mesh.iter() {
                    let k = if q.shade { entity_shade((nm * q.normal).normalize_or_zero()) } else { 1.0 };
                    let c = [(q.tint[0] * k * 255.0) as u8, (q.tint[1] * k * 255.0) as u8, (q.tint[2] * k * 255.0) as u8, 255];
                    push(&mut out.model, q.pos.map(|p| m.transform_point3(p)), q.uv, c, light);
                }
            }
            Kind::Block => {
                let Some(bs) = net.block else { continue };
                let Some(b) = loaded.reg.baked.get(bs.id() as usize) else { continue };
                let nm = glam::Mat3::from_mat4(base);
                for q in &b.quads {
                    let (uv0, uvs) = loaded.reg.atlas.rect(q.tex);
                    let uv = q.uv.map(|u| [uv0[0] + u.x.clamp(0.0005, 0.9995) * uvs[0], uv0[1] + u.y.clamp(0.0005, 0.9995) * uvs[1]]);
                    let n = nm * Vec3::from(models::DIRS[q.normal].map(|x| x as f32));
                    let k = if q.shade { block_shade(n) } else { 1.0 };
                    let t = match q.tint {
                        models::Tint::None => [1.0; 3],
                        models::Tint::Foliage | models::Tint::Birch | models::Tint::Spruce => [0.47, 0.67, 0.18],
                        models::Tint::Water => [0.25, 0.46, 0.89],
                        _ => [0.57, 0.74, 0.35],
                    };
                    let c = [(t[0] * k * 255.0) as u8, (t[1] * k * 255.0) as u8, (t[2] * k * 255.0) as u8, 255];
                    push(&mut out.block, q.pos.map(|p| base.transform_point3(p)), uv, c, light);
                }
            }
            Kind::Text => {
                let Some(text) = &net.text else { continue };
                // Lignes (retours à la ligne du composant).
                let mut lines: Vec<crate::rich::Line> = vec![Vec::new()];
                for sp in text {
                    for (i, part) in sp.text.split('\n').enumerate() {
                        if i > 0 {
                            lines.push(Vec::new());
                        }
                        if !part.is_empty() {
                            let mut s = sp.clone();
                            s.text = part.to_string();
                            lines.last_mut().unwrap().push(s);
                        }
                    }
                }
                let mut ui = Ui::new(&loaded.ui, 100000.0, 100000.0);
                let widths: Vec<f32> = lines.iter().map(|l| ui.rich_width(l, 8.0)).collect();
                let w = widths.iter().cloned().fold(0.0, f32::max);
                // Hauteur de ligne du jeu : 9 + 1.
                let h = lines.len() as f32 * 10.0 - 1.0;
                let bg = net.background as u32;
                if (bg >> 24) > 0 {
                    ui.fill(Rect::new(-1.0, -1.0, w + 1.0, h + 1.0), (bg << 8) | (bg >> 24));
                }
                for (i, l) in lines.iter().enumerate() {
                    let x = if net.flags & 0x08 != 0 {
                        0.0
                    } else if net.flags & 0x10 != 0 {
                        w - widths[i]
                    } else {
                        (w - widths[i]) / 2.0
                    };
                    ui.rich(l, x, i as f32 * 10.0, 8.0);
                }
                // TextDisplayRenderer : demi-tour (Y), échelle -0,025, recentrage, texte au-dessus du point.
                let m = base * Mat4::from_rotation_y(std::f32::consts::PI) * Mat4::from_scale(Vec3::splat(-0.025)) * Mat4::from_translation(Vec3::new(1.0 - w / 2.0, -h, 0.0));
                let alpha = net.opacity as f32 / 255.0;
                let off = out.text.0.len() as u32;
                for v in &ui.verts {
                    let p = m.transform_point3(Vec3::new(v.pos[0], v.pos[1], 0.0));
                    let a = (v.color[3] as f32 * if net.opacity == 255 || net.opacity == 0 { 1.0 } else { alpha }) as u8;
                    out.text.0.push(Vertex { pos: p.to_array(), uv: v.uv, color: [v.color[0], v.color[1], v.color[2], a], light });
                }
                out.text.1.extend(ui.idx.iter().map(|i| i + off));
            }
        }
    }
}
