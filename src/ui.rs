//! Interface 2D : atlas d'interface (police du jeu, hotbar, viseur), texte,
//! boutons et zones tactiles.

use crate::assets::{split_id, Resources};
use crate::render::UiVertex;
use image::RgbaImage;
use std::collections::HashMap;

#[derive(Clone, Copy)]
pub struct Glyph {
    uv: [f32; 4],
    /// Taille en pixels « police » et décalage vertical.
    w: f32,
    h: f32,
    y: f32,
    advance: f32,
}

pub struct UiAtlas {
    pub image: RgbaImage,
    sprites: HashMap<String, [f32; 4]>,
    glyphs: HashMap<char, Glyph>,
    /// Avances des caractères sans dessin (provider « space », glyphes vides).
    spaces: HashMap<char, f32>,
    white: [f32; 4],
}

impl UiAtlas {
    /// Coordonnées (u0, v0, u1, v1) d'un sprite de l'atlas.
    pub fn uv(&self, name: &str) -> Option<[f32; 4]> {
        self.sprites.get(name).copied()
    }

    /// Remplace le contenu d'un sprite (même taille) ; false s'il n'existe pas.
    pub fn blit(&mut self, name: &str, img: &RgbaImage) -> bool {
        let Some(uv) = self.uv(name) else { return false };
        let (w, h) = (self.image.width() as f32, self.image.height() as f32);
        let (x, y) = ((uv[0] * w).round() as i64, (uv[1] * h).round() as i64);
        if ((uv[2] - uv[0]) * w).round() as u32 != img.width() || ((uv[3] - uv[1]) * h).round() as u32 != img.height() {
            return false;
        }
        image::imageops::replace(&mut self.image, img, x, y);
        true
    }

    /// Petit atlas de secours (police 8×8 du domaine public), disponible avant le
    /// téléchargement du jeu : sert à afficher l'avancement et les erreurs de chargement.
    pub fn basic() -> UiAtlas {
        use font8x8::UnicodeFonts;
        let chars: Vec<(char, [u8; 8])> = (0x20u32..0x7F)
            .chain(0xA0..0x100)
            .filter_map(char::from_u32)
            .filter_map(|c| font8x8::BASIC_FONTS.get(c).or_else(|| font8x8::LATIN_FONTS.get(c)).map(|g| (c, g)))
            .collect();
        let (fw, fh) = (256u32, 128u32);
        let mut image = RgbaImage::new(fw, fh);
        for y in 0..4 {
            for x in 0..4 {
                image.put_pixel(x, y, image::Rgba([255, 255, 255, 255]));
            }
        }
        let mut glyphs = HashMap::new();
        for (i, (c, g)) in chars.iter().enumerate() {
            let (gx, gy) = (8 + (i as u32 % 31) * 8, (i as u32 / 31) * 8);
            let mut wmax = 0;
            for (row, bits) in g.iter().enumerate() {
                for col in 0..8u32 {
                    if bits >> col & 1 == 1 {
                        image.put_pixel(gx + col, gy + row as u32, image::Rgba([255, 255, 255, 255]));
                        wmax = wmax.max(col + 1);
                    }
                }
            }
            if wmax == 0 {
                continue;
            }
            glyphs.insert(
                *c,
                Glyph {
                    uv: [gx as f32 / fw as f32, gy as f32 / fh as f32, (gx + wmax) as f32 / fw as f32, (gy + 8) as f32 / fh as f32],
                    w: wmax as f32,
                    h: 8.0,
                    y: 0.0,
                    advance: wmax as f32 + 1.0,
                },
            );
        }
        let white = [0.5 / fw as f32, 0.5 / fh as f32, 2.0 / fw as f32, 2.0 / fh as f32];
        UiAtlas { image, sprites: HashMap::new(), glyphs, spaces: HashMap::new(), white }
    }

    pub fn build(res: &Resources, icons: Vec<(String, RgbaImage)>) -> UiAtlas {
        let mut pieces: Vec<(String, RgbaImage)> = Vec::new();
        let mut white = RgbaImage::new(4, 4);
        white.pixels_mut().for_each(|p| *p = image::Rgba([255, 255, 255, 255]));
        pieces.push(("white".into(), white));
        for s in ["hud/crosshair", "hud/hotbar", "hud/hotbar_selection", "hud/heart/full", "hud/heart/container", "hud/heart/half", "hud/food_full", "hud/food_empty", "hud/food_half", "hud/experience_bar_background", "hud/experience_bar_progress", "hud/heart/hardcore_full", "widget/button", "widget/button_highlighted", "icon/ping_1", "icon/ping_2", "icon/ping_3", "icon/ping_4", "icon/ping_5", "icon/ping_unknown"] {
            if let Some(img) = res.read_png(&format!("minecraft/textures/gui/sprites/{s}.png")) {
                pieces.push((s.to_string(), img));
            }
        }
        for t in crate::inv::TEXTURES {
            if let Some(img) = res.read_png(&format!("minecraft/textures/gui/container/{t}.png")) {
                pieces.push((format!("container/{t}"), img));
            }
        }
        for t in ["sun", "moon/full_moon", "moon/waning_gibbous", "moon/third_quarter", "moon/waning_crescent", "moon/new_moon", "moon/waxing_crescent", "moon/first_quarter", "moon/waxing_gibbous"] {
            if let Some(img) = res.read_png(&format!("minecraft/textures/environment/celestial/{t}.png")) {
                pieces.push((format!("celestial/{t}"), img));
            }
        }
        for path in crate::entities::TEXTURES {
            if let Some(img) = res.read_png(&format!("minecraft/textures/{path}.png")) {
                pieces.push((path.to_string(), img));
            }
        }
        for d in crate::skins::DEFAULTS {
            if let Some(img) = res.read_png(&format!("minecraft/textures/entity/player/{d}.png")) {
                pieces.push((format!("entity/player/{d}"), img));
            }
        }
        for i in 0..crate::skins::SLOTS {
            pieces.push((format!("skin/{i}"), RgbaImage::new(64, 64)));
        }
        for i in 0..crate::icons::SLOTS {
            pieces.push((format!("dicon/{i}"), RgbaImage::new(crate::icons::SIZE, crate::icons::SIZE)));
        }
        if let Some(img) = res.read_png("minecraft/textures/gui/title/background/panorama_0.png") {
            pieces.push(("panorama".into(), image::imageops::resize(&img, 256, 256, image::imageops::FilterType::Triangle)));
        }
        if let Some(img) = res.read_png("minecraft/textures/block/dirt.png") {
            pieces.push(("dirt".into(), img));
        }
        // Police « minecraft:default » : celle du jeu, plus les ajouts des packs (les packs
        // de serveur y rangent leurs icônes et fonds de menu en caractères privés).
        let mut providers: Vec<serde_json::Value> = Vec::new();
        let mut files: Vec<serde_json::Value> =
            res.read_all("minecraft/font/default.json").iter().filter_map(|b| serde_json::from_slice(b).ok()).collect();
        files.reverse(); // le pack le plus prioritaire d'abord : le premier qui définit un caractère gagne
        files.extend(res.read_json("minecraft/font/include/default.json"));
        files.extend(res.read_json("minecraft/font/include/space.json"));
        for f in &files {
            if let Some(a) = f.get("providers").and_then(|p| p.as_array()) {
                providers.extend(a.iter().cloned());
            }
        }
        // (caractère, pièce, hauteur rendue, ascent, largeur et hauteur utiles en pixels source)
        let mut glyph_pieces: Vec<(char, usize, f32, i32, u32, u32)> = Vec::new();
        let mut spaces: HashMap<char, f32> = HashMap::new();
        let mut seen: std::collections::HashSet<char> = std::collections::HashSet::new();
        let mut sheets = 0;
        for p in &providers {
            let ty = p.get("type").and_then(|t| t.as_str()).unwrap_or("").trim_start_matches("minecraft:");
            if ty == "space" {
                if let Some(m) = p.get("advances").and_then(|a| a.as_object()) {
                    for (k, v) in m {
                        if let (Some(c), Some(a)) = (k.chars().next(), v.as_f64()) {
                            if seen.insert(c) {
                                spaces.insert(c, a as f32);
                            }
                        }
                    }
                }
                continue;
            }
            if ty != "bitmap" {
                continue;
            }
            let Some(file) = p.get("file").and_then(|f| f.as_str()) else { continue };
            let (ns, path) = split_id(file);
            let Some(img) = res.read_png(&format!("{ns}/textures/{path}")) else { continue };
            sheets += 1;
            let height = p.get("height").and_then(|h| h.as_f64()).unwrap_or(8.0) as f32;
            let ascent = p.get("ascent").and_then(|h| h.as_i64()).unwrap_or(7) as i32;
            let rows: Vec<Vec<char>> = p
                .get("chars")
                .and_then(|c| c.as_array())
                .map(|a| a.iter().filter_map(|r| r.as_str()).map(|r| r.chars().collect()).collect())
                .unwrap_or_default();
            let nrows = rows.len().max(1) as u32;
            let ncols = rows.iter().map(|r| r.len()).max().unwrap_or(16).max(1) as u32;
            let (cw, ch) = (img.width() / ncols, img.height() / nrows);
            if cw == 0 || ch == 0 {
                continue;
            }
            for (r, row) in rows.iter().enumerate() {
                for (c, chr) in row.iter().enumerate() {
                    if *chr == '\0' || *chr == ' ' || seen.contains(chr) {
                        continue;
                    }
                    seen.insert(*chr);
                    let cell = image::imageops::crop_imm(&img, c as u32 * cw, r as u32 * ch, cw, ch).to_image();
                    let wmax = (0..cw).rev().find(|&x| (0..ch).any(|y| cell.get_pixel(x, y)[3] > 0)).map(|x| x + 1).unwrap_or(0);
                    if wmax == 0 {
                        // glyphe vide : rien à dessiner, mais il compte pour l'avance
                        spaces.insert(*chr, 0.0);
                        continue;
                    }
                    let mut cell = image::imageops::crop_imm(&cell, 0, 0, wmax, ch).to_image();
                    // Les grands glyphes (fonds de menu) sont réduits pour tenir dans l'atlas.
                    let k = (96.0 / ch as f32).min(256.0 / wmax as f32).min(1.0);
                    if k < 1.0 {
                        let (nw, nh) = (((wmax as f32 * k).round() as u32).max(1), ((ch as f32 * k).round() as u32).max(1));
                        cell = image::imageops::resize(&cell, nw, nh, image::imageops::FilterType::Triangle);
                    }
                    glyph_pieces.push((*chr, pieces.len(), height, ascent, wmax, ch));
                    pieces.push((format!("glyph:{}", *chr as u32), cell));
                }
            }
        }
        log::info!("police : {} planches, {} glyphes, {} espaces", sheets, glyph_pieces.len(), spaces.len());

        pieces.extend(icons);
        // Rangement en étagères, des plus hautes aux plus basses (atlas compact, ≤ 2048).
        let width = 2048u32;
        let mut order: Vec<usize> = (0..pieces.len()).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(pieces[i].1.height()));
        let mut x = 0u32;
        let mut y = 0u32;
        let mut shelf = 0u32;
        let mut places = vec![(0u32, 0u32); pieces.len()];
        for &i in &order {
            let img = &pieces[i].1;
            if x + img.width() > width {
                x = 0;
                y += shelf + 1;
                shelf = 0;
            }
            places[i] = (x, y);
            x += img.width() + 1;
            shelf = shelf.max(img.height());
        }
        let height = (y + shelf + 1).next_power_of_two();
        let mut image = RgbaImage::new(width, height);
        let (fw, fh) = (width as f32, height as f32);
        let mut sprites = HashMap::new();
        for ((name, img), (px, py)) in pieces.iter().zip(&places) {
            image::imageops::replace(&mut image, img, *px as i64, *py as i64);
            sprites.insert(name.clone(), [*px as f32 / fw, *py as f32 / fh, (px + img.width()) as f32 / fw, (py + img.height()) as f32 / fh]);
        }
        let mut glyphs = HashMap::new();
        for (chr, piece, height, ascent, wsrc, hsrc) in glyph_pieces {
            let (px, py) = places[piece];
            let img = &pieces[piece].1;
            let scale = height / hsrc as f32;
            glyphs.insert(
                chr,
                Glyph {
                    uv: [px as f32 / fw, py as f32 / fh, (px + img.width()) as f32 / fw, (py + img.height()) as f32 / fh],
                    w: wsrc as f32 * scale,
                    h: height,
                    y: (7 - ascent) as f32,
                    advance: wsrc as f32 * scale + 1.0,
                },
            );
        }
        let white = sprites["white"];
        let white = [white[0] + 0.5 / fw, white[1] + 0.5 / fh, white[0] + 2.0 / fw, white[1] + 2.0 / fh];
        UiAtlas { image, sprites, glyphs, spaces, white }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && py >= self.y && px < self.x + self.w && py < self.y + self.h
    }
    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
}

pub fn rgba(c: u32) -> [u8; 4] {
    [(c >> 24) as u8, (c >> 16) as u8, (c >> 8) as u8, c as u8]
}

/// Constructeur d'une image d'interface (mode immédiat).
pub struct Ui<'a> {
    pub atlas: &'a UiAtlas,
    pub verts: Vec<UiVertex>,
    pub idx: Vec<u32>,
    /// Taille d'un pixel d'interface en pixels écran.
    pub scale: f32,
    pub width: f32,
    pub height: f32,
    /// Zones cliquables de cette image : (identifiant, zone).
    pub zones: Vec<(String, Rect)>,
}

impl<'a> Ui<'a> {
    pub fn new(atlas: &'a UiAtlas, width: f32, height: f32) -> Ui<'a> {
        let scale = (height / 270.0).floor().clamp(1.0, 8.0);
        Ui { atlas, verts: Vec::new(), idx: Vec::new(), scale, width, height, zones: Vec::new() }
    }

    fn quad(&mut self, r: Rect, uv: [f32; 4], color: [u8; 4]) {
        let b = self.verts.len() as u32;
        let v = |x, y, u, w| UiVertex { pos: [x, y], uv: [u, w], color };
        self.verts.push(v(r.x, r.y, uv[0], uv[1]));
        self.verts.push(v(r.x, r.y + r.h, uv[0], uv[3]));
        self.verts.push(v(r.x + r.w, r.y + r.h, uv[2], uv[3]));
        self.verts.push(v(r.x + r.w, r.y, uv[2], uv[1]));
        self.idx.extend_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
    }

    pub fn fill(&mut self, r: Rect, color: u32) {
        let uv = self.atlas.white;
        self.quad(r, uv, rgba(color));
    }

    pub fn frame(&mut self, r: Rect, t: f32, color: u32) {
        self.fill(Rect::new(r.x, r.y, r.w, t), color);
        self.fill(Rect::new(r.x, r.y + r.h - t, r.w, t), color);
        self.fill(Rect::new(r.x, r.y, t, r.h), color);
        self.fill(Rect::new(r.x + r.w - t, r.y, t, r.h), color);
    }

    pub fn has_sprite(&self, name: &str) -> bool {
        self.atlas.sprites.contains_key(name)
    }

    /// Partie gauche d'un sprite (barre d'XP) : `frac` de 0 à 1.
    pub fn sprite_part(&mut self, name: &str, r: Rect, frac: f32, color: u32) {
        if let Some(uv) = self.atlas.sprites.get(name).copied() {
            let f = frac.clamp(0.0, 1.0);
            self.quad(Rect::new(r.x, r.y, r.w * f, r.h), [uv[0], uv[1], uv[0] + (uv[2] - uv[0]) * f, uv[3]], rgba(color));
        }
    }

    /// Morceau d'une texture de `size`×`size` pixels : `src` = (x, y, l, h) en pixels.
    pub fn sprite_src(&mut self, name: &str, src: [f32; 4], size: f32, r: Rect, color: u32) {
        if let Some(uv) = self.atlas.sprites.get(name).copied() {
            let (du, dv) = ((uv[2] - uv[0]) / size, (uv[3] - uv[1]) / size);
            let sub = [uv[0] + src[0] * du, uv[1] + src[1] * dv, uv[0] + (src[0] + src[2]) * du, uv[1] + (src[1] + src[3]) * dv];
            self.quad(r, sub, rgba(color));
        }
    }

    pub fn sprite(&mut self, name: &str, r: Rect, color: u32) -> bool {
        match self.atlas.sprites.get(name).copied() {
            Some(uv) => {
                self.quad(r, uv, rgba(color));
                true
            }
            None => false,
        }
    }

    /// Fond en mosaïque (terre assombrie, comme les menus du jeu).
    pub fn tiled(&mut self, name: &str, r: Rect, tile: f32, color: u32) {
        let Some(uv) = self.atlas.sprites.get(name).copied() else { return };
        let mut y = r.y;
        while y < r.y + r.h {
            let mut x = r.x;
            while x < r.x + r.w {
                self.quad(Rect::new(x, y, tile, tile), uv, rgba(color));
                x += tile;
            }
            y += tile;
        }
    }

    pub fn text_width(&self, s: &str, size: f32) -> f32 {
        let k = size / 8.0;
        s.chars().map(|c| self.advance(c)).sum::<f32>() * k
    }

    fn advance(&self, c: char) -> f32 {
        if c == ' ' {
            return 4.0;
        }
        if let Some(g) = self.atlas.glyphs.get(&c) {
            return g.advance;
        }
        if let Some(a) = self.atlas.spaces.get(&c) {
            return *a;
        }
        // Caractères privés sans glyphe (polices de pack non chargées) : on ne laisse pas de trou.
        if ('\u{E000}'..='\u{F8FF}').contains(&c) {
            0.0
        } else {
            6.0
        }
    }

    /// Texte à la police du jeu ; `size` = hauteur d'une ligne en pixels écran.
    pub fn text(&mut self, s: &str, x: f32, y: f32, size: f32, color: u32, shadow: bool) -> f32 {
        let k = size / 8.0;
        if shadow {
            let a = color & 0xFF;
            let sc = ((color >> 2) & 0x3F3F3F00) | a;
            self.text(s, x + k, y + k, size, sc, false);
        }
        let mut cx = x;
        for c in s.chars() {
            if let Some(g) = self.atlas.glyphs.get(&c).copied() {
                self.quad(Rect::new(cx, y + g.y * k, g.w * k, g.h * k), g.uv, rgba(color));
                cx += g.advance * k;
            } else {
                cx += self.advance(c) * k;
            }
        }
        cx - x
    }

    /// Largeur d'une ligne de texte riche (le gras avance d'un pixel de plus par caractère).
    pub fn rich_width(&self, l: &crate::rich::Line, size: f32) -> f32 {
        let k = size / 8.0;
        l.iter().map(|s| self.text_width(&s.text, size) + if s.bold { s.text.chars().count() as f32 * k } else { 0.0 }).sum()
    }

    /// Ligne de texte riche (couleurs, gras), avec ombre comme dans le jeu.
    pub fn rich(&mut self, l: &crate::rich::Line, x: f32, y: f32, size: f32) -> f32 {
        let k = size / 8.0;
        let mut cx = x;
        for s in l {
            let col = (s.color << 8) | 0xFF;
            if s.bold {
                for c in s.text.chars() {
                    let t = c.to_string();
                    self.text(&t, cx + k, y, size, col, true);
                    cx += self.text(&t, cx, y, size, col, true) + k;
                }
            } else {
                cx += self.text(&s.text, cx, y, size, col, true);
            }
        }
        cx - x
    }

    /// Infobulle façon jeu (fond violet foncé, liseré) près de (x, y), gardée dans l'écran.
    pub fn tooltip(&mut self, lines: &[crate::rich::Line], x: f32, y: f32, s: f32) {
        if lines.is_empty() {
            return;
        }
        let size = 8.0 * s;
        let w = lines.iter().map(|l| self.rich_width(l, size)).fold(0.0f32, f32::max);
        // Première ligne (nom) un peu détachée, comme dans le jeu.
        let h = lines.len() as f32 * 10.0 * s + if lines.len() > 1 { 2.0 * s } else { 0.0 } - 2.0 * s;
        let px = (x + 12.0 * s).min(self.width - w - 4.0 * s).max(4.0 * s);
        let py = (y - 12.0 * s).min(self.height - h - 4.0 * s).max(4.0 * s);
        let r = Rect::new(px - 3.0 * s, py - 3.0 * s, w + 6.0 * s, h + 6.0 * s);
        self.fill(r, 0x100010F0);
        self.frame(Rect::new(r.x + s, r.y + s, r.w - 2.0 * s, r.h - 2.0 * s), s, 0x5000FF50);
        let mut ly = py;
        for (i, l) in lines.iter().enumerate() {
            self.rich(l, px, ly, size);
            ly += 10.0 * s + if i == 0 { 2.0 * s } else { 0.0 };
        }
    }

    pub fn text_centered(&mut self, s: &str, cx: f32, y: f32, size: f32, color: u32) {
        let w = self.text_width(s, size);
        self.text(s, cx - w / 2.0, y, size, color, true);
    }

    /// Bouton façon Minecraft ; renvoie sa zone.
    pub fn button(&mut self, id: &str, label: &str, r: Rect, hot: bool) -> Rect {
        let s = self.scale;
        self.fill(r, if hot { 0xFFFFFFFF } else { 0x000000FF });
        let inner = Rect::new(r.x + s, r.y + s, r.w - 2.0 * s, r.h - 2.0 * s);
        self.fill(inner, if hot { 0x7B86C6FF } else { 0x6F6F6FFF });
        self.fill(Rect::new(inner.x, inner.y, inner.w, s), 0xAAAAAAFF);
        self.fill(Rect::new(inner.x, inner.y + inner.h - s * 2.0, inner.w, s * 2.0), 0x4A4A4AFF);
        let size = 8.0 * s;
        self.text_centered(label, r.x + r.w / 2.0, r.y + (r.h - size) / 2.0, size, 0xFFFFFFFF);
        self.zones.push((id.to_string(), r));
        r
    }

    /// Bouton tactile translucide (contrôles façon Bedrock).
    pub fn touch_button(&mut self, id: &str, label: &str, r: Rect, pressed: bool) {
        self.fill(r, if pressed { 0xFFFFFF70 } else { 0x00000060 });
        self.frame(r, self.scale.max(2.0) * 0.5, 0xFFFFFF90);
        let size = 8.0 * self.scale;
        self.text_centered(label, r.x + r.w / 2.0, r.y + (r.h - size) / 2.0, size, 0xFFFFFFFF);
        self.zones.push((id.to_string(), r));
    }

    pub fn zone(&mut self, id: &str, r: Rect) {
        self.zones.push((id.to_string(), r));
    }
}

/// Clavier virtuel AZERTY (touches : texte, ou identifiants spéciaux).
pub const KEYBOARD_ROWS: [&[&str]; 4] = [
    &["1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "-", "<-"],
    &["a", "z", "e", "r", "t", "y", "u", "i", "o", "p", "/", "."],
    &["q", "s", "d", "f", "g", "h", "j", "k", "l", "m", ":", "_"],
    &["MAJ", "w", "x", "c", "v", "b", "n", "é", "è", "à", "SPACE", "OK"],
];

/// Dessine le clavier virtuel en bas d'écran ; zones « key:<touche> ».
pub fn draw_keyboard(ui: &mut Ui, shift: bool) -> Rect {
    let rows = KEYBOARD_ROWS.len() as f32;
    let kh = (ui.height * 0.09).max(40.0);
    let top = ui.height - kh * rows - 8.0;
    let area = Rect::new(0.0, top - 6.0, ui.width, ui.height - top + 6.0);
    ui.fill(area, 0x101010E0);
    for (r, row) in KEYBOARD_ROWS.iter().enumerate() {
        let kw = ui.width / row.len() as f32;
        for (c, key) in row.iter().enumerate() {
            let rect = Rect::new(c as f32 * kw + 3.0, top + r as f32 * kh + 3.0, kw - 6.0, kh - 6.0);
            let label = match *key {
                "SPACE" => "espace".to_string(),
                k if shift && k.len() == 1 => k.to_uppercase(),
                k => k.to_string(),
            };
            ui.touch_button(&format!("key:{key}"), &label, rect, *key == "MAJ" && shift);
        }
    }
    area
}
