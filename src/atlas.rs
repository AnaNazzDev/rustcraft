//! Atlas de textures des blocs (une grille de tuiles carrées).

use crate::assets::{split_id, Resources};
use image::RgbaImage;

pub struct Atlas {
    pub image: RgbaImage,
    pub cols: u32,
    pub tile: u32,
    /// Texture sans pixel transparent.
    pub opaque: Vec<bool>,
    /// Texture avec des pixels semi-transparents (eau, verre teinté, glace…).
    pub translucent: Vec<bool>,
}

impl Atlas {
    pub fn build(res: &Resources, names: &[String]) -> Atlas {
        let mut imgs: Vec<Option<RgbaImage>> = names
            .iter()
            .map(|n| {
                let (ns, p) = split_id(n);
                res.read_png(&format!("{ns}/textures/{p}.png"))
            })
            .collect();
        let tile = imgs
            .iter()
            .flatten()
            .map(|i| i.width())
            .max()
            .unwrap_or(16)
            .clamp(16, 64);
        let cols = (names.len() as f32).sqrt().ceil().max(1.0) as u32;
        let rows = (names.len() as u32).div_ceil(cols).max(1);
        let mut image = RgbaImage::new(cols * tile, rows * tile);
        let mut opaque = Vec::with_capacity(names.len());
        let mut translucent = Vec::with_capacity(names.len());

        for (i, img) in imgs.iter_mut().enumerate() {
            let (cx, cy) = ((i as u32 % cols) * tile, (i as u32 / cols) * tile);
            let mut op = true;
            let mut tr = false;
            match img {
                Some(src) => {
                    let w = src.width();
                    for y in 0..tile {
                        for x in 0..tile {
                            let sx = (x * w / tile).min(w - 1);
                            let sy = (y * w / tile).min(src.height() - 1);
                            let p = *src.get_pixel(sx, sy);
                            if p[3] < 255 {
                                op = false;
                            }
                            if p[3] > 0 && p[3] < 250 {
                                tr = true;
                            }
                            image.put_pixel(cx + x, cy + y, p);
                        }
                    }
                }
                None => {
                    log::debug!("texture manquante : {}", names[i]);
                    for y in 0..tile {
                        for x in 0..tile {
                            let on = ((x * 2 / tile) + (y * 2 / tile)) % 2 == 0;
                            let p = if on { [248, 0, 248, 255] } else { [0, 0, 0, 255] };
                            image.put_pixel(cx + x, cy + y, image::Rgba(p));
                        }
                    }
                }
            }
            opaque.push(op);
            translucent.push(tr);
        }
        Atlas { image, cols, tile, opaque, translucent }
    }

    /// Coin haut-gauche et taille d'une tuile, en UV 0..1 de l'atlas.
    pub fn rect(&self, tex: u32) -> ([f32; 2], [f32; 2]) {
        let w = self.image.width() as f32;
        let h = self.image.height() as f32;
        let x = (tex % self.cols * self.tile) as f32;
        let y = (tex / self.cols * self.tile) as f32;
        ([x / w, y / h], [self.tile as f32 / w, self.tile as f32 / h])
    }
}
