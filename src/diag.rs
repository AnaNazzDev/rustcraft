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
