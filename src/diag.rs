//! Relève les avertissements et erreurs d'azalea (émis via `tracing`) : certaines erreurs de
//! connexion (authentification Mojang notamment) y sont seulement journalisées, sans événement.

use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tracing::field::{Field, Visit};
use tracing::subscriber::Interest;
use tracing::{Event, Level, Metadata, Subscriber};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};

static LAST: Mutex<Option<String>> = Mutex::new(None);
/// Journal détaillé (DEBUG/TRACE d'azalea), seulement pendant une connexion.
static TRACE_ON: AtomicBool = AtomicBool::new(false);
static TRACE: Mutex<Vec<String>> = Mutex::new(Vec::new());
static RECV: AtomicUsize = AtomicUsize::new(0);
static SENT: AtomicUsize = AtomicUsize::new(0);
/// Dernier plantage (panic) : celui de la boucle ECS d'azalea tue sa tâche sans rien dire.
static PANIC: Mutex<Option<String>> = Mutex::new(None);
/// Dernier passage de la boucle ECS d'azalea (pour savoir si elle tourne encore).
static BEAT: Mutex<Option<std::time::Instant>> = Mutex::new(None);

pub fn set_panic(msg: String) {
    *PANIC.lock() = Some(msg);
}

pub fn panic_msg() -> Option<String> {
    PANIC.lock().clone()
}

pub fn beat() {
    *BEAT.lock() = Some(std::time::Instant::now());
}

/// Secondes depuis le dernier passage de la boucle ECS (None : jamais passée).
pub fn since_beat() -> Option<u64> {
    BEAT.lock().map(|t| t.elapsed().as_secs())
}

/// Active ou coupe le journal détaillé (coûteux : à couper une fois en jeu).
pub fn trace(on: bool) {
    if on {
        TRACE.lock().clear();
        *PANIC.lock() = None;
        *BEAT.lock() = None;
        RECV.store(0, Ordering::Relaxed);
        SENT.store(0, Ordering::Relaxed);
    }
    TRACE_ON.store(on, Ordering::Relaxed);
}

/// Paquets bruts reçus / envoyés depuis `trace(true)`, et dernières lignes du journal.
pub fn trace_dump(n: usize) -> (usize, usize, Vec<String>) {
    let t = TRACE.lock();
    let start = t.len().saturating_sub(n);
    (RECV.load(Ordering::Relaxed), SENT.load(Ordering::Relaxed), t[start..].to_vec())
}

/// Dernière erreur ou alerte d'azalea depuis le dernier `clear`.
pub fn last() -> Option<String> {
    LAST.lock().clone()
}

pub fn clear() {
    *LAST.lock() = None;
}

struct Msg(String);

impl Visit for Msg {
    fn record_debug(&mut self, f: &Field, v: &dyn std::fmt::Debug) {
        if !self.0.is_empty() {
            self.0.push(' ');
        }
        if f.name() == "message" {
            self.0 += &format!("{v:?}");
        } else {
            self.0 += &format!("{}={v:?}", f.name());
        }
    }
}

struct Capture;

impl<S: Subscriber> Layer<S> for Capture {
    fn register_callsite(&self, meta: &'static Metadata<'static>) -> Interest {
        if !meta.target().starts_with("azalea") {
            Interest::never()
        } else if *meta.level() <= Level::WARN {
            Interest::always()
        } else {
            // DEBUG/TRACE : décidé à chaque fois selon TRACE_ON.
            Interest::sometimes()
        }
    }

    fn enabled(&self, meta: &Metadata<'_>, _: Context<'_, S>) -> bool {
        meta.target().starts_with("azalea") && (*meta.level() <= Level::WARN || TRACE_ON.load(Ordering::Relaxed))
    }

    fn on_event(&self, ev: &Event<'_>, _: Context<'_, S>) {
        let meta = ev.metadata();
        if !meta.target().starts_with("azalea") {
            return;
        }
        let mut m = Msg(String::new());
        ev.record(&mut m);
        // Dans tracing, un niveau plus bavard est « plus grand » : WARN et ERROR vont dans LAST.
        if *meta.level() > Level::WARN {
            if m.0.starts_with("Reading packet") {
                RECV.fetch_add(1, Ordering::Relaxed);
                return;
            }
            if m.0.starts_with("Writing raw packet") {
                SENT.fetch_add(1, Ordering::Relaxed);
                return;
            }
            let line: String = m.0.chars().take(110).collect();
            log::info!("[{}] {line}", meta.target());
            let mut t = TRACE.lock();
            t.push(line);
            if t.len() > 60 {
                t.remove(0);
            }
            return;
        }
        log::warn!("[{}] {}", meta.target(), m.0);
        *LAST.lock() = Some(m.0);
    }
}

pub fn init() {
    let _ = tracing::subscriber::set_global_default(tracing_subscriber::registry().with(Capture));
}

/// Bilan du démarrage (pointeurs marqués + test NBT), affiché sous le menu.
static STARTUP: Mutex<String> = Mutex::new(String::new());

pub fn startup() -> String {
    STARTUP.lock().clone()
}

pub fn set_startup(s: String) {
    *STARTUP.lock() = s;
}

/// Android 11+ (appli 64 bits, targetSdk ≥ 30) met un marqueur dans l'octet haut des
/// pointeurs du tas (« Tagged Pointers », TBI). simdnbt range le type de chaque tag dans
/// ce même octet (`(kind << 56) | ptr`) : avec un pointeur marqué, le type lu est faux
/// et la lecture des registres (biomes…) plante en configuration. On coupe le marquage
/// (mallopt M_BIONIC_SET_HEAP_TAGGING_LEVEL = NONE, API 31+) : les nouveaux pointeurs
/// n'ont plus de marqueur, et bionic retire toujours celui des anciens à leur libération.
/// Renvoie l'octet haut d'une allocation avant et après.
#[cfg(target_os = "android")]
pub fn disable_heap_tagging() -> (u8, u8, i32) {
    extern "C" {
        fn mallopt(param: i32, value: i32) -> i32;
    }
    const M_BIONIC_SET_HEAP_TAGGING_LEVEL: i32 = -204;
    const M_HEAP_TAGGING_LEVEL_NONE: i32 = 0;
    let top = || {
        let b = Box::new(0u64);
        (std::ptr::addr_of!(*b) as usize >> 56) as u8
    };
    let before = top();
    let ret = unsafe { mallopt(M_BIONIC_SET_HEAP_TAGGING_LEVEL, M_HEAP_TAGGING_LEVEL_NONE) };
    (before, top(), ret)
}

/// Aller-retour NBT fait comme azalea pour les registres : écriture, lecture « borrow »
/// de simdnbt (celle qui range des pointeurs), puis retour en owned.
pub fn nbt_selftest() -> Result<(), String> {
    use simdnbt::owned::{NbtCompound, NbtList, NbtTag};
    let c = NbtCompound::from_values(vec![
        ("effects".into(), NbtTag::String("minecraft:plains".into())),
        ("temperature".into(), NbtTag::Float(0.8)),
        ("seed".into(), NbtTag::Long(1_234_567_890_123)),
        ("scale".into(), NbtTag::Double(0.25)),
        ("ids".into(), NbtTag::IntArray(vec![1, 2, 3])),
        ("bits".into(), NbtTag::LongArray(vec![-1, 7])),
        ("raw".into(), NbtTag::ByteArray(vec![1, 2])),
        ("names".into(), NbtTag::List(NbtList::String(vec!["a".into(), "b".into()]))),
        ("sub".into(), NbtTag::Compound(NbtCompound::from_values(vec![("x".into(), NbtTag::String("y".into()))]))),
    ]);
    let mut bytes = Vec::new();
    c.write(&mut bytes);
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let b = simdnbt::borrow::read_compound(&mut std::io::Cursor::new(&bytes[..])).map_err(|e| format!("{e:?}"))?;
        Ok::<_, String>(simdnbt::borrow::NbtCompound::from(&b).to_owned())
    }));
    match r {
        Ok(Ok(back)) if back == c => Ok(()),
        Ok(Ok(_)) => Err("valeurs différentes".into()),
        Ok(Err(e)) => Err(e),
        Err(_) => {
            let p = PANIC.lock().take().unwrap_or_default();
            Err(format!("plantage {p}"))
        }
    }
}
