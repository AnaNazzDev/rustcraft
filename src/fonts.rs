//! Polices des packs autres que `minecraft:default`, chargées à la demande.
//! Les HUD de serveur (BetterHud) déclarent des milliers de polices (une par élément
//! et par position) : on ne lit un fichier de police, puis une planche, qu'au premier
//! caractère demandé. Les cellules dessinées sont rangées dans une zone réservée de
//! l'atlas d'interface (« fontdyn »), vidée quand elle est pleine.
//!
//! Métriques reprises du jeu (BitmapProvider) : haut du glyphe = 7 − ascent,
//! échelle = height / hauteur de cellule, avance = (int)(0,5 + largeur utile × échelle) + 1,
//! le quad couvre toute la cellule.

use crate::assets::{split_id, Resources};
use image::RgbaImage;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Taille de la zone réservée dans l'atlas d'interface.
pub const REGION_W: u32 = 2048;
pub const REGION_H: u32 = 1024;
/// Côté maximal d'une cellule stockée (les plus grandes sont réduites).
const MAX_CELL: u32 = 256;
/// Pixels de planches gardés décodés avant de vider le cache.
const MAX_FILE_PX: u64 = 16 << 20;

#[derive(Clone)]
enum Entry {
    Space(f32),
    Bitmap { file: Arc<str>, cx: u32, cy: u32, cw: u32, ch: u32, height: f32, ascent: i32 },
}

/// Glyphe d'une police de pack, en pixels « police » (8 par ligne).
#[derive(Clone, Copy, Debug)]
pub struct DynGlyph {
    pub uv: Option<[f32; 4]>,
    pub w: f32,
    pub h: f32,
    /// Décalage vertical du haut du glyphe ; énorme pour les HUD encodés (calcul en f64).
    pub y: f64,
    pub advance: f32,
}

#[derive(Clone, Copy)]
struct Metric {
    w: f32,
    h: f32,
    y: f64,
    advance: f32,
    /// Cellule à dessiner (fichier, cx, cy) ; None pour un espace ou un glyphe vide.
    drawn: bool,
}

pub struct FontCache {
    res: Option<Arc<Resources>>,
    fonts: HashMap<Arc<str>, Arc<HashMap<char, Entry>>>,
    metrics: HashMap<(Arc<str>, char), Option<Metric>>,
    dims: HashMap<Arc<str>, Option<(u32, u32)>>,
    files: HashMap<Arc<str>, Option<Arc<RgbaImage>>>,
    files_px: u64,
    cells: HashMap<(Arc<str>, u32, u32), [f32; 4]>,
    /// Zone réservée : position dans l'atlas, taille de l'atlas.
    origin: (u32, u32),
    atlas: (u32, u32),
    pub region: RgbaImage,
    shelf: (u32, u32, u32),
    pub dirty: bool,
}

impl FontCache {
    pub fn new(res: Option<Arc<Resources>>, origin: (u32, u32), atlas: (u32, u32), size: (u32, u32)) -> FontCache {
        FontCache {
            res,
            fonts: HashMap::new(),
            metrics: HashMap::new(),
            dims: HashMap::new(),
            files: HashMap::new(),
            files_px: 0,
            cells: HashMap::new(),
            origin,
            atlas,
            region: RgbaImage::new(size.0, size.1),
            shelf: (0, 0, 0),
            dirty: false,
        }
    }

    pub fn set_resources(&mut self, res: Arc<Resources>) {
        self.res = Some(res);
    }

    pub fn origin(&self) -> (u32, u32) {
        self.origin
    }

    /// Glyphe `c` de la police `font` ; None si la police ne le définit pas.
    /// `draw` : on a besoin des coordonnées dans l'atlas (sinon, seulement de l'avance).
    pub fn glyph(&mut self, font: &Arc<str>, c: char, draw: bool) -> Option<DynGlyph> {
        let key = (font.clone(), c);
        let m = match self.metrics.get(&key) {
            Some(m) => *m,
            None => {
                let m = self.metric(font, c);
                self.metrics.insert(key, m);
                m
            }
        }?;
        let uv = if draw && m.drawn { self.cell(font, c) } else { None };
        Some(DynGlyph { uv, w: m.w, h: m.h, y: m.y, advance: m.advance })
    }

    fn font(&mut self, font: &Arc<str>) -> Arc<HashMap<char, Entry>> {
        if let Some(f) = self.fonts.get(font) {
            return f.clone();
        }
        let mut chars = HashMap::new();
        let mut seen = HashSet::new();
        self.load_font(font, &mut chars, &mut seen);
        let f = Arc::new(chars);
        self.fonts.insert(font.clone(), f.clone());
        f
    }

    fn load_font(&mut self, font: &str, chars: &mut HashMap<char, Entry>, seen: &mut HashSet<String>) {
        if !seen.insert(font.to_string()) || seen.len() > 32 {
            return;
        }
        let Some(res) = self.res.clone() else { return };
        let (ns, path) = split_id(font);
        let mut files: Vec<serde_json::Value> =
            res.read_all(&format!("{ns}/font/{path}.json")).iter().filter_map(|b| serde_json::from_slice(b).ok()).collect();
        files.reverse(); // le pack le plus prioritaire d'abord : le premier fournisseur gagne
        for f in &files {
            let Some(providers) = f.get("providers").and_then(|p| p.as_array()) else { continue };
            for p in providers {
                let ty = p.get("type").and_then(|t| t.as_str()).unwrap_or("").trim_start_matches("minecraft:");
                match ty {
                    "space" => {
                        if let Some(m) = p.get("advances").and_then(|a| a.as_object()) {
                            for (k, v) in m {
                                if let (Some(c), Some(a)) = (k.chars().next(), v.as_f64()) {
                                    chars.entry(c).or_insert(Entry::Space(a as f32));
                                }
                            }
                        }
                    }
                    "reference" => {
                        if let Some(id) = p.get("id").and_then(|i| i.as_str()) {
                            self.load_font(id, chars, seen);
                        }
                    }
                    "bitmap" => {
                        let Some(file) = p.get("file").and_then(|f| f.as_str()) else { continue };
                        let (fns, fpath) = split_id(file);
                        let file: Arc<str> = Arc::from(format!("{fns}/textures/{fpath}"));
                        let Some((iw, ih)) = self.dims(&file) else { continue };
                        let rows: Vec<Vec<char>> = p
                            .get("chars")
                            .and_then(|c| c.as_array())
                            .map(|a| a.iter().filter_map(|r| r.as_str()).map(|r| r.chars().collect()).collect())
                            .unwrap_or_default();
                        let nrows = rows.len().max(1) as u32;
                        let ncols = rows.iter().map(|r| r.len()).max().unwrap_or(1).max(1) as u32;
                        let (cw, ch) = (iw / ncols, ih / nrows);
                        if cw == 0 || ch == 0 {
                            continue;
                        }
                        let height = p.get("height").and_then(|h| h.as_f64()).unwrap_or(8.0) as f32;
                        let ascent = p.get("ascent").and_then(|h| h.as_i64()).unwrap_or(7) as i32;
                        for (r, row) in rows.iter().enumerate() {
                            for (col, chr) in row.iter().enumerate() {
                                if *chr == '\0' {
                                    continue;
                                }
                                chars.entry(*chr).or_insert_with(|| Entry::Bitmap {
                                    file: file.clone(),
                                    cx: col as u32 * cw,
                                    cy: r as u32 * ch,
                                    cw,
                                    ch,
                                    height,
                                    ascent,
                                });
                            }
                        }
                    }
                    _ => {} // ttf, unihex : non gérés (repli sur la police par défaut)
                }
            }
        }
    }

    /// Taille d'une planche, lue dans l'en-tête PNG seulement.
    fn dims(&mut self, file: &Arc<str>) -> Option<(u32, u32)> {
        if let Some(d) = self.dims.get(file) {
            return *d;
        }
        let d = self.res.as_ref().and_then(|r| r.read(file)).and_then(|b| {
            image::ImageReader::with_format(std::io::Cursor::new(b), image::ImageFormat::Png).into_dimensions().ok()
        });
        self.dims.insert(file.clone(), d);
        d
    }

    fn image(&mut self, file: &Arc<str>) -> Option<Arc<RgbaImage>> {
        if let Some(i) = self.files.get(file) {
            return i.clone();
        }
        if self.files_px > MAX_FILE_PX {
            self.files.clear();
            self.files_px = 0;
        }
        let img = self.res.as_ref().and_then(|r| r.read_png(file)).map(Arc::new);
        if let Some(i) = &img {
            self.files_px += i.width() as u64 * i.height() as u64;
        }
        self.files.insert(file.clone(), img.clone());
        img
    }

    fn metric(&mut self, font: &Arc<str>, c: char) -> Option<Metric> {
        let f = self.font(font);
        match f.get(&c)?.clone() {
            Entry::Space(a) => Some(Metric { w: 0.0, h: 0.0, y: 0.0, advance: a, drawn: false }),
            Entry::Bitmap { file, cx, cy, cw, ch, height, ascent } => {
                let img = self.image(&file)?;
                let real = (0..cw)
                    .rev()
                    .find(|&x| (0..ch).any(|y| img.get_pixel(cx + x, cy + y)[3] != 0))
                    .map(|x| x + 1)
                    .unwrap_or(0);
                let scale = height / ch as f32;
                Some(Metric {
                    w: cw as f32 * scale,
                    h: height,
                    y: 7.0 - ascent as f64,
                    advance: (0.5 + real as f32 * scale).floor() + 1.0,
                    drawn: real > 0,
                })
            }
        }
    }

    /// Coordonnées dans l'atlas de la cellule du glyphe (rangée dans la zone au besoin).
    fn cell(&mut self, font: &Arc<str>, c: char) -> Option<[f32; 4]> {
        let Some(Entry::Bitmap { file, cx, cy, cw, ch, .. }) = self.fonts.get(font)?.get(&c).cloned() else { return None };
        let key = (file.clone(), cx, cy);
        if let Some(uv) = self.cells.get(&key) {
            return Some(*uv);
        }
        let img = self.image(&file)?;
        let mut cell = image::imageops::crop_imm(img.as_ref(), cx, cy, cw, ch).to_image();
        let k = (MAX_CELL as f32 / cw.max(ch) as f32).min(1.0);
        if k < 1.0 {
            let (nw, nh) = (((cw as f32 * k).round() as u32).max(1), ((ch as f32 * k).round() as u32).max(1));
            cell = image::imageops::resize(&cell, nw, nh, image::imageops::FilterType::Triangle);
        }
        let (w, h) = (cell.width(), cell.height());
        let (rw, rh) = (self.region.width(), self.region.height());
        if w > rw || h > rh {
            return None;
        }
        let (mut x, mut y, mut sh) = self.shelf;
        if x + w > rw {
            x = 0;
            y += sh + 1;
            sh = 0;
        }
        if y + h > rh {
            // Zone pleine : on repart de zéro (les glyphes utilisés seront rerangés).
            log::info!("polices : zone pleine, vidée ({} cellules)", self.cells.len());
            self.cells.clear();
            self.region.pixels_mut().for_each(|p| *p = image::Rgba([0, 0, 0, 0]));
            (x, y, sh) = (0, 0, 0);
        }
        image::imageops::replace(&mut self.region, &cell, x as i64, y as i64);
        self.shelf = (x + w + 1, y, sh.max(h));
        self.dirty = true;
        let (ax, ay) = (self.origin.0 + x, self.origin.1 + y);
        let (fw, fh) = (self.atlas.0 as f32, self.atlas.1 as f32);
        let uv = [ax as f32 / fw, ay as f32 / fh, (ax + w) as f32 / fw, (ay + h) as f32 / fh];
        self.cells.insert(key, uv);
        Some(uv)
    }
}
