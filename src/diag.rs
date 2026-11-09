//! Relève les avertissements et erreurs d'azalea (émis via `tracing`) : certaines erreurs de
//! connexion (authentification Mojang notamment) y sont seulement journalisées, sans événement.

use parking_lot::Mutex;
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};

static LAST: Mutex<Option<String>> = Mutex::new(None);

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
    fn on_event(&self, ev: &Event<'_>, _: Context<'_, S>) {
        let meta = ev.metadata();
        // Dans tracing, un niveau plus bavard est « plus grand » : on garde WARN et ERROR.
        if *meta.level() > Level::WARN || !meta.target().starts_with("azalea") {
            return;
        }
        let mut m = Msg(String::new());
        ev.record(&mut m);
        log::warn!("[{}] {}", meta.target(), m.0);
        *LAST.lock() = Some(m.0);
    }
}

pub fn init() {
    let _ = tracing::subscriber::set_global_default(tracing_subscriber::registry().with(Capture));
}
