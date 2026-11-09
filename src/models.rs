//! Lecture des blockstates et modèles JSON du jeu, et « cuisson » de chaque
//! état de bloc en une liste de quads prêts à mailler.

use crate::assets::{split_id, Resources};
use azalea::block::BlockState;
use glam::{Mat3, Vec2, Vec3};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;

/// Directions dans l'ordre : down, up, north, south, west, east.
pub const DIRS: [[i32; 3]; 6] = [[0, -1, 0], [0, 1, 0], [0, 0, -1], [0, 0, 1], [-1, 0, 0], [1, 0, 0]];

pub fn dir_index(name: &str) -> Option<usize> {
    Some(match name {
        "down" | "bottom" => 0,
        "up" => 1,
        "north" => 2,
        "south" => 3,
        "west" => 4,
        "east" => 5,
        _ => return None,
    })
}

fn dir_from_vec(v: Vec3) -> usize {
    let r = [v.x.round() as i32, v.y.round() as i32, v.z.round() as i32];
    DIRS.iter().position(|d| *d == r).unwrap_or(1)
}

/// Couche de rendu.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Layer {
    Solid,
    Translucent,
}

/// Teinte à appliquer (selon le biome plus tard).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tint {
    None,
    Grass,
    Foliage,
    Birch,
    Spruce,
    Water,
}

#[derive(Clone, Debug)]
pub struct Quad {
    /// Coins en coordonnées bloc (0..1), ordre TL, BL, BR, TR.
    pub pos: [Vec3; 4],
    /// Texture (index dans l'atlas) et UV locaux 0..1.
    pub tex: u32,
    pub uv: [Vec2; 4],
    pub cull: Option<usize>,
    pub normal: usize,
    pub shade: bool,
    pub tint: Tint,
}

#[derive(Default, Debug)]
pub struct Baked {
    pub quads: Vec<Quad>,
    /// Bit d (0..6) : la face d du bloc est pleine et opaque (cache le voisin).
    pub opaque_faces: u8,
    pub translucent: bool,
    /// Fluide à dessiner : 1 = eau, 2 = lave.
    pub fluid: u8,
    pub fluid_level: u8,
    /// Lumière émise (0..15).
    pub emit: u8,
    /// Atténuation de la lumière qui traverse le bloc (15 = opaque).
    pub damp: u8,
}

/// Registre des textures référencées par les modèles.
#[derive(Default)]
pub struct TextureList {
    pub names: Vec<String>,
    /// Textures marquées « force_translucent » par un modèle.
    pub forced_translucent: Vec<u32>,
    index: HashMap<String, u32>,
}

impl TextureList {
    pub fn get(&mut self, name: &str) -> u32 {
        let (ns, p) = split_id(name);
        let key = format!("{ns}:{p}");
        if let Some(i) = self.index.get(&key) {
            return *i;
        }
        let i = self.names.len() as u32;
        self.names.push(key.clone());
        self.index.insert(key, i);
        i
    }
}

pub struct ModelBaker<'a> {
    res: &'a Resources,
    models: HashMap<String, Option<Arc<Value>>>,
    blockstates: HashMap<String, Option<Arc<Value>>>,
    pub textures: TextureList,
}

impl<'a> ModelBaker<'a> {
    pub fn new(res: &'a Resources) -> Self {
        let mut t = TextureList::default();
        // Indices réservés pour les fluides et les textures manquantes.
        t.get("minecraft:block/water_still");
        t.get("minecraft:block/lava_still");
        t.get("minecraft:block/water_flow");
        t.get("minecraft:block/lava_flow");
        Self { res, models: HashMap::new(), blockstates: HashMap::new(), textures: t }
    }

    fn model(&mut self, id: &str) -> Option<Arc<Value>> {
        let (ns, p) = split_id(id);
        let key = format!("{ns}:{p}");
        if let Some(m) = self.models.get(&key) {
            return m.clone();
        }
        let v = self.res.read_json(&format!("{ns}/models/{p}.json")).map(Arc::new);
        self.models.insert(key, v.clone());
        v
    }

    fn blockstate(&mut self, block: &str) -> Option<Arc<Value>> {
        if let Some(b) = self.blockstates.get(block) {
            return b.clone();
        }
        let (ns, p) = split_id(block);
        let v = self.res.read_json(&format!("{ns}/blockstates/{p}.json")).map(Arc::new);
        self.blockstates.insert(block.to_string(), v.clone());
        v
    }

    /// Résout la chaîne de parents : textures fusionnées + éléments du plus proche.
    fn resolve(&mut self, id: &str) -> (HashMap<String, String>, Option<Value>) {
        let mut textures: HashMap<String, String> = HashMap::new();
        let mut elements = None;
        let mut cur = Some(id.to_string());
        let mut guard = 0;
        while let Some(m) = cur.take() {
            guard += 1;
            if guard > 32 {
                break;
            }
            let Some(json) = self.model(&m) else { break };
            if let Some(t) = json.get("textures").and_then(|t| t.as_object()) {
                for (k, v) in t {
                    // 26.x : une texture peut être {"sprite": "...", "force_translucent": true}
                    let (s, forced) = match v {
                        Value::String(s) => (Some(s.as_str()), false),
                        Value::Object(o) => (
                            o.get("sprite").and_then(|s| s.as_str()),
                            o.get("force_translucent").and_then(|b| b.as_bool()).unwrap_or(false),
                        ),
                        _ => (None, false),
                    };
                    if let Some(s) = s {
                        if forced && !s.starts_with('#') {
                            let i = self.textures.get(s);
                            self.textures.forced_translucent.push(i);
                        }
                        textures.entry(k.clone()).or_insert_with(|| s.to_string());
                    }
                }
            }
            if elements.is_none() {
                if let Some(e) = json.get("elements") {
                    elements = Some(e.clone());
                }
            }
            cur = json.get("parent").and_then(|p| p.as_str()).map(|s| s.to_string());
        }
        (textures, elements)
    }

    fn texture_ref(textures: &HashMap<String, String>, r: &str) -> Option<String> {
        let mut cur = r.to_string();
        for _ in 0..16 {
            if let Some(k) = cur.strip_prefix('#') {
                cur = textures.get(k)?.clone();
            } else {
                return Some(cur);
            }
        }
        None
    }

    /// Cuisson d'un état de bloc.
    pub fn bake(&mut self, state: BlockState) -> Baked {
        let mut out = Baked::default();
        if state.is_air() {
            return out;
        }
        let block = state.to_trait();
        let id = block.id().trim_start_matches("minecraft:").to_string();
        let props = block.property_map();
        out.emit = crate::light::emission(&id, &props);
        out.damp = crate::light::base_damp(&id, &props);

        match id.as_str() {
            "water" | "bubble_column" => {
                out.fluid = 1;
                out.fluid_level = props.get("level").and_then(|l| l.parse().ok()).unwrap_or(0);
                out.translucent = true;
            }
            "lava" => {
                out.fluid = 2;
                out.fluid_level = props.get("level").and_then(|l| l.parse().ok()).unwrap_or(0);
            }
            _ => {}
        }
        if props.get("waterlogged") == Some(&"true") || matches!(id.as_str(), "kelp" | "kelp_plant" | "seagrass" | "tall_seagrass") {
            out.fluid = 1;
            out.translucent = true;
        }

        let Some(bs) = self.blockstate(&id) else { return out };
        let mut parts: Vec<Value> = Vec::new();
        if let Some(vars) = bs.get("variants").and_then(|v| v.as_object()) {
            for (key, val) in vars {
                if variant_matches(key, &props) {
                    parts.push(first(val));
                    break;
                }
            }
        } else if let Some(mp) = bs.get("multipart").and_then(|v| v.as_array()) {
            for part in mp {
                let ok = part.get("when").map(|w| when_matches(w, &props)).unwrap_or(true);
                if ok {
                    if let Some(a) = part.get("apply") {
                        parts.push(first(a));
                    }
                }
            }
        }

        let tint = tint_for(&id);
        for p in parts {
            let Some(model) = p.get("model").and_then(|m| m.as_str()) else { continue };
            let rx = p.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
            let ry = p.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
            let uvlock = p.get("uvlock").and_then(|v| v.as_bool()).unwrap_or(false);
            self.bake_model(model, rx, ry, uvlock, tint, &mut out);
        }
        out
    }

    fn bake_model(&mut self, model: &str, rx: f32, ry: f32, _uvlock: bool, tint: Tint, out: &mut Baked) {
        let (textures, elements) = self.resolve(model);
        let Some(Value::Array(elements)) = elements else { return };
        // Rotation du variant : x puis y, autour du centre du bloc.
        let rot = Mat3::from_rotation_y(-ry.to_radians()) * Mat3::from_rotation_x(-rx.to_radians());
        let center = Vec3::splat(0.5);
        for el in &elements {
            let from = vec3(el.get("from")) / 16.0;
            let to = vec3(el.get("to")) / 16.0;
            let shade = el.get("shade").and_then(|s| s.as_bool()).unwrap_or(true);
            let el_rot = element_rotation(el.get("rotation"));
            let Some(faces) = el.get("faces").and_then(|f| f.as_object()) else { continue };
            for (fname, face) in faces {
                let Some(d) = dir_index(fname) else { continue };
                let Some(tref) = face.get("texture").and_then(|t| t.as_str()) else { continue };
                let Some(tname) = Self::texture_ref(&textures, tref) else { continue };
                let tex = self.textures.get(&tname);

                let corners = face_corners(d, from, to);
                let uvr = face
                    .get("uv")
                    .and_then(|u| u.as_array())
                    .map(|a| [f(a, 0), f(a, 1), f(a, 2), f(a, 3)])
                    .unwrap_or_else(|| default_uv(d, from * 16.0, to * 16.0));
                let (u1, v1, u2, v2) = (uvr[0] / 16.0, uvr[1] / 16.0, uvr[2] / 16.0, uvr[3] / 16.0);
                let base = [Vec2::new(u1, v1), Vec2::new(u1, v2), Vec2::new(u2, v2), Vec2::new(u2, v1)];
                let r = (face.get("rotation").and_then(|r| r.as_i64()).unwrap_or(0) / 90).rem_euclid(4) as usize;
                let uv = [base[r % 4], base[(1 + r) % 4], base[(2 + r) % 4], base[(3 + r) % 4]];

                let mut pos = corners;
                if let Some((origin, m)) = &el_rot {
                    for c in pos.iter_mut() {
                        *c = *m * (*c - *origin) + *origin;
                    }
                }
                for c in pos.iter_mut() {
                    *c = rot * (*c - center) + center;
                }
                let n = rot * Vec3::from(DIRS[d].map(|x| x as f32));
                let normal = dir_from_vec(n);
                let cull = face
                    .get("cullface")
                    .and_then(|c| c.as_str())
                    .and_then(dir_index)
                    .map(|cd| dir_from_vec(rot * Vec3::from(DIRS[cd].map(|x| x as f32))));
                let qt = if face.get("tintindex").is_some() { tint } else { Tint::None };
                out.quads.push(Quad { pos, tex, uv, cull, normal, shade, tint: qt });
            }
        }
    }
}

/// Après création de l'atlas : calcule les faces opaques et la couche.
pub fn finalize(b: &mut Baked, tex_opaque: &[bool], tex_translucent: &[bool]) {
    for q in &b.quads {
        let t = q.tex as usize;
        if tex_translucent.get(t).copied().unwrap_or(false) {
            b.translucent = true;
        }
    }
    if b.translucent {
        return;
    }
    for q in &b.quads {
        let Some(c) = q.cull else { continue };
        if c != q.normal || !tex_opaque.get(q.tex as usize).copied().unwrap_or(false) {
            continue;
        }
        // La face couvre-t-elle tout le côté du bloc ?
        let (mn, mx) = q.pos.iter().fold((Vec3::splat(9.0), Vec3::splat(-9.0)), |(a, b), p| (a.min(*p), b.max(*p)));
        let span = mx - mn;
        let full = match c {
            0 | 1 => span.x > 0.999 && span.z > 0.999,
            2 | 3 => span.x > 0.999 && span.y > 0.999,
            _ => span.y > 0.999 && span.z > 0.999,
        };
        if full {
            b.opaque_faces |= 1 << c;
        }
    }
    if b.opaque_faces == 0x3F {
        b.damp = 15;
    }
}

pub fn layer(b: &Baked) -> Layer {
    if b.translucent { Layer::Translucent } else { Layer::Solid }
}

fn tint_for(id: &str) -> Tint {
    match id {
        "grass_block" | "short_grass" | "tall_grass" | "fern" | "large_fern" | "sugar_cane" | "potted_fern" | "bush" => Tint::Grass,
        "birch_leaves" => Tint::Birch,
        "spruce_leaves" => Tint::Spruce,
        "water" | "bubble_column" | "water_cauldron" => Tint::Water,
        "oak_leaves" | "jungle_leaves" | "acacia_leaves" | "dark_oak_leaves" | "mangrove_leaves" | "vine" | "lily_pad" => Tint::Foliage,
        _ => Tint::None,
    }
}

fn first(v: &Value) -> Value {
    match v {
        Value::Array(a) => a.first().cloned().unwrap_or(Value::Null),
        o => o.clone(),
    }
}

fn variant_matches(key: &str, props: &HashMap<&'static str, &'static str>) -> bool {
    if key.is_empty() || key == "normal" {
        return true;
    }
    key.split(',').all(|kv| match kv.split_once('=') {
        Some((k, v)) => props.get(k).is_some_and(|p| *p == v),
        None => true,
    })
}

fn when_matches(w: &Value, props: &HashMap<&'static str, &'static str>) -> bool {
    let Some(obj) = w.as_object() else { return true };
    if let Some(Value::Array(or)) = obj.get("OR") {
        return or.iter().any(|c| when_matches(c, props));
    }
    if let Some(Value::Array(and)) = obj.get("AND") {
        return and.iter().all(|c| when_matches(c, props));
    }
    obj.iter().all(|(k, v)| {
        let want = match v {
            Value::String(s) => s.clone(),
            Value::Bool(b) => b.to_string(),
            Value::Number(n) => n.to_string(),
            _ => return true,
        };
        let have = props.get(k.as_str()).copied().unwrap_or("");
        if let Some(neg) = want.strip_prefix('!') {
            !neg.split('|').any(|o| o == have)
        } else {
            want.split('|').any(|o| o == have)
        }
    })
}

fn f(a: &[Value], i: usize) -> f32 {
    a.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32
}

fn vec3(v: Option<&Value>) -> Vec3 {
    match v.and_then(|v| v.as_array()) {
        Some(a) => Vec3::new(f(a, 0), f(a, 1), f(a, 2)),
        None => Vec3::ZERO,
    }
}

fn element_rotation(r: Option<&Value>) -> Option<(Vec3, Mat3)> {
    let r = r?;
    let origin = vec3(r.get("origin")) / 16.0;
    let rescale = r.get("rescale").and_then(|v| v.as_bool()).unwrap_or(false);
    let (axis, angle) = if let Some(a) = r.get("axis").and_then(|a| a.as_str()) {
        (a.to_string(), r.get("angle").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32)
    } else {
        // Format récent possible : {"x": angle} / {"y": angle} / {"z": angle}
        ["x", "y", "z"]
            .iter()
            .find_map(|k| r.get(*k).and_then(|v| v.as_f64()).map(|a| (k.to_string(), a as f32)))?
    };
    if angle == 0.0 {
        return None;
    }
    let rad = angle.to_radians();
    let mut m = match axis.as_str() {
        "x" => Mat3::from_rotation_x(rad),
        "y" => Mat3::from_rotation_y(rad),
        _ => Mat3::from_rotation_z(rad),
    };
    if rescale {
        let s = 1.0 / rad.cos().abs();
        let scale = match axis.as_str() {
            "x" => Vec3::new(1.0, s, s),
            "y" => Vec3::new(s, 1.0, s),
            _ => Vec3::new(s, s, 1.0),
        };
        m = Mat3::from_diagonal(scale) * m;
    }
    Some((origin, m))
}

/// Coins d'une face, ordre TL, BL, BR, TR vus de l'extérieur.
fn face_corners(d: usize, f: Vec3, t: Vec3) -> [Vec3; 4] {
    let v = Vec3::new;
    match d {
        0 => [v(f.x, f.y, t.z), v(f.x, f.y, f.z), v(t.x, f.y, f.z), v(t.x, f.y, t.z)],
        1 => [v(f.x, t.y, f.z), v(f.x, t.y, t.z), v(t.x, t.y, t.z), v(t.x, t.y, f.z)],
        2 => [v(t.x, t.y, f.z), v(t.x, f.y, f.z), v(f.x, f.y, f.z), v(f.x, t.y, f.z)],
        3 => [v(f.x, t.y, t.z), v(f.x, f.y, t.z), v(t.x, f.y, t.z), v(t.x, t.y, t.z)],
        4 => [v(f.x, t.y, f.z), v(f.x, f.y, f.z), v(f.x, f.y, t.z), v(f.x, t.y, t.z)],
        _ => [v(t.x, t.y, t.z), v(t.x, f.y, t.z), v(t.x, f.y, f.z), v(t.x, t.y, f.z)],
    }
}

fn default_uv(d: usize, f: Vec3, t: Vec3) -> [f32; 4] {
    match d {
        0 => [f.x, 16.0 - t.z, t.x, 16.0 - f.z],
        1 => [f.x, f.z, t.x, t.z],
        2 => [16.0 - t.x, 16.0 - t.y, 16.0 - f.x, 16.0 - f.y],
        3 => [f.x, 16.0 - t.y, t.x, 16.0 - f.y],
        4 => [f.z, 16.0 - t.y, t.z, 16.0 - f.y],
        _ => [16.0 - t.z, 16.0 - t.y, 16.0 - f.z, 16.0 - f.y],
    }
}

/// Modèle d'objet tel qu'affiché dans l'interface.
pub enum ItemModel {
    /// Calques 2D (item/generated) : (texture, teinte RGB ou None).
    Flat(Vec<(String, Option<u32>)>),
    /// Modèle 3D (blocs, etc.) cuit en quads, avec la transformation « gui » et la teinte des faces teintées.
    Block { baked: Baked, rot: Vec3, trans: Vec3, scale: Vec3, tint: Option<u32> },
}

impl ModelBaker<'_> {
    /// Lit `items/<id>.json` et prépare le modèle d'interface de l'objet.
    pub fn item_model(&mut self, item: &str) -> Option<ItemModel> {
        let (ns, p) = split_id(item);
        let def = self.res.read_json(&format!("{ns}/items/{p}.json"))?;
        let (model, tints) = find_item_model(def.get("model")?)?;
        self.item_model_from(&model, &tints)
    }

    /// Modèles à superposer pour une définition d'objet (`ns:id`) dans un contexte donné ;
    /// repli sur le premier modèle trouvé si l'évaluation ne donne rien.
    pub fn item_layers(&mut self, item: &str, ctx: &crate::itemdef::Ctx) -> Vec<ItemModel> {
        let (ns, p) = split_id(item);
        let Some(def) = self.res.read_json(&format!("{ns}/items/{p}.json")) else { return Vec::new() };
        let Some(model) = def.get("model") else { return Vec::new() };
        self.layers_of(model, ctx)
    }

    /// Comme `item_layers`, à partir du champ `model` déjà lu.
    pub fn layers_of(&mut self, model: &Value, ctx: &crate::itemdef::Ctx) -> Vec<ItemModel> {
        let mut layers = Vec::new();
        crate::itemdef::resolve(model, ctx, &mut layers);
        if layers.is_empty() {
            layers.extend(find_item_model(model));
        }
        layers.iter().filter_map(|(m, t)| self.item_model_from(m, t)).collect()
    }

    /// Prépare le modèle d'interface d'un modèle donné (`ns:item/x`) avec ses teintes.
    pub fn item_model_from(&mut self, model: &str, tints: &[Option<u32>]) -> Option<ItemModel> {
        let model = model.to_string();
        // Parcours des parents : calques 2D ? éléments ? transformation gui ?
        let mut generated = false;
        let mut has_elements = false;
        let mut gui: Option<Value> = None;
        let mut cur = Some(model.clone());
        for _ in 0..32 {
            let Some(m) = cur.take() else { break };
            let (_, mp) = split_id(&m);
            if mp == "builtin/generated" || mp == "item/generated" {
                generated = true;
            }
            let Some(json) = self.model(&m) else { break };
            has_elements |= json.get("elements").is_some();
            if gui.is_none() {
                gui = json.get("display").and_then(|d| d.get("gui")).cloned();
            }
            cur = json.get("parent").and_then(|p| p.as_str()).map(|s| s.to_string());
        }
        let (textures, _) = self.resolve(&model);
        if generated && !has_elements {
            let mut layers = Vec::new();
            for i in 0..8 {
                let Some(t) = textures.get(&format!("layer{i}")) else { break };
                let Some(t) = Self::texture_ref(&textures, t) else { break };
                layers.push((t, tints.get(i).copied().flatten()));
            }
            return (!layers.is_empty()).then_some(ItemModel::Flat(layers));
        }
        if !has_elements {
            // Objets « spéciaux » (coffres, têtes, bannières…) : on montre la texture de particules.
            let t = textures.get("particle").and_then(|t| Self::texture_ref(&textures, t))?;
            return Some(ItemModel::Flat(vec![(t, None)]));
        }
        let mut baked = Baked::default();
        self.bake_model(&model, 0.0, 0.0, false, Tint::Grass, &mut baked);
        let g = |k: &str, d: [f32; 3]| -> Vec3 {
            gui.as_ref()
                .and_then(|g| g.get(k))
                .and_then(|a| a.as_array())
                .map(|a| Vec3::new(f(a, 0), f(a, 1), f(a, 2)))
                .unwrap_or(Vec3::from(d))
        };
        let rot = g("rotation", [30.0, 225.0, 0.0]);
        let trans = g("translation", [0.0, 0.0, 0.0]);
        let scale = g("scale", [0.625, 0.625, 0.625]);
        Some(ItemModel::Block { baked, rot, trans, scale, tint: tints.first().copied().flatten() })
    }
}

/// Modèle d'objet en 3D (entités d'affichage, objets tenus) : quads en repère modèle
/// (0..1), ou calques plats, plus la transformation `display.<ctx>` (rotation en degrés,
/// translation en blocs, échelle).
pub enum Model3d {
    Elements(Baked),
    Flat(Vec<String>),
}

pub struct DisplayXf {
    pub rot: Vec3,
    pub trans: Vec3,
    pub scale: Vec3,
}

impl ModelBaker<'_> {
    pub fn model_3d(&mut self, model: &str, ctx: &str) -> Option<(Model3d, Option<DisplayXf>)> {
        let mut generated = false;
        let mut has_elements = false;
        let mut disp: Option<Value> = None;
        let mut cur = Some(model.to_string());
        for _ in 0..32 {
            let Some(m) = cur.take() else { break };
            let (_, mp) = split_id(&m);
            if mp == "builtin/generated" || mp == "item/generated" {
                generated = true;
            }
            let Some(json) = self.model(&m) else { break };
            has_elements |= json.get("elements").is_some();
            if disp.is_none() && !ctx.is_empty() {
                disp = json.get("display").and_then(|d| d.get(ctx)).cloned();
            }
            cur = json.get("parent").and_then(|p| p.as_str()).map(|s| s.to_string());
        }
        // Comme ItemTransform : translation /16 bornée à ±5 blocs, échelle bornée à 4.
        let xf = disp.map(|d| {
            let g = |k: &str, def: f32| d.get(k).and_then(|a| a.as_array()).map(|a| Vec3::new(f(a, 0), f(a, 1), f(a, 2))).unwrap_or(Vec3::splat(def));
            DisplayXf { rot: g("rotation", 0.0), trans: (g("translation", 0.0) / 16.0).clamp(Vec3::splat(-5.0), Vec3::splat(5.0)), scale: g("scale", 1.0).clamp(Vec3::splat(-4.0), Vec3::splat(4.0)) }
        });
        let (textures, _) = self.resolve(model);
        if !has_elements {
            let mut layers = Vec::new();
            if generated {
                for i in 0..8 {
                    let Some(t) = textures.get(&format!("layer{i}")).and_then(|t| Self::texture_ref(&textures, t)) else { break };
                    layers.push(t);
                }
            }
            if layers.is_empty() {
                layers.extend(textures.get("particle").and_then(|t| Self::texture_ref(&textures, t)));
            }
            return (!layers.is_empty()).then_some((Model3d::Flat(layers), xf));
        }
        let mut baked = Baked::default();
        self.bake_model(model, 0.0, 0.0, false, Tint::Grass, &mut baked);
        Some((Model3d::Elements(baked), xf))
    }
}

/// Trouve le premier modèle simple d'une définition d'objet, avec ses teintes.
fn find_item_model(v: &Value) -> Option<(String, Vec<Option<u32>>)> {
    match v {
        Value::Object(o) => {
            let ty = o.get("type").and_then(|t| t.as_str()).unwrap_or("");
            if ty.ends_with("model") && !ty.ends_with("special") {
                if let Some(m) = o.get("model").and_then(|m| m.as_str()) {
                    let tints = o
                        .get("tints")
                        .and_then(|t| t.as_array())
                        .map(|a| a.iter().map(item_tint).collect())
                        .unwrap_or_default();
                    return Some((m.to_string(), tints));
                }
            }
            if ty.ends_with("special") {
                if let Some(b) = o.get("base").and_then(|m| m.as_str()) {
                    return Some((b.to_string(), Vec::new()));
                }
            }
            for k in ["fallback", "on_false", "model", "cases", "entries", "models"] {
                if let Some(x) = o.get(k).and_then(find_item_model) {
                    return Some(x);
                }
            }
            o.values().find_map(find_item_model)
        }
        Value::Array(a) => a.iter().find_map(find_item_model),
        _ => None,
    }
}

fn item_tint(t: &Value) -> Option<u32> {
    let ty = t.get("type").and_then(|t| t.as_str()).unwrap_or("");
    let num = |k: &str| t.get(k).and_then(|v| v.as_i64()).map(|v| v as u32 & 0xFFFFFF);
    match ty.trim_start_matches("minecraft:") {
        "constant" => num("value"),
        "grass" => Some(0x91BD59),
        "foliage" => Some(0x77AB2F),
        _ => num("default").or(Some(0xFFFFFF)),
    }
}
