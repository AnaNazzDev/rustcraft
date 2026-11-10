//! Version PC (test) : `rustcraft` ouvre une fenêtre.
//! Mode capture sans fenêtre (CI) :
//! `rustcraft --shot out.png --server localhost:25565 --offline Bot --wait 20 [--yaw 0 --pitch 20] [--touch] [--menu] [--tab tab.png]`

use rustcraft::game::{Game, Screen};
use rustcraft::render::{Renderer, Target};
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn arg(name: &str) -> Option<String> {
    let a: Vec<String> = std::env::args().collect();
    a.iter().position(|x| x == name).and_then(|i| a.get(i + 1).cloned())
}

fn flag(name: &str) -> bool {
    std::env::args().any(|x| x == name)
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info,azalea=warn,wgpu=warn,naga=warn")).init();
    rustcraft::diag::init();
    let data = PathBuf::from(arg("--data").unwrap_or_else(|| "rustcraft-data".into()));
    if let Some(out) = arg("--shot") {
        std::process::exit(match shot(data, &out) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("ÉCHEC : {e:#}");
                1
            }
        });
    }
    let el = winit::event_loop::EventLoop::new().expect("event loop");
    rustcraft::run(el, data);
}

fn shot(data: PathBuf, out: &str) -> anyhow::Result<()> {
    let (w, h) = arg("--size")
        .and_then(|s| s.split_once('x').map(|(a, b)| (a.parse().unwrap_or(1280), b.parse().unwrap_or(720))))
        .unwrap_or((1280, 720));
    let mut r = pollster::block_on(Renderer::new(Target::Offscreen(w, h)))?;
    let mut g = Game::new(data);
    g.touch_mode = flag("--touch");
    let t0 = Instant::now();
    while g.loaded.is_none() {
        g.frame(&mut r);
        if t0.elapsed() > Duration::from_secs(300) {
            anyhow::bail!("ressources non chargées : {}", g.loading.lock());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    eprintln!("ressources chargées en {:.1} s", t0.elapsed().as_secs_f32());
    if let Some(p) = arg("--icons") {
        if let Some(l) = &g.loaded {
            l.ui.image.save(&p)?;
        }
    }
    if flag("--menu") {
        let img = g.frame(&mut r).ok_or_else(|| anyhow::anyhow!("pas d'image"))?;
        img.save(out)?;
        return Ok(());
    }
    let server = arg("--server").unwrap_or_else(|| "localhost".into());
    g.cfg.address = server;
    if let Some(n) = arg("--offline") {
        g.cfg.offline_name = n;
    }
    g.cfg.render_distance = arg("--rd").and_then(|v| v.parse().ok()).unwrap_or(6);
    g.connect(true);
    let wait: u64 = arg("--wait").and_then(|v| v.parse().ok()).unwrap_or(20);
    let t1 = Instant::now();
    let coc_shot = arg("--coc");
    while t1.elapsed() < Duration::from_secs(wait) {
        let img = g.frame(&mut r);
        // Code de conduite du serveur : capture de l'écran puis « Accepter ».
        if rustcraft::net::CONFIG.lock().code_of_conduct.is_some() {
            std::thread::sleep(Duration::from_millis(300));
            if let (Some(p), Some(_)) = (&coc_shot, &img) {
                if let Some(img) = g.frame(&mut r) {
                    img.save(p)?;
                }
            }
            eprintln!("code de conduite affiché : accepté");
            g.press("coc_accept", true);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if let Some(cmds) = arg("--chat") {
        for c in cmds.split(';') {
            // « wait:N » : laisse tourner le jeu N secondes entre deux commandes.
            if let Some(n) = c.strip_prefix("wait:").and_then(|n| n.parse::<u64>().ok()) {
                let t = Instant::now();
                while t.elapsed() < Duration::from_secs(n) {
                    g.frame(&mut r);
                    std::thread::sleep(Duration::from_millis(50));
                }
                continue;
            }
            if let Some(cl) = g.net.state.lock().client.clone() {
                cl.chat(c.to_string());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        let t2 = Instant::now();
        let after: u64 = arg("--after").and_then(|v| v.parse().ok()).unwrap_or(5);
        while t2.elapsed() < Duration::from_secs(after) {
            g.frame(&mut r);
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    g.yaw = arg("--yaw").and_then(|v| v.parse().ok()).unwrap_or(0.0);
    g.pitch = arg("--pitch").and_then(|v| v.parse().ok()).unwrap_or(15.0);
    let t3 = Instant::now();
    // --flush N : attente maximale des maillages (0 = aucune, pour les affichages brefs comme l'actionbar).
    let flush: f32 = arg("--flush").and_then(|v| v.parse().ok()).unwrap_or(60.0);
    g.flush_meshes(&mut r, flush);
    eprintln!("maillages finis en {:.1} s", t3.elapsed().as_secs_f32());
    g.frame(&mut r);
    std::thread::sleep(Duration::from_millis(200));
    let img = g.frame(&mut r).ok_or_else(|| anyhow::anyhow!("pas d'image"))?;
    let st = g.net.state.lock();
    eprintln!("écran={:?} connecté={} statut='{}' sections={} triangles={} mondes={} packs={}", g.screen, st.connected, st.status, r.section_count(), r.triangles, st.logins, g.server_pack_count());
    if st.titles.title.is_some() || st.action_bar.is_some() {
        eprintln!(
            "titre={} depuis {:?} ({}/{}/{}), actionbar depuis {:?}",
            st.titles.title.is_some(),
            st.titles.start.map(|t| t.elapsed()),
            st.titles.fade_in,
            st.titles.stay,
            st.titles.fade_out,
            st.action_bar.as_ref().map(|a| a.1.elapsed())
        );
    }
    let ok = st.connected && r.section_count() > 0;
    drop(st);
    img.save(out)?;
    if g.screen != Screen::Game || !ok {
        anyhow::bail!("monde non affiché (voir la capture)");
    }
    if let Some(p) = arg("--tab") {
        // Liste des joueurs (Tab).
        g.show_tab = true;
        for _ in 0..3 {
            g.frame(&mut r);
            std::thread::sleep(Duration::from_millis(300));
        }
        let img = g.frame(&mut r).ok_or_else(|| anyhow::anyhow!("pas d'image"))?;
        img.save(p)?;
        g.show_tab = false;
    }
    if let Some(p) = arg("--inv") {
        // Écran d'inventaire, avec un objet pris en main (clic sur la 1re case de la barre).
        g.toggle_inventory();
        g.frame(&mut r);
        g.press("inv:36", true);
        std::thread::sleep(Duration::from_millis(400));
        g.pointer = (r.size.0 as f32 * 0.7, r.size.1 as f32 * 0.3);
        g.frame(&mut r);
        let img = g.frame(&mut r).ok_or_else(|| anyhow::anyhow!("pas d'image"))?;
        img.save(p)?;
        g.press("inv:36", true);
        std::thread::sleep(Duration::from_millis(300));
        g.toggle_inventory();
    }
    if let Some(p) = arg("--tip") {
        // Infobulle tactile (mode « ? ») sur la 3e case de la barre, et nom de l'objet en main.
        g.select_slot(2);
        g.toggle_inventory();
        g.frame(&mut r);
        g.press("inv_mode:3", true);
        g.press("inv:38", true);
        for _ in 0..4 {
            g.frame(&mut r);
            std::thread::sleep(Duration::from_millis(250));
        }
        let img = g.frame(&mut r).ok_or_else(|| anyhow::anyhow!("pas d'image"))?;
        img.save(&p)?;
        g.press("inv_mode:3", true);
        g.toggle_inventory();
        for _ in 0..3 {
            g.frame(&mut r);
            std::thread::sleep(Duration::from_millis(200));
        }
        let img = g.frame(&mut r).ok_or_else(|| anyhow::anyhow!("pas d'image"))?;
        img.save(p.replace(".png", "-main.png"))?;
    }
    g.net.disconnect();
    Ok(())
}
