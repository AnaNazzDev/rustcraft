pub mod assets;
pub mod atlas;
pub mod diag;
pub mod display;
pub mod entities;
pub mod fonts;
pub mod game;
pub mod hudshader;
pub mod inv;
pub mod icons;
pub mod itemdef;
pub mod items;
pub mod lang;
pub mod light;
pub mod mesh;
pub mod models;
pub mod net;
pub mod render;
pub mod rich;
pub mod serverpack;
pub mod skins;
pub mod sound;
pub mod ui;

use game::Game;
use render::{Renderer, Target};
use std::path::PathBuf;
use std::sync::Arc;
use winit::application::ApplicationHandler;
use winit::event::{DeviceEvent, ElementState, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{CursorGrabMode, Window, WindowId};

pub struct App {
    data: PathBuf,
    game: Option<Game>,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    cursor: (f32, f32),
    grabbed: bool,
}

impl App {
    pub fn new(data: PathBuf) -> App {
        App { data, game: None, window: None, renderer: None, cursor: (0.0, 0.0), grabbed: false }
    }

    fn update_grab(&mut self) {
        let (Some(w), Some(g)) = (&self.window, &self.game) else { return };
        let want = g.wants_cursor_grab();
        if want != self.grabbed {
            if want {
                let _ = w.set_cursor_grab(CursorGrabMode::Locked).or_else(|_| w.set_cursor_grab(CursorGrabMode::Confined));
            } else {
                let _ = w.set_cursor_grab(CursorGrabMode::None);
            }
            w.set_cursor_visible(!want);
            self.grabbed = want;
        }
    }

    fn key(&mut self, code: KeyCode, down: bool, text: Option<&str>) {
        let Some(g) = &mut self.game else { return };
        if g.typing() {
            if !down {
                return;
            }
            match code {
                KeyCode::Backspace => g.backspace(),
                KeyCode::Enter | KeyCode::NumpadEnter => g.enter(),
                KeyCode::Escape => g.escape(),
                _ => {
                    if let Some(t) = text {
                        g.type_text(t)
                    }
                }
            }
            return;
        }
        let k = &mut g.keys;
        match code {
            // Touches physiques : KeyW est le Z d'un clavier AZERTY.
            KeyCode::KeyW | KeyCode::ArrowUp => k.forward = down,
            KeyCode::KeyS | KeyCode::ArrowDown => k.back = down,
            KeyCode::KeyA | KeyCode::ArrowLeft => k.left = down,
            KeyCode::KeyD | KeyCode::ArrowRight => k.right = down,
            KeyCode::Space => k.jump = down,
            KeyCode::ShiftLeft | KeyCode::ShiftRight => k.sneak = down,
            KeyCode::ControlLeft => {
                if down {
                    k.sprint = true
                }
            }
            KeyCode::Escape if down => g.escape(),
            KeyCode::KeyT | KeyCode::Enter if down => g.open_chat(),
            KeyCode::KeyE if down => g.toggle_inventory(),
            KeyCode::Tab => g.show_tab = down,
            KeyCode::Slash if down => {
                g.open_chat();
                g.type_text("/");
            }
            KeyCode::Digit1 | KeyCode::Digit2 | KeyCode::Digit3 | KeyCode::Digit4 | KeyCode::Digit5 | KeyCode::Digit6 | KeyCode::Digit7 | KeyCode::Digit8 | KeyCode::Digit9 if down => {
                let n = match code {
                    KeyCode::Digit1 => 0,
                    KeyCode::Digit2 => 1,
                    KeyCode::Digit3 => 2,
                    KeyCode::Digit4 => 3,
                    KeyCode::Digit5 => 4,
                    KeyCode::Digit6 => 5,
                    KeyCode::Digit7 => 6,
                    KeyCode::Digit8 => 7,
                    _ => 8,
                };
                g.select_slot(n);
            }
            _ => {}
        }
        if !g.keys.forward {
            g.keys.sprint = g.keys.sprint && g.touch_mode;
        }
        g.touch_mode = false;
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_none() {
            let attrs = Window::default_attributes().with_title("Rustcraft").with_inner_size(winit::dpi::LogicalSize::new(1280, 720));
            let w = Arc::new(el.create_window(attrs).expect("fenêtre"));
            self.window = Some(w);
        }
        let w = self.window.clone().unwrap();
        match &mut self.renderer {
            Some(r) => {
                if !r.has_surface() {
                    if let Err(e) = r.attach(w.clone()) {
                        log::error!("surface : {e:#}");
                    }
                }
            }
            None => match {
                log::info!("initialisation GPU…");
                pollster::block_on(Renderer::new(Target::Window(w.clone())))
            } {
                Ok(r) => {
                    log::info!("GPU prêt");
                    self.renderer = Some(r)
                }
                Err(e) => log::error!("GPU indisponible : {e:#}"),
            },
        }
        if self.game.is_none() {
            self.game = Some(Game::new(self.data.clone()));
        }
        w.request_redraw();
    }

    fn suspended(&mut self, _el: &ActiveEventLoop) {
        if let Some(r) = &mut self.renderer {
            r.drop_surface();
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                if let Some(g) = &self.game {
                    g.save_config();
                    g.net.disconnect();
                }
                el.exit();
            }
            WindowEvent::Resized(s) => {
                if let Some(r) = &mut self.renderer {
                    r.resize(s.width, s.height);
                }
            }
            WindowEvent::RedrawRequested => {
                if let (Some(g), Some(r)) = (&mut self.game, &mut self.renderer) {
                    if r.has_surface() {
                        g.frame(r);
                    }
                }
                self.update_grab();
            }
            WindowEvent::Touch(t) => {
                let width = self.renderer.as_ref().map(|r| r.size.0 as f32).unwrap_or(1000.0);
                if let Some(g) = &mut self.game {
                    let (x, y) = (t.location.x as f32, t.location.y as f32);
                    match t.phase {
                        TouchPhase::Started => g.touch_start(t.id, x, y, width),
                        TouchPhase::Moved => g.touch_move(t.id, x, y),
                        TouchPhase::Ended | TouchPhase::Cancelled => g.touch_end(t.id),
                    }
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    let down = event.state == ElementState::Pressed;
                    let text = event.text.as_ref().map(|t| t.to_string());
                    self.key(code, down, text.as_deref());
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = (position.x as f32, position.y as f32);
                if let Some(g) = &mut self.game {
                    g.pointer = self.cursor;
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if let Some(g) = &mut self.game {
                    let down = state == ElementState::Pressed;
                    match button {
                        MouseButton::Left => g.mouse_click(self.cursor.0, self.cursor.1, true, down),
                        MouseButton::Right => g.mouse_click(self.cursor.0, self.cursor.1, false, down),
                        _ => {}
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if let Some(g) = &mut self.game {
                    let d = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y.signum() as i32,
                        MouseScrollDelta::PixelDelta(p) => p.y.signum() as i32,
                    };
                    g.scroll_slot(d);
                }
            }
            _ => {}
        }
    }

    fn device_event(&mut self, _el: &ActiveEventLoop, _id: winit::event::DeviceId, event: DeviceEvent) {
        if let DeviceEvent::MouseMotion { delta } = event {
            if self.grabbed {
                if let Some(g) = &mut self.game {
                    g.look(delta.0 as f32, delta.1 as f32);
                }
            }
        }
    }

    fn about_to_wait(&mut self, _el: &ActiveEventLoop) {
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }
}

pub fn run(event_loop: EventLoop<()>, data: PathBuf) {
    let mut app = App::new(data);
    if let Err(e) = event_loop.run_app(&mut app) {
        log::error!("boucle d'événements : {e}");
    }
}

#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    use winit::platform::android::EventLoopBuilderExtAndroid;
    // En tout premier : couper les pointeurs marqués d'Android (voir diag::disable_heap_tagging).
    let (tag_before, tag_after, mallopt_ret) = diag::disable_heap_tagging();
    android_logger::init_once(android_logger::Config::default().with_max_level(log::LevelFilter::Info).with_tag("rustcraft"));
    diag::init();
    std::panic::set_hook(Box::new(|p| {
        let th = std::thread::current().name().unwrap_or("?").to_string();
        log::error!("PANIC ({th}) : {p}");
        diag::set_panic(format!("({th}) {p}"));
    }));
    // Dossier externe de l'appli (Android/data/fr.multiverse.rustcraft/files) :
    // on peut y déposer des resource packs depuis un PC ou un gestionnaire de fichiers.
    let data = app
        .external_data_path()
        .or_else(|| app.internal_data_path())
        .unwrap_or_else(|| PathBuf::from("/data/local/tmp/rustcraft"));
    log::info!("démarrage {} : données dans {}", env!("CARGO_PKG_VERSION"), data.display());
    let nbt = match diag::nbt_selftest() {
        Ok(()) => "NBT ok".to_string(),
        Err(e) => format!("NBT EN PANNE : {e}"),
    };
    let startup = format!("pointeurs {tag_before:#04x}→{tag_after:#04x} (mallopt {mallopt_ret}) · {nbt}");
    log::info!("démarrage : {startup}");
    diag::set_startup(startup);
    let event_loop = EventLoop::builder().with_android_app(app).build().expect("event loop");
    run(event_loop, data);
}
