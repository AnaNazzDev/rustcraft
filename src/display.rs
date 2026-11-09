//! Entités d'affichage (`item_display`, `block_display`, `text_display`), dont se servent
//! ModelEngine (un os = un `item_display` monté sur le mob), les hologrammes, les meubles…
//!
//! L'état est tenu à partir des paquets, comme `Display` côté client du jeu :
//! - champ 8 (délai) reçu : l'interpolation repart à `maintenant + délai` ;
//! - champ 9 : durée de l'interpolation (ticks) ;
//! - transformation reçue : départ = valeur interpolée actuelle, arrivée = nouvelle valeur
//!   (translation et échelle linéaires, rotations sphériques).
//!
//! Rendu (DisplayRenderer) : position, orientation (fixe ou face caméra), transformation
//! T·L·S·R ; les objets sont en plus tournés d'un demi-tour (Y), puis transformés selon le
//! contexte d'affichage de leur modèle et recentrés (-0,5).

use crate::assets::{split_id, Resources};
use azalea::protocol::packets::game::ClientboundGamePacket;
use azalea::entity::{EntityDataItem, EntityDataValue};
use azalea_inventory::ItemStack;
use glam::{Mat3, Mat4, Quat, Vec3};
use image::RgbaImage;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Tf {
    pub t: Vec3,
    pub l: Quat,
    pub s: Vec3,
    pub r: Quat,
}

impl Default for Tf {
    fn default() -> Self {
        Tf { t: Vec3::ZERO, l: Quat::IDENTITY, s: Vec3::ONE, r: Quat::IDENTITY }
    }
}

impl Tf {
    pub fn lerp(&self, o: &Tf, k: f32) -> Tf {
        Tf { t: self.t.lerp(o.t, k), l: self.l.slerp(o.l, k), s: self.s.lerp(o.s, k), r: self.r.slerp(o.r, k) }
    }
    pub fn mat(&self) -> Mat4 {
        Mat4::from_translation(self.t) * Mat4::from_quat(self.l) * Mat4::from_scale(self.s) * Mat4::from_quat(self.r)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Item,
    Block,
    Text,
}

pub struct DispNet {
    pub kind: Kind,
    start: Instant,
    delay: i32,
    dur: i32,
    prev: Tf,
    cur: Tf,
    /// Dernières valeurs reçues (les champs absents d'un paquet ne changent pas).
    target: Tf,
    has_state: bool,
    pub posrot: i32,
    pub billboard: u8,
    pub brightness: i32,
    pub item: Option<ItemStack>,
    pub item_ctx: u8,
    pub block: Option<azalea::block::BlockState>,
    pub text: Option<crate::rich::Line>,
    pub line_width: i32,
    pub background: i32,
    pub opacity: u8,
    pub flags: u8,
}

impl DispNet {
    pub fn new(kind: Kind) -> Self {
        DispNet {
            kind,
            start: Instant::now(),
            delay: 0,
            dur: 0,
            prev: Tf::default(),
            cur: Tf::default(),
            target: Tf::default(),
            has_state: false,
            posrot: 0,
            billboard: 0,
            brightness: -1,
            item: None,
            item_ctx: 0,
            block: None,
            text: None,
            line_width: 200,
            background: 0x40000000,
            opacity: 255,
            flags: 0,
        }
    }

    /// Transformation à l'instant `now`.
    pub fn tf_at(&self, now: Instant) -> Tf {
        if self.dur <= 0 {
            return self.cur;
        }
        let since = now.checked_duration_since(self.start).map(|d| d.as_secs_f32()).unwrap_or(0.0);
        let k = (since / (self.dur as f32 * 0.05)).clamp(0.0, 1.0);
        self.prev.lerp(&self.cur, k)
    }

    pub fn apply(&mut self, items: &[EntityDataItem], now: Instant) {
        let (mut restart, mut render) = (false, false);
        let v3 = |v: &azalea::core::position::Vec3f32| Vec3::new(v.x, v.y, v.z);
        let q = |v: &azalea::entity::Quaternion| Quat::from_xyzw(v.x, v.y, v.z, v.w).normalize();
        for it in items {
            match (it.index, &it.value) {
                (8, EntityDataValue::Int(v)) => {
                    self.delay = *v;
                    restart = true;
                }
                (9, EntityDataValue::Int(v)) => self.dur = *v,
                (10, EntityDataValue::Int(v)) => self.posrot = *v,
                (11, EntityDataValue::Vector3(v)) => {
                    self.target.t = v3(v);
                    render = true;
                }
                (12, EntityDataValue::Vector3(v)) => {
                    self.target.s = v3(v);
                    render = true;
                }
                (13, EntityDataValue::Quaternion(v)) => {
                    self.target.l = q(v);
                    render = true;
                }
                (14, EntityDataValue::Quaternion(v)) => {
                    self.target.r = q(v);
                    render = true;
                }
                (15, EntityDataValue::Byte(v)) => self.billboard = *v,
                (16, EntityDataValue::Int(v)) => self.brightness = *v,
                (23, EntityDataValue::ItemStack(s)) if self.kind == Kind::Item => self.item = Some(s.clone()),
                (24, EntityDataValue::Byte(b)) if self.kind == Kind::Item => self.item_ctx = *b,
                (23, EntityDataValue::BlockState(b)) if self.kind == Kind::Block => self.block = Some(*b),
                (23, EntityDataValue::FormattedText(t)) if self.kind == Kind::Text => self.text = Some(crate::rich::line(t, 0xFFFFFF)),
                (24, EntityDataValue::Int(w)) if self.kind == Kind::Text => self.line_width = *w,
                (25, EntityDataValue::Int(c)) if self.kind == Kind::Text => self.background = *c,
                (26, EntityDataValue::Byte(o)) if self.kind == Kind::Text => self.opacity = *o,
                (27, EntityDataValue::Byte(f)) if self.kind == Kind::Text => self.flags = *f,
                _ => {}
            }
        }
        if restart {
            self.start = now + Duration::from_millis(self.delay.max(0) as u64 * 50);
        }
        if render {
            self.prev = if self.dur != 0 && self.has_state { self.tf_at(now) } else { self.target };
            self.cur = self.target;
            self.has_state = true;
        }
    }
}

/// Entités d'affichage et montures, tenues à jour depuis les paquets.
#[derive(Default)]
pub struct Tracker {
    pub displays: HashMap<i32, DispNet>,
    /// Monture → passagers (dans l'ordre du paquet).
    pub passengers: HashMap<i32, Vec<i32>>,
}

impl Tracker {
    pub fn clear(&mut self) {
        self.displays.clear();
        self.passengers.clear();
    }

    pub fn packet(&mut self, p: &ClientboundGamePacket) {
        use azalea::registry::builtin::EntityKind;
        let now = Instant::now();
        match p {
            ClientboundGamePacket::AddEntity(a) => {
                let kind = match a.entity_type {
                    EntityKind::ItemDisplay => Some(Kind::Item),
                    EntityKind::BlockDisplay => Some(Kind::Block),
                    EntityKind::TextDisplay => Some(Kind::Text),
                    _ => None,
                };
                self.passengers.remove(&a.id.0);
                match kind {
                    Some(k) => {
                        self.displays.insert(a.id.0, DispNet::new(k));
                    }
                    None => {
                        self.displays.remove(&a.id.0);
                    }
                }
            }
            ClientboundGamePacket::RemoveEntities(r) => {
                for id in &r.entity_ids {
                    self.displays.remove(&id.0);
                    self.passengers.remove(&id.0);
                }
            }
            ClientboundGamePacket::SetEntityData(d) => {
                if let Some(e) = self.displays.get_mut(&d.id.0) {
                    e.apply(&d.packed_items.0, now);
                }
            }
            ClientboundGamePacket::SetPassengers(s) => {
                // Un passager ne peut avoir qu'une monture.
                let ids: Vec<i32> = s.passengers.iter().map(|p| p.0).collect();
                for list in self.passengers.values_mut() {
                    list.retain(|p| !ids.contains(p));
                }
                if ids.is_empty() {
                    self.passengers.remove(&s.vehicle.0);
                } else {
                    self.passengers.insert(s.vehicle.0, ids);
                }
                self.passengers.retain(|_, l| !l.is_empty());
            }
            _ => {}
        }
    }
}

/// Point d'attache des passagers (EntityTypes : passengerAttachments), index 0.
/// Par défaut : le haut de la boîte de l'entité.
pub fn passenger_attachment(kind: &str, height: f32) -> Vec3 {
    let y = |v: f32| Vec3::new(0.0, v, 0.0);
    match kind {
        "cat" => y(0.5125),
        "minecart" | "chest_minecart" | "command_block_minecart" | "furnace_minecart" | "hopper_minecart" | "spawner_minecart" | "tnt_minecart" => y(0.1875),
        "chicken" => Vec3::new(0.0, 0.7, -0.1),
        "cow" | "mooshroom" => y(1.36875),
        "donkey" | "goat" => y(1.1125),
        "drowned" | "piglin" | "piglin_brute" | "zombie" => y(2.0125),
        "elder_guardian" => y(2.350625),
        "enderman" => y(2.80625),
        "endermite" | "silverfish" => y(0.2375),
        "ender_dragon" => y(3.0),
        "evoker" | "illusioner" | "pillager" | "vindicator" | "zombified_piglin" => y(2.0),
        "fox" => Vec3::new(0.0, 0.6375, -0.25),
        "frog" => Vec3::new(0.0, 0.375, -0.25),
        "ghast" => y(4.0625),
        "happy_ghast" => Vec3::new(0.0, 4.0, 1.7),
        "guardian" => y(0.975),
        "hoglin" | "zoglin" => y(1.49375),
        "horse" => y(1.44375),
        "husk" => y(2.075),
        "llama" | "trader_llama" => Vec3::new(0.0, 1.37, -0.3),
        "mule" => y(1.2125),
        "nautilus" | "zombie_nautilus" => y(1.1375),
        "ocelot" => y(0.6375),
        "parrot" => y(0.4625),
        "phantom" => y(0.3375),
        "pig" => y(0.86875),
        "ravager" => Vec3::new(0.0, 2.2625, -0.0625),
        "sheep" => y(1.2375),
        "skeleton_horse" | "zombie_horse" => y(1.31875),
        "sniffer" => y(2.09375),
        "spider" => y(0.765),
        "turtle" => Vec3::new(0.0, 0.55625, -0.25),
        "vex" => y(0.7375),
        "warden" => y(3.15),
        "witch" => y(2.2625),
        "wolf" => Vec3::new(0.0, 0.81875, -0.0625),
        "zombie_villager" => y(2.125),
        _ => y(height),
    }
}

/// Point d'attache d'un passager sur sa monture (ridingOffset), à retrancher.
pub fn vehicle_attachment(kind: &str) -> Vec3 {
    let off = match kind {
        "allay" | "vex" => 0.04,
        "bogged" | "drowned" | "husk" | "parched" | "piglin" | "piglin_brute" | "skeleton" | "stray" | "zombie" | "zombie_villager" | "zombified_piglin" => -0.7,
        "evoker" | "illusioner" | "pillager" | "vindicator" => -0.6,
        "ghast" | "happy_ghast" => 0.5,
        "giant" => -3.75,
        "phantom" => -0.125,
        "wither_skeleton" => -0.875,
        _ => 0.0,
    };
    Vec3::new(0.0, -off, 0.0)
}

/// Attache tournée selon le lacet de la monture (Vec3.yRot(-yaw)).
pub fn rotate_attach(p: Vec3, yaw_deg: f32) -> Vec3 {
    let a = -yaw_deg.to_radians();
    let (s, c) = a.sin_cos();
    Vec3::new(p.x * c + p.z * s, p.y, p.z * c - p.x * s)
}

/// Orientation de l'entité selon sa contrainte d'affichage (calculateOrientation).
pub fn orientation(billboard: u8, yaw: f32, pitch: f32, cam_yaw: f32, cam_pitch: f32) -> Mat4 {
    // Ordre des identifiants : 0 FIXED, 1 VERTICAL, 2 HORIZONTAL, 3 CENTER.
    let (y, x) = match billboard {
        0 => (yaw, pitch),
        1 => (cam_yaw - 180.0, pitch),
        2 => (yaw, -cam_pitch),
        3 => (cam_yaw - 180.0, -cam_pitch),
        _ => (yaw, pitch),
    };
    Mat4::from_rotation_y(-y.to_radians()) * Mat4::from_rotation_x(x.to_radians())
}

// ---------------------------------------------------------------------------
// Modèles 3D des objets et atlas dynamique de leurs textures
// ---------------------------------------------------------------------------

/// Taille de l'atlas des modèles (textures des packs, chargées à la demande).
pub const ATLAS: u32 = 2048;

#[derive(Clone)]
pub struct MQuad {
    pub pos: [Vec3; 4],
    pub uv: [[f32; 2]; 4],
    pub tint: [f32; 3],
    pub normal: Vec3,
    pub shade: bool,
}

pub struct Models {
    res: Option<Arc<Resources>>,
    pub image: RgbaImage,
    rects: HashMap<String, Option<[f32; 4]>>,
    meshes: HashMap<String, Option<Arc<Vec<MQuad>>>>,
    defs: HashMap<String, Option<Arc<serde_json::Value>>>,
    x: u32,
    y: u32,
    row: u32,
    full: bool,
    pub dirty: bool,
}

impl Default for Models {
    fn default() -> Self {
        Models {
            res: None,
            image: RgbaImage::new(ATLAS, ATLAS),
            rects: HashMap::new(),
            meshes: HashMap::new(),
            defs: HashMap::new(),
            x: 0,
            y: 0,
            row: 0,
            full: false,
            dirty: true,
        }
    }
}

const CTX_NAMES: [&str; 10] = ["none", "thirdperson_lefthand", "thirdperson_righthand", "firstperson_lefthand", "firstperson_righthand", "head", "gui", "ground", "fixed", "on_shelf"];

impl Models {
    pub fn set_resources(&mut self, res: Arc<Resources>) {
        *self = Models { res: Some(res), ..Default::default() };
    }

    fn reset(&mut self) {
        let res = self.res.take();
        *self = Models { res, ..Default::default() };
    }

    /// Emplacement d'une texture dans l'atlas (u0, v0, u1, v1).
    fn rect(&mut self, name: &str) -> Option<[f32; 4]> {
        if let Some(r) = self.rects.get(name) {
            return *r;
        }
        let res = self.res.clone()?;
        let (ns, p) = split_id(name);
        let img = res.read_png(&format!("{ns}/textures/{p}.png")).map(|mut img| {
            // Texture animée : première image.
            if img.height() > img.width() && img.height() % img.width() == 0 {
                img = image::imageops::crop_imm(&img, 0, 0, img.width(), img.width()).to_image();
            }
            let big = img.width().max(img.height());
            if big > 512 {
                let k = 512.0 / big as f32;
                img = image::imageops::resize(&img, (img.width() as f32 * k).max(1.0) as u32, (img.height() as f32 * k).max(1.0) as u32, image::imageops::FilterType::Nearest);
            }
            img
        });
        let img = img.unwrap_or_else(|| {
            log::debug!("modèle : texture manquante {name}");
            RgbaImage::from_fn(16, 16, |x, y| if (x / 8 + y / 8) % 2 == 0 { image::Rgba([248, 0, 248, 255]) } else { image::Rgba([0, 0, 0, 255]) })
        });
        let (w, h) = img.dimensions();
        if self.x + w > ATLAS {
            self.x = 0;
            self.y += self.row;
            self.row = 0;
        }
        if self.y + h > ATLAS || w > ATLAS {
            self.full = true;
            return None;
        }
        image::imageops::replace(&mut self.image, &img, self.x as i64, self.y as i64);
        let s = ATLAS as f32;
        let r = [self.x as f32 / s, self.y as f32 / s, (self.x + w) as f32 / s, (self.y + h) as f32 / s];
        self.x += w;
        self.row = self.row.max(h);
        self.dirty = true;
        self.rects.insert(name.to_string(), Some(r));
        Some(r)
    }

    fn def(&mut self, id: &str) -> Option<Arc<serde_json::Value>> {
        if let Some(d) = self.defs.get(id) {
            return d.clone();
        }
        let (ns, p) = split_id(id);
        let d = self.res.as_ref()?.read_json(&format!("{ns}/items/{p}.json")).and_then(|v| v.get("model").cloned()).map(Arc::new);
        self.defs.insert(id.to_string(), d.clone());
        d
    }

    /// Maillage d'une pile (repère modèle, transformation d'affichage et recentrage compris).
    pub fn item_mesh(&mut self, stack: &ItemStack, ctx_id: u8) -> Option<Arc<Vec<MQuad>>> {
        use azalea_inventory::components::ItemModel;
        if stack.is_empty() {
            return None;
        }
        if self.full {
            log::info!("atlas des modèles plein : on repart de zéro");
            self.reset();
        }
        let id = stack.get_component::<ItemModel>().map(|m| m.resource_location.to_string())?;
        let ctx_name = CTX_NAMES.get(ctx_id as usize).copied().unwrap_or("none");
        let mut ctx = crate::itemdef::ctx(stack, false, false);
        ctx.display = ctx_name;
        let def = self.def(&id)?;
        let mut layers = Vec::new();
        crate::itemdef::resolve(&def, &ctx, &mut layers);
        if layers.is_empty() {
            return None;
        }
        let key = format!("{layers:?}|{ctx_id}");
        if let Some(m) = self.meshes.get(&key) {
            return m.clone();
        }
        let mesh = self.build(&layers, ctx_name);
        let mesh = (!mesh.is_empty()).then(|| Arc::new(mesh));
        self.meshes.insert(key, mesh.clone());
        mesh
    }

    fn build(&mut self, layers: &[crate::itemdef::Layer], ctx: &str) -> Vec<MQuad> {
        use crate::models::{Model3d, ModelBaker, Tint, DIRS};
        let Some(res) = self.res.clone() else { return Vec::new() };
        let mut baker = ModelBaker::new(&res);
        let mut out = Vec::new();
        for (model, tints) in layers {
            let Some((m, xf)) = baker.model_3d(model, if ctx == "none" { "" } else { ctx }) else { continue };
            // ItemTransform.apply : translation, rotation XYZ, échelle ; puis recentrage.
            let xfm = xf
                .map(|x| {
                    Mat4::from_translation(x.trans)
                        * Mat4::from_rotation_x(x.rot.x.to_radians())
                        * Mat4::from_rotation_y(x.rot.y.to_radians())
                        * Mat4::from_rotation_z(x.rot.z.to_radians())
                        * Mat4::from_scale(x.scale)
                })
                .unwrap_or(Mat4::IDENTITY)
                * Mat4::from_translation(Vec3::splat(-0.5));
            let nm = Mat3::from_mat4(xfm);
            let col = |t: Option<u32>| t.map(rgb).unwrap_or([1.0; 3]);
            match m {
                Model3d::Elements(baked) => {
                    let tint = col(tints.first().copied().flatten());
                    for q in &baked.quads {
                        let name = baker.textures.names.get(q.tex as usize).cloned().unwrap_or_default();
                        let Some(r) = self.rect(&name) else { continue };
                        let uv = q.uv.map(|u| [r[0] + u.x.clamp(0.0, 1.0) * (r[2] - r[0]), r[1] + u.y.clamp(0.0, 1.0) * (r[3] - r[1])]);
                        let d = Vec3::from(DIRS[q.normal].map(|x| x as f32));
                        let mut n = (q.pos[1] - q.pos[0]).cross(q.pos[2] - q.pos[0]).normalize_or_zero();
                        if n.dot(d) < 0.0 {
                            n = -n;
                        }
                        if n == Vec3::ZERO {
                            n = d;
                        }
                        out.push(MQuad {
                            pos: q.pos.map(|p| xfm.transform_point3(p)),
                            uv,
                            tint: if q.tint != Tint::None { tint } else { [1.0; 3] },
                            normal: (nm * n).normalize_or_zero(),
                            shade: q.shade,
                        });
                    }
                }
                Model3d::Flat(texs) => {
                    // Objet plat : recto et verso d'une plaque d'un pixel d'épaisseur.
                    for (i, t) in texs.iter().enumerate() {
                        let Some(r) = self.rect(t) else { continue };
                        let tint = col(tints.get(i).copied().flatten());
                        let (z0, z1) = (7.5 / 16.0, 8.5 / 16.0);
                        let uv = [[r[0], r[1]], [r[0], r[3]], [r[2], r[3]], [r[2], r[1]]];
                        let front = [Vec3::new(0.0, 1.0, z1), Vec3::new(0.0, 0.0, z1), Vec3::new(1.0, 0.0, z1), Vec3::new(1.0, 1.0, z1)];
                        let back = [Vec3::new(1.0, 1.0, z0), Vec3::new(1.0, 0.0, z0), Vec3::new(0.0, 0.0, z0), Vec3::new(0.0, 1.0, z0)];
                        let uvb = [[r[2], r[1]], [r[2], r[3]], [r[0], r[3]], [r[0], r[1]]];
                        for (pos, uv, n) in [(front, uv, Vec3::Z), (back, uvb, -Vec3::Z)] {
                            out.push(MQuad { pos: pos.map(|p| xfm.transform_point3(p)), uv, tint, normal: (nm * n).normalize_or_zero(), shade: true });
                        }
                    }
                }
            }
        }
        out
    }
}

fn rgb(c: u32) -> [f32; 3] {
    [((c >> 16) & 255) as f32 / 255.0, ((c >> 8) & 255) as f32 / 255.0, (c & 255) as f32 / 255.0]
}

/// Éclairage des entités dans le monde (Lighting.setupLevel) : deux lumières diffuses
/// fixes, ambiance 0,4.
pub fn entity_shade(n: Vec3) -> f32 {
    let l0 = Vec3::new(0.2, 1.0, -0.7).normalize();
    let l1 = Vec3::new(-0.2, 1.0, 0.7).normalize();
    (0.4 + 0.6 * (n.dot(l0).max(0.0) + n.dot(l1).max(0.0))).min(1.0)
}

/// Ombrage des faces de blocs (dessus 1, dessous 0,5, nord/sud 0,8, est/ouest 0,6).
pub fn block_shade(n: Vec3) -> f32 {
    let a = n.abs();
    if a.y >= a.x && a.y >= a.z {
        if n.y > 0.0 { 1.0 } else { 0.5 }
    } else if a.z >= a.x {
        0.8
    } else {
        0.6
    }
}

/// Lumière (ciel, bloc) d'une entité d'affichage : forcée par le serveur ou celle du lieu.
pub fn light(brightness: i32, at: (u8, u8)) -> (u8, u8) {
    if brightness >= 0 {
        (((brightness >> 20) & 15) as u8, ((brightness >> 4) & 15) as u8)
    } else {
        at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolation_like_vanilla() {
        let now = Instant::now();
        let mut d = DispNet::new(Kind::Item);
        let tr = |x: f32| EntityDataItem { index: 11, value: EntityDataValue::Vector3(azalea::core::position::Vec3f32 { x, y: 0.0, z: 0.0 }) };
        d.apply(&[EntityDataItem { index: 9, value: EntityDataValue::Int(10) }, EntityDataItem { index: 8, value: EntityDataValue::Int(0) }, tr(1.0)], now);
        // Premier état : pas d'interpolation depuis rien.
        assert_eq!(d.tf_at(now).t.x, 1.0);
        d.apply(&[EntityDataItem { index: 8, value: EntityDataValue::Int(0) }, tr(3.0)], now);
        let mid = d.tf_at(now + Duration::from_millis(250)).t.x;
        assert!((mid - 2.0).abs() < 0.01, "{mid}");
        assert_eq!(d.tf_at(now + Duration::from_millis(600)).t.x, 3.0);
        // Délai : rien ne bouge avant le départ.
        d.apply(&[EntityDataItem { index: 8, value: EntityDataValue::Int(4) }, tr(5.0)], now + Duration::from_millis(600));
        assert_eq!(d.tf_at(now + Duration::from_millis(700)).t.x, 3.0);
    }

    #[test]
    fn attach_rotation() {
        let p = rotate_attach(Vec3::new(0.0, 1.0, 1.0), 90.0);
        // Lacet 90° (regard vers -X) : l'avant (+Z local) passe en -X.
        assert!((p.x + 1.0).abs() < 1e-5 && p.z.abs() < 1e-5, "{p}");
    }
}
