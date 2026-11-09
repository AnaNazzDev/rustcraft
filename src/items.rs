//! Icônes d'objets pour l'interface, rendues une fois au chargement sur le CPU :
//! objets plats = calques empilés, blocs = rastérisation des quads cuits avec la
//! transformation « gui » du modèle (vue isométrique du jeu).

use crate::assets::{split_id, Resources};
use crate::atlas::Atlas;
use crate::models::{ItemModel, Tint};
use glam::{Mat3, Vec2, Vec3};
use image::{Rgba, RgbaImage};

/// Taille des icônes 3D dans l'atlas d'interface.
pub const ICON: u32 = 32;

/// Rend l'icône d'un objet ; `None` si rien d'affichable.
pub fn render(res: &Resources, atlas: &Atlas, m: &ItemModel) -> Option<RgbaImage> {
    match m {
        ItemModel::Flat(layers) => flat(res, layers),
        ItemModel::Block { baked, rot, trans, scale, tint } => {
            let mut img = RgbaImage::new(ICON, ICON);
            let mut depth = vec![f32::NEG_INFINITY; (ICON * ICON) as usize];
            // Comme le jeu : rotation XYZ (degrés), échelle, translation en 1/16 de bloc.
            let r = Mat3::from_rotation_x(rot.x.to_radians()) * Mat3::from_rotation_y(rot.y.to_radians()) * Mat3::from_rotation_z(rot.z.to_radians());
            let s = ICON as f32;
            let tf = |p: Vec3| -> Vec3 {
                let q = r * ((p - Vec3::splat(0.5)) * *scale) + *trans / 16.0;
                Vec3::new((q.x + 0.5) * s, (0.5 - q.y) * s, q.z)
            };
            let tcol = tint.map(rgb).unwrap_or([1.0; 3]);
            for q in &baked.quads {
                let n = r * Vec3::from(crate::models::DIRS[q.normal].map(|x| x as f32));
                // Lumière d'interface : dessus clair, côtés plus sombres.
                let light = if q.shade { (0.55 + 0.45 * n.y.max(0.0) + 0.25 * n.z.max(0.0)).min(1.0) } else { 1.0 };
                let c = if q.tint != Tint::None { tcol } else { [1.0; 3] };
                let col = [c[0] * light, c[1] * light, c[2] * light];
                let p: Vec<Vec3> = q.pos.iter().map(|p| tf(*p)).collect();
                for (a, b, cc) in [(0, 1, 2), (0, 2, 3)] {
                    raster(&mut img, &mut depth, [p[a], p[b], p[cc]], [q.uv[a], q.uv[b], q.uv[cc]], atlas, q.tex, col);
                }
            }
            img.pixels().any(|p| p[3] > 0).then_some(img)
        }
    }
}

fn flat(res: &Resources, layers: &[(String, Option<u32>)]) -> Option<RgbaImage> {
    let mut out: Option<RgbaImage> = None;
    for (tex, tint) in layers {
        let (ns, p) = split_id(tex);
        let Some(mut img) = res.read_png(&format!("{ns}/textures/{p}.png")) else { continue };
        // Texture animée : première image seulement.
        if img.height() > img.width() {
            img = image::imageops::crop_imm(&img, 0, 0, img.width(), img.width()).to_image();
        }
        if let Some(t) = tint {
            let c = rgb(*t);
            for px in img.pixels_mut() {
                for i in 0..3 {
                    px[i] = (px[i] as f32 * c[i]) as u8;
                }
            }
        }
        match &mut out {
            None => out = Some(img),
            Some(base) => {
                if img.dimensions() != base.dimensions() {
                    img = image::imageops::resize(&img, base.width(), base.height(), image::imageops::FilterType::Nearest);
                }
                image::imageops::overlay(base, &img, 0, 0);
            }
        }
    }
    out
}

/// Superpose les icônes de plusieurs modèles (définitions `composite`) ; `size` force la
/// taille de sortie, sinon c'est la plus grande des couches.
pub fn render_layers(res: &Resources, atlas: &Atlas, ms: &[ItemModel], size: Option<u32>) -> Option<RgbaImage> {
    let imgs: Vec<RgbaImage> = ms.iter().filter_map(|m| render(res, atlas, m)).collect();
    if imgs.len() == 1 && size.is_none() {
        return imgs.into_iter().next();
    }
    let s = size.unwrap_or_else(|| imgs.iter().map(|i| i.width()).max().unwrap_or(16).clamp(16, 64));
    if imgs.is_empty() {
        return None;
    }
    let mut out = RgbaImage::new(s, s);
    for img in imgs {
        let img = if img.dimensions() == (s, s) {
            img
        } else {
            let f = if img.width() > s { image::imageops::FilterType::Triangle } else { image::imageops::FilterType::Nearest };
            image::imageops::resize(&img, s, s, f)
        };
        image::imageops::overlay(&mut out, &img, 0, 0);
    }
    Some(out)
}

fn rgb(c: u32) -> [f32; 3] {
    [((c >> 16) & 255) as f32 / 255.0, ((c >> 8) & 255) as f32 / 255.0, (c & 255) as f32 / 255.0]
}

fn sample(atlas: &Atlas, tex: u32, uv: Vec2) -> Rgba<u8> {
    let t = atlas.tile;
    let (cx, cy) = (tex % atlas.cols * t, tex / atlas.cols * t);
    let x = ((uv.x.clamp(0.0, 0.9999)) * t as f32) as u32;
    let y = ((uv.y.clamp(0.0, 0.9999)) * t as f32) as u32;
    *atlas.image.get_pixel((cx + x).min(atlas.image.width() - 1), (cy + y).min(atlas.image.height() - 1))
}

fn raster(img: &mut RgbaImage, depth: &mut [f32], p: [Vec3; 3], uv: [Vec2; 3], atlas: &Atlas, tex: u32, col: [f32; 3]) {
    let area = (p[1].x - p[0].x) * (p[2].y - p[0].y) - (p[2].x - p[0].x) * (p[1].y - p[0].y);
    if area.abs() < 1e-6 {
        return;
    }
    let (w, h) = (img.width() as i32, img.height() as i32);
    let minx = p.iter().map(|v| v.x).fold(f32::MAX, f32::min).floor().max(0.0) as i32;
    let maxx = (p.iter().map(|v| v.x).fold(f32::MIN, f32::max).ceil() as i32).min(w - 1);
    let miny = p.iter().map(|v| v.y).fold(f32::MAX, f32::min).floor().max(0.0) as i32;
    let maxy = (p.iter().map(|v| v.y).fold(f32::MIN, f32::max).ceil() as i32).min(h - 1);
    for y in miny..=maxy {
        for x in minx..=maxx {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let w0 = ((p[1].x - px) * (p[2].y - py) - (p[2].x - px) * (p[1].y - py)) / area;
            let w1 = ((p[2].x - px) * (p[0].y - py) - (p[0].x - px) * (p[2].y - py)) / area;
            let w2 = 1.0 - w0 - w1;
            if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                continue;
            }
            let z = w0 * p[0].z + w1 * p[1].z + w2 * p[2].z;
            let i = (y * w + x) as usize;
            if z <= depth[i] {
                continue;
            }
            let t = sample(atlas, tex, uv[0] * w0 + uv[1] * w1 + uv[2] * w2);
            if t[3] < 26 {
                continue;
            }
            depth[i] = z;
            img.put_pixel(
                x as u32,
                y as u32,
                Rgba([(t[0] as f32 * col[0]) as u8, (t[1] as f32 * col[1]) as u8, (t[2] as f32 * col[2]) as u8, 255]),
            );
        }
    }
}
