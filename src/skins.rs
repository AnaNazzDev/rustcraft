//! Skins des joueurs : skin du profil (textures.minecraft.net, avec cache disque) ou, à défaut,
//! skin par défaut choisi d'après l'UUID comme le jeu (DefaultPlayerSkin).
//! Les skins téléchargés sont copiés dans des emplacements réservés de l'atlas d'interface.

use crate::ui::UiAtlas;
use anyhow::{anyhow, Result};
use image::RgbaImage;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Instant;
use uuid::Uuid;

/// Emplacements de 64×64 réservés dans l'atlas (`skin/0` …).
pub const SLOTS: usize = 32;

/// Ordre du jeu : 9 skins fins puis les mêmes en large.
pub const DEFAULTS: [&str; 18] = [
    "slim/alex", "slim/ari", "slim/efe", "slim/kai", "slim/makena", "slim/noor", "slim/steve", "slim/sunny", "slim/zuri",
    "wide/alex", "wide/ari", "wide/efe", "wide/kai", "wide/makena", "wide/noor", "wide/steve", "wide/sunny", "wide/zuri",
];

/// Skin à utiliser : nom du sprite dans l'atlas et bras fins ou non.
#[derive(Clone, Debug, PartialEq)]
pub struct Skin {
    pub sprite: String,
    pub slim: bool,
}

/// Skin par défaut d'après l'UUID (`floorMod(uuid.hashCode(), 18)` en Java).
pub fn default_for(uuid: Uuid) -> Skin {
    let (hi, lo) = uuid.as_u64_pair();
    let x = hi ^ lo;
    let hash = ((x >> 32) as u32 ^ x as u32) as i32;
    let i = hash.rem_euclid(DEFAULTS.len() as i32) as usize;
    Skin { sprite: format!("entity/player/{}", DEFAULTS[i]), slim: i < 9 }
}

/// Lit la propriété « textures » du profil : (url du skin, modèle fin).
pub fn profile_skin(textures_b64: &str) -> Option<(String, bool)> {
    use base64::Engine;
    let raw = base64::engine::general_purpose::STANDARD.decode(textures_b64.trim()).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&raw).ok()?;
    let skin = v.get("textures")?.get("SKIN")?;
    let url = skin.get("url")?.as_str()?.to_string();
    let slim = skin.get("metadata").and_then(|m| m.get("model")).and_then(|m| m.as_str()) == Some("slim");
    Some((url, slim))
}

/// Skin du profil (propriété « textures ») ; RC_FORCE_SKIN=url l'impose aux profils
/// qui n'en ont pas (serveurs hors ligne, tests).
pub fn from_profile(props: &azalea::auth::game_profile::GameProfileProperties) -> Option<(String, bool)> {
    props
        .map
        .get("textures")
        .and_then(|t| profile_skin(&t.value))
        .or_else(|| std::env::var("RC_FORCE_SKIN").ok().filter(|u| !u.is_empty()).map(|u| (u, false)))
}

enum State {
    Pending,
    Failed,
    Ready(usize),
}

pub struct Skins {
    by_url: HashMap<String, State>,
    slots: Vec<Option<(String, RgbaImage, Instant)>>,
    tx: mpsc::Sender<(String, Result<RgbaImage>)>,
    rx: mpsc::Receiver<(String, Result<RgbaImage>)>,
    /// Emplacements à recopier dans l'atlas.
    dirty: Vec<usize>,
}

impl Default for Skins {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Skins { by_url: HashMap::new(), slots: (0..SLOTS).map(|_| None).collect(), tx, rx, dirty: Vec::new() }
    }
}

impl Skins {
    /// Sprite du skin téléchargé, ou None (pas encore là : on lance le téléchargement).
    pub fn sprite(&mut self, url: &str, rt: &tokio::runtime::Runtime, data: &Path) -> Option<String> {
        match self.by_url.get(url) {
            Some(State::Ready(i)) => {
                if let Some(s) = &mut self.slots[*i] {
                    s.2 = Instant::now();
                }
                Some(format!("skin/{i}"))
            }
            Some(_) => None,
            None => {
                self.by_url.insert(url.to_string(), State::Pending);
                let (tx, url, dir) = (self.tx.clone(), url.to_string(), data.join("skins"));
                rt.spawn(async move {
                    let r = fetch(&dir, &url).await;
                    let _ = tx.send((url, r));
                });
                None
            }
        }
    }

    /// Range les skins arrivés dans des emplacements libres (ou les moins récemment vus).
    pub fn poll(&mut self) {
        while let Ok((url, res)) = self.rx.try_recv() {
            match res {
                Ok(img) => {
                    let i = match self.slots.iter().position(|s| s.is_none()) {
                        Some(i) => i,
                        None => {
                            let i = (0..SLOTS).min_by_key(|&i| self.slots[i].as_ref().map(|s| s.2)).unwrap_or(0);
                            if let Some((old, _, _)) = &self.slots[i] {
                                self.by_url.remove(old);
                            }
                            i
                        }
                    };
                    self.slots[i] = Some((url.clone(), img, Instant::now()));
                    self.by_url.insert(url, State::Ready(i));
                    self.dirty.push(i);
                }
                Err(e) => {
                    log::warn!("skin {url} : {e:#}");
                    self.by_url.insert(url, State::Failed);
                }
            }
        }
    }

    /// Nouvel atlas (rechargement des ressources) : tout est à recopier.
    pub fn mark_all_dirty(&mut self) {
        self.dirty = (0..SLOTS).filter(|&i| self.slots[i].is_some()).collect();
    }

    /// Recopie les skins en attente dans l'atlas ; true si l'atlas a changé.
    pub fn blit(&mut self, atlas: &mut UiAtlas) -> bool {
        let mut changed = false;
        for i in std::mem::take(&mut self.dirty) {
            if let Some((_, img, _)) = &self.slots[i] {
                changed |= atlas.blit(&format!("skin/{i}"), img);
            }
        }
        changed
    }
}

async fn fetch(dir: &Path, url: &str) -> Result<RgbaImage> {
    std::fs::create_dir_all(dir)?;
    let path: PathBuf = dir.join(format!("{}.png", sha1_smol::Sha1::from(url.as_bytes()).digest()));
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(_) => {
            // Les profils donnent des liens http:// ; le même fichier est servi en https.
            let url = url.replacen("http://", "https://", 1);
            let http = reqwest::Client::builder().user_agent("Minecraft Java/26.2").build()?;
            let b = http.get(&url).send().await?.error_for_status()?.bytes().await?.to_vec();
            std::fs::write(&path, &b)?;
            b
        }
    };
    let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)?.to_rgba8();
    process_legacy(img)
}

/// Mise au format 64×64 et opacité des couches de base, comme `SkinTextureDownloader`.
fn process_legacy(img: RgbaImage) -> Result<RgbaImage> {
    let (w, h) = img.dimensions();
    if w != 64 || (h != 32 && h != 64) {
        return Err(anyhow!("taille de skin inattendue {w}×{h}"));
    }
    let legacy = h == 32;
    let mut im = RgbaImage::new(64, 64);
    image::imageops::replace(&mut im, &img, 0, 0);
    if legacy {
        for y in 32..64 {
            for x in 0..64 {
                im.put_pixel(x, y, image::Rgba([0, 0, 0, 0]));
            }
        }
        let copy = |im: &mut RgbaImage, sx: i32, sy: i32, ox: i32, oy: i32, w: i32, h: i32| {
            for y in 0..h {
                for x in 0..w {
                    let p = *im.get_pixel((sx + x) as u32, (sy + y) as u32);
                    im.put_pixel((sx + ox + (w - 1 - x)) as u32, (sy + oy + y) as u32, p);
                }
            }
        };
        for (sx, sy, ox, oy, w, h) in [
            (4, 16, 16, 32, 4, 4), (8, 16, 16, 32, 4, 4), (0, 20, 24, 32, 4, 12), (4, 20, 16, 32, 4, 12), (8, 20, 8, 32, 4, 12), (12, 20, 16, 32, 4, 12),
            (44, 16, -8, 32, 4, 4), (48, 16, -8, 32, 4, 4), (40, 20, 0, 32, 4, 12), (44, 20, -8, 32, 4, 12), (48, 20, -16, 32, 4, 12), (52, 20, -8, 32, 4, 12),
        ] {
            copy(&mut im, sx, sy, ox, oy, w, h);
        }
    }
    let opaque = |im: &mut RgbaImage, x0: u32, y0: u32, x1: u32, y1: u32| {
        for y in y0..y1 {
            for x in x0..x1 {
                im.get_pixel_mut(x, y).0[3] = 255;
            }
        }
    };
    opaque(&mut im, 0, 0, 32, 16);
    if legacy {
        // Vieux skins : chapeau entièrement opaque = pas de chapeau.
        let all_opaque = (32..64).all(|x| (0..32).all(|y| im.get_pixel(x, y).0[3] >= 128));
        if all_opaque {
            for y in 0..32 {
                for x in 32..64 {
                    im.get_pixel_mut(x, y).0[3] = 0;
                }
            }
        }
    }
    opaque(&mut im, 0, 16, 64, 32);
    opaque(&mut im, 16, 48, 48, 64);
    Ok(im)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaut_par_uuid() {
        let u = Uuid::parse_str("069a79f4-44e9-4726-a5be-fca90e38aaf5").unwrap();
        let (hi, lo) = u.as_u64_pair();
        let x = hi ^ lo;
        let h = ((x >> 32) as u32 ^ x as u32) as i32;
        assert_eq!(default_for(u).sprite, format!("entity/player/{}", DEFAULTS[h.rem_euclid(18) as usize]));
    }

    #[test]
    fn propriete_textures() {
        use base64::Engine;
        let j = r#"{"textures":{"SKIN":{"url":"http://textures.minecraft.net/texture/abc","metadata":{"model":"slim"}}}}"#;
        let b = base64::engine::general_purpose::STANDARD.encode(j);
        assert_eq!(profile_skin(&b), Some(("http://textures.minecraft.net/texture/abc".into(), true)));
    }
}
