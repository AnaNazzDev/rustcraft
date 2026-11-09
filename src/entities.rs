//! Entités : joueurs et mobs, en modèles « boîtes » comme le jeu (tête, corps, bras, jambes),
//! textures vanilla prises dans l'atlas d'interface. Les mobs sans modèle dédié sont dessinés
//! comme une boîte de leur taille réelle.

use crate::mesh::Vertex;
use crate::render::UiVertex;
use crate::ui::UiAtlas;
use glam::{Mat4, Vec3};

/// Ce qu'il faut savoir d'une entité pour la dessiner.
pub struct View {
    pub kind: &'static str,
    /// Position des pieds (repère relatif à l'ancre du rendu).
    pub pos: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub width: f32,
    pub height: f32,
    /// Balancement des membres : phase et amplitude (0..1).
    pub limb: f32,
    pub limb_amount: f32,
    /// Lumière (ciel, bloc) 0..15.
    pub light: (u8, u8),
    /// Objet au sol : nom de son icône dans l'atlas d'interface.
    pub icon: Option<String>,
    /// Décalage propre à l'entité (rotation des objets au sol).
    pub seed: f32,
    /// Joueur : skin à utiliser.
    pub skin: Option<crate::skins::Skin>,
    /// Bébé (modèle et texture dédiés).
    pub baby: bool,
    /// Variante d'animal de ferme : texture (adulte ou bébé) et modèle (« cold », « warm » ou vide).
    pub variant: Option<(String, String)>,
}

/// Textures d'entités chargées dans l'atlas d'interface (nom = chemin sous textures/).
pub const TEXTURES: [&str; 37] = [
    "entity/pig/pig_temperate",
    "entity/pig/pig_temperate_baby",
    "entity/pig/pig_cold",
    "entity/pig/pig_cold_baby",
    "entity/pig/pig_warm",
    "entity/pig/pig_warm_baby",
    "entity/cow/cow_temperate",
    "entity/cow/cow_temperate_baby",
    "entity/cow/cow_cold",
    "entity/cow/cow_cold_baby",
    "entity/cow/cow_warm",
    "entity/cow/cow_warm_baby",
    "entity/chicken/chicken_temperate",
    "entity/chicken/chicken_temperate_baby",
    "entity/chicken/chicken_cold",
    "entity/chicken/chicken_cold_baby",
    "entity/chicken/chicken_warm",
    "entity/chicken/chicken_warm_baby",
    "entity/sheep/sheep",
    "entity/sheep/sheep_baby",
    "entity/sheep/sheep_wool",
    "entity/player/wide/steve",
    "entity/zombie/zombie",
    "entity/zombie/zombie_baby",
    "entity/zombie/husk",
    "entity/zombie/husk_baby",
    "entity/zombie/drowned",
    "entity/zombie/drowned_baby",
    "entity/skeleton/skeleton",
    "entity/skeleton/stray",
    "entity/creeper/creeper",
    "entity/spider/spider",
    "entity/spider/cave_spider",
    "entity/spider/spider_eyes",
    "entity/enderman/enderman",
    "entity/enderman/enderman_eyes",
    "entity/sheep/sheep_wool_undercoat",
];

/// Une boîte en pixels (1/16 de bloc), pieds à y = 0, face avant vers +Z.
struct Cube {
    from: [f32; 3],
    size: [f32; 3],
    uv: [f32; 2],
    mirror: bool,
    inflate: f32,
}

/// Une partie articulée : rotation autour de X (puis Y) au pivot.
#[derive(Default)]
struct Part {
    pivot: [f32; 3],
    rot_x: f32,
    /// Rotations Y et Z (déjà dans notre repère), appliquées avant X comme le jeu (ZYX).
    rot_yz: [f32; 2],
    /// Partie parente (pivot, rotation X) : cornes attachées à la tête, etc.
    parent: Option<([f32; 3], f32)>,
    cubes: Vec<Cube>,
}

fn cube(from: [f32; 3], size: [f32; 3], uv: [f32; 2]) -> Cube {
    Cube { from, size, uv, mirror: false, inflate: 0.0 }
}

/// Faces : (normale, coins en ordre (bas-gauche, bas-droit, haut-droit, haut-gauche) vus de face, rectangle UV).
fn faces(c: &Cube) -> [(usize, [Vec3; 4], [f32; 4]); 6] {
    let i = c.inflate;
    let (x0, y0, z0) = (c.from[0] - i, c.from[1] - i, c.from[2] - i);
    let (x1, y1, z1) = (c.from[0] + c.size[0] + i, c.from[1] + c.size[1] + i, c.from[2] + c.size[2] + i);
    let (w, h, d) = (c.size[0], c.size[1], c.size[2]);
    let (u, v) = (c.uv[0], c.uv[1]);
    let p = |x: f32, y: f32, z: f32| Vec3::new(x, y, z);
    // Rectangles UV : x, y, largeur, hauteur.
    let mut right = [u, v + d, d, h];
    let front = [u + d, v + d, w, h];
    let mut left = [u + d + w, v + d, d, h];
    let back = [u + 2.0 * d + w, v + d, w, h];
    let top = [u + d, v, w, d];
    let bottom = [u + d + w, v, w, d];
    if c.mirror {
        std::mem::swap(&mut right, &mut left);
    }
    // Indices de normale comme mesh::DIRS : 0 bas, 1 haut, 2 nord (-Z), 3 sud (+Z), 4 ouest (-X), 5 est (+X).
    [
        (3, [p(x0, y0, z1), p(x1, y0, z1), p(x1, y1, z1), p(x0, y1, z1)], front),
        (2, [p(x1, y0, z0), p(x0, y0, z0), p(x0, y1, z0), p(x1, y1, z0)], back),
        (4, [p(x0, y0, z0), p(x0, y0, z1), p(x0, y1, z1), p(x0, y1, z0)], right),
        (5, [p(x1, y0, z1), p(x1, y0, z0), p(x1, y1, z0), p(x1, y1, z1)], left),
        (1, [p(x0, y1, z1), p(x1, y1, z1), p(x1, y1, z0), p(x0, y1, z0)], top),
        (0, [p(x0, y0, z0), p(x1, y0, z0), p(x1, y0, z1), p(x0, y0, z1)], bottom),
    ]
}

/// Modèle humanoïde (joueur, zombie, squelette) ; `thin` = membres de 2 px ; `wide_tex` = peau 64×64.
fn humanoid(v: &View, thin: bool, wide_tex: bool, arms_forward: bool) -> Vec<Part> {
    let swing = (v.limb * 0.6662).cos() * 1.4 * v.limb_amount;
    let arm_swing = (v.limb * 0.6662).cos() * v.limb_amount;
    let arm_base = if arms_forward { -std::f32::consts::FRAC_PI_2 } else { 0.0 };
    let lw = if thin { 2.0 } else { 4.0 };
    let mut head = vec![cube([-4.0, 24.0, -4.0], [8.0, 8.0, 8.0], [0.0, 0.0])];
    if wide_tex {
        head.push(Cube { inflate: 0.5, ..cube([-4.0, 24.0, -4.0], [8.0, 8.0, 8.0], [32.0, 0.0]) });
    }
    let limb = |x: f32, y: f32, h: f32, uv: [f32; 2], uv_left: Option<[f32; 2]>| match uv_left {
        Some(l) if wide_tex => cube([x, y, -lw / 2.0], [lw, h, lw], l),
        Some(_) => Cube { mirror: true, ..cube([x, y, -lw / 2.0], [lw, h, lw], uv) },
        None => cube([x, y, -lw / 2.0], [lw, h, lw], uv),
    };
    let (arm_x, leg_x) = if thin { (5.0 + 1.0, 2.0 + 1.0) } else { (4.0 + 4.0, 4.0) };
    vec![
        Part { pivot: [0.0, 24.0, 0.0], rot_x: v.pitch.to_radians(), cubes: head, ..Default::default() },
        Part { pivot: [0.0, 24.0, 0.0], rot_x: 0.0, cubes: vec![cube([-4.0, 12.0, -2.0], [8.0, 12.0, 4.0], [16.0, 16.0])], ..Default::default() },
        // Bras droit (côté -X), bras gauche (+X).
        Part { pivot: [-5.0, 22.0, 0.0], rot_x: arm_base + arm_swing, cubes: vec![limb(-arm_x, 12.0, 12.0, [40.0, 16.0], None)], ..Default::default() },
        Part { pivot: [5.0, 22.0, 0.0], rot_x: arm_base - arm_swing, cubes: vec![limb(arm_x - lw, 12.0, 12.0, [40.0, 16.0], Some([32.0, 48.0]))], ..Default::default() },
        // Jambes.
        Part { pivot: [-2.0, 12.0, 0.0], rot_x: -swing, cubes: vec![limb(-leg_x, 0.0, 12.0, [0.0, 16.0], None)], ..Default::default() },
        Part { pivot: [2.0, 12.0, 0.0], rot_x: swing, cubes: vec![limb(leg_x - lw, 0.0, 12.0, [0.0, 16.0], Some([16.0, 48.0]))], ..Default::default() },
    ]
}

/// Joueur (PlayerModel) : couches de base et seconde couche (chapeau, veste, manches, jambières),
/// bras de 3 pixels pour les skins fins.
fn player(v: &View, slim: bool) -> Vec<Part> {
    let swing = (v.limb * 0.6662).cos() * 1.4 * v.limb_amount;
    let arm_swing = (v.limb * 0.6662).cos() * v.limb_amount;
    let aw = if slim { 3.0 } else { 4.0 };
    let layer = |from: [f32; 3], size: [f32; 3], uv: [f32; 2], outer: [f32; 2], inflate: f32| {
        vec![cube(from, size, uv), Cube { inflate, ..cube(from, size, outer) }]
    };
    vec![
        Part { pivot: [0.0, 24.0, 0.0], rot_x: v.pitch.to_radians(), cubes: layer([-4.0, 24.0, -4.0], [8.0, 8.0, 8.0], [0.0, 0.0], [32.0, 0.0], 0.5), ..Default::default() },
        Part { pivot: [0.0, 24.0, 0.0], rot_x: 0.0, cubes: layer([-4.0, 12.0, -2.0], [8.0, 12.0, 4.0], [16.0, 16.0], [16.0, 32.0], 0.25), ..Default::default() },
        // Bras droit (côté -X), bras gauche (+X).
        Part { pivot: [-5.0, 22.0, 0.0], rot_x: arm_swing, cubes: layer([-4.0 - aw, 12.0, -2.0], [aw, 12.0, 4.0], [40.0, 16.0], [40.0, 32.0], 0.25), ..Default::default() },
        Part { pivot: [5.0, 22.0, 0.0], rot_x: -arm_swing, cubes: layer([4.0, 12.0, -2.0], [aw, 12.0, 4.0], [32.0, 48.0], [48.0, 48.0], 0.25), ..Default::default() },
        Part { pivot: [-2.0, 12.0, 0.0], rot_x: -swing, cubes: layer([-4.0, 0.0, -2.0], [4.0, 12.0, 4.0], [0.0, 16.0], [0.0, 32.0], 0.25), ..Default::default() },
        Part { pivot: [2.0, 12.0, 0.0], rot_x: swing, cubes: layer([0.0, 0.0, -2.0], [4.0, 12.0, 4.0], [16.0, 48.0], [0.0, 48.0], 0.25), ..Default::default() },
    ]
}

fn creeper(v: &View) -> Vec<Part> {
    let s = (v.limb * 0.6662).cos() * 1.4 * v.limb_amount;
    let leg = |x: f32, z: f32, a: f32| Part { pivot: [x + 2.0, 6.0, z + 2.0], rot_x: a, cubes: vec![cube([x, 0.0, z], [4.0, 6.0, 4.0], [0.0, 16.0])], ..Default::default() };
    vec![
        Part { pivot: [0.0, 18.0, 0.0], rot_x: v.pitch.to_radians(), cubes: vec![cube([-4.0, 18.0, -4.0], [8.0, 8.0, 8.0], [0.0, 0.0])], ..Default::default() },
        Part { pivot: [0.0, 18.0, 0.0], rot_x: 0.0, cubes: vec![cube([-4.0, 6.0, -2.0], [8.0, 12.0, 4.0], [16.0, 16.0])], ..Default::default() },
        leg(-4.0, 2.0, s),
        leg(0.0, 2.0, -s),
        leg(-4.0, -6.0, -s),
        leg(0.0, -6.0, s),
    ]
}

/// Boîte au format des modèles vanilla (axe Y vers le bas, sol à 24, avant vers -Z), relative au pivot.
struct VBox {
    from: [f32; 3],
    size: [f32; 3],
    uv: [f32; 2],
    mirror: bool,
    inflate: f32,
}

fn vb(from: [f32; 3], size: [f32; 3], uv: [f32; 2]) -> VBox {
    VBox { from, size, uv, mirror: false, inflate: 0.0 }
}

/// Partie vanilla convertie dans notre repère (rotation de 180° autour de X : `xRot` reste identique).
fn vpart(pivot: [f32; 3], rot_x: f32, boxes: Vec<VBox>) -> Part {
    let [px, py, pz] = pivot;
    let cubes = boxes
        .into_iter()
        .map(|b| Cube {
            from: [px + b.from[0], 24.0 - (py + b.from[1] + b.size[1]), -(pz + b.from[2] + b.size[2])],
            size: b.size,
            uv: b.uv,
            mirror: b.mirror,
            inflate: b.inflate,
        })
        .collect();
    Part { pivot: [px, 24.0 - py, -pz], rot_x, cubes, ..Default::default() }
}

/// Comme `vpart`, avec les rotations vanilla [x, y, z] (Y et Z changent de signe dans notre repère).
fn vpart_r(pivot: [f32; 3], rot: [f32; 3], boxes: Vec<VBox>) -> Part {
    Part { rot_yz: [-rot[1], -rot[2]], ..vpart(pivot, rot[0], boxes) }
}

/// Enfant d'une partie vanilla (pivot et rotation X du parent) : `pivot` est relatif au parent.
fn vchild(parent: [f32; 3], parent_rx: f32, pivot: [f32; 3], rot: [f32; 3], boxes: Vec<VBox>) -> Part {
    let abs = [parent[0] + pivot[0], parent[1] + pivot[1], parent[2] + pivot[2]];
    Part { parent: Some(([parent[0], 24.0 - parent[1], -parent[2]], parent_rx)), ..vpart_r(abs, rot, boxes) }
}

const BODY_ROT: f32 = std::f32::consts::FRAC_PI_2;

/// Quatre pattes (QuadrupedModel.createLegs) : `leg_size`, pivots en x, z arrière et z avant.
fn quad_legs(v: &View, leg: f32, x: f32, zb: f32, zf: f32, mirror_left: bool, mirror_right: bool, inflate: f32, uv: [f32; 2]) -> Vec<Part> {
    let s = (v.limb * 0.6662).cos() * 1.4 * v.limb_amount;
    let b = |m: bool| vec![VBox { mirror: m, inflate, ..vb([-2.0, 0.0, -2.0], [4.0, leg, 4.0], uv) }];
    vec![
        vpart([-x, 24.0 - leg, zb], s, b(mirror_right)),
        vpart([x, 24.0 - leg, zb], -s, b(mirror_left)),
        vpart([-x, 24.0 - leg, zf], -s, b(mirror_right)),
        vpart([x, 24.0 - leg, zf], s, b(mirror_left)),
    ]
}

fn pig(v: &View) -> Vec<Part> {
    let mut p = vec![
        vpart([0.0, 12.0, -6.0], v.pitch.to_radians(), vec![vb([-4.0, -4.0, -8.0], [8.0, 8.0, 8.0], [0.0, 0.0]), vb([-2.0, 0.0, -9.0], [4.0, 3.0, 1.0], [16.0, 16.0])]),
        vpart([0.0, 11.0, 2.0], BODY_ROT, vec![vb([-5.0, -10.0, -7.0], [10.0, 16.0, 8.0], [28.0, 8.0])]),
    ];
    p.extend(quad_legs(v, 6.0, 3.0, 7.0, -5.0, true, false, 0.0, [0.0, 16.0]));
    p
}

fn cow(v: &View) -> Vec<Part> {
    let mut p = vec![
        vpart(
            [0.0, 4.0, -8.0],
            v.pitch.to_radians(),
            vec![
                vb([-4.0, -4.0, -6.0], [8.0, 8.0, 6.0], [0.0, 0.0]),
                vb([-3.0, 1.0, -7.0], [6.0, 3.0, 1.0], [1.0, 33.0]),
                vb([-5.0, -5.0, -5.0], [1.0, 3.0, 1.0], [22.0, 0.0]),
                vb([4.0, -5.0, -5.0], [1.0, 3.0, 1.0], [22.0, 0.0]),
            ],
        ),
        vpart([0.0, 5.0, 2.0], BODY_ROT, vec![vb([-6.0, -10.0, -7.0], [12.0, 18.0, 10.0], [18.0, 4.0]), vb([-2.0, 2.0, -8.0], [4.0, 6.0, 1.0], [52.0, 0.0])]),
    ];
    p.extend(quad_legs(v, 12.0, 4.0, 7.0, -5.0, true, false, 0.0, [0.0, 16.0]));
    p
}

fn sheep(v: &View) -> Vec<Part> {
    let mut p = vec![
        vpart([0.0, 6.0, -8.0], v.pitch.to_radians(), vec![vb([-3.0, -4.0, -6.0], [6.0, 6.0, 8.0], [0.0, 0.0])]),
        vpart([0.0, 5.0, 2.0], BODY_ROT, vec![vb([-4.0, -10.0, -7.0], [8.0, 16.0, 6.0], [28.0, 8.0])]),
    ];
    p.extend(quad_legs(v, 12.0, 3.0, 7.0, -5.0, false, true, 0.0, [0.0, 16.0]));
    p
}

/// Laine du mouton (SheepFurModel), texture à part.
fn sheep_wool(v: &View) -> Vec<Part> {
    let s = (v.limb * 0.6662).cos() * 1.4 * v.limb_amount;
    let leg = || vec![VBox { inflate: 0.5, ..vb([-2.0, 0.0, -2.0], [4.0, 6.0, 4.0], [0.0, 16.0]) }];
    vec![
        vpart([0.0, 6.0, -8.0], v.pitch.to_radians(), vec![VBox { inflate: 0.6, ..vb([-3.0, -4.0, -4.0], [6.0, 6.0, 6.0], [0.0, 0.0]) }]),
        vpart([0.0, 5.0, 2.0], BODY_ROT, vec![VBox { inflate: 1.75, ..vb([-4.0, -10.0, -7.0], [8.0, 16.0, 6.0], [28.0, 8.0]) }]),
        vpart([-3.0, 12.0, 7.0], s, leg()),
        vpart([3.0, 12.0, 7.0], -s, leg()),
        vpart([-3.0, 12.0, -5.0], -s, leg()),
        vpart([3.0, 12.0, -5.0], s, leg()),
    ]
}

fn chicken(v: &View) -> Vec<Part> {
    let s = (v.limb * 0.6662).cos() * 1.4 * v.limb_amount;
    let leg = || vec![vb([-1.0, 0.0, -3.0], [3.0, 5.0, 3.0], [26.0, 0.0])];
    let head = vec![vb([-2.0, -6.0, -2.0], [4.0, 6.0, 3.0], [0.0, 0.0]), vb([-2.0, -4.0, -4.0], [4.0, 2.0, 2.0], [14.0, 0.0]), vb([-1.0, -2.0, -3.0], [2.0, 2.0, 2.0], [14.0, 4.0])];
    vec![
        vpart([0.0, 15.0, -4.0], v.pitch.to_radians(), head),
        vpart([0.0, 16.0, 0.0], BODY_ROT, vec![vb([-3.0, -4.0, -3.0], [6.0, 8.0, 6.0], [0.0, 9.0])]),
        vpart([-2.0, 19.0, 1.0], s, leg()),
        vpart([1.0, 19.0, 1.0], -s, leg()),
        vpart([-4.0, 13.0, 0.0], 0.0, vec![vb([0.0, 0.0, -3.0], [1.0, 4.0, 6.0], [24.0, 13.0])]),
        vpart([4.0, 13.0, 0.0], 0.0, vec![vb([-1.0, 0.0, -3.0], [1.0, 4.0, 6.0], [24.0, 13.0])]),
    ]
}

/// Quatre pattes de bébé (pivots vanilla, boîtes centrées) : (pivot, uv) avant droite, avant gauche, arrière droite, arrière gauche.
fn baby_legs(v: &View, size: [f32; 3], legs: [([f32; 3], [f32; 2]); 4]) -> Vec<Part> {
    let s = (v.limb * 0.6662).cos() * 1.4 * v.limb_amount;
    let sw = [-s, s, s, -s];
    legs.iter()
        .zip(sw)
        .map(|((p, uv), a)| vpart(*p, a, vec![vb([-size[0] / 2.0, 0.0, -size[2] / 2.0], size, *uv)]))
        .collect()
}

fn baby_pig(v: &View) -> Vec<Part> {
    let mut p = vec![
        vpart([0.0, 19.0, 0.5], 0.0, vec![vb([-3.5, -3.0, -4.5], [7.0, 6.0, 9.0], [0.0, 0.0])]),
        vpart([0.0, 19.0, -2.0], v.pitch.to_radians(), vec![VBox { inflate: 0.025, ..vb([-3.5, -5.0, -5.0], [7.0, 6.0, 6.0], [0.0, 15.0]) }, VBox { inflate: 0.015, ..vb([-1.5, -1.975, -6.0], [3.0, 2.0, 1.0], [6.0, 27.0]) }]),
    ];
    p.extend(baby_legs(v, [2.0, 2.0, 2.0], [([-2.5, 22.0, -3.0], [23.0, 0.0]), ([2.5, 22.0, -3.0], [0.0, 0.0]), ([-2.5, 22.0, 4.0], [23.0, 4.0]), ([2.5, 22.0, 4.0], [0.0, 4.0])]));
    p
}

/// Cochon froid : corps doublé d'une couche de poils (ColdPigModel).
fn cold_pig(v: &View) -> Vec<Part> {
    let mut p = pig(v);
    p[1] = vpart([0.0, 11.0, 2.0], BODY_ROT, vec![vb([-5.0, -10.0, -7.0], [10.0, 16.0, 8.0], [28.0, 8.0]), VBox { inflate: 0.5, ..vb([-5.0, -10.0, -7.0], [10.0, 16.0, 8.0], [28.0, 32.0]) }]);
    p
}

fn baby_cow(v: &View) -> Vec<Part> {
    let mut p = vec![
        vpart(
            [0.0, 13.569, -5.1667],
            v.pitch.to_radians(),
            vec![
                vb([-3.0, -4.569, -4.8333], [6.0, 6.0, 5.0], [0.0, 18.0]),
                vb([3.0, -5.569, -3.8333], [1.0, 2.0, 1.0], [8.0, 29.0]),
                VBox { mirror: true, ..vb([-4.0, -5.569, -3.8333], [1.0, 2.0, 1.0], [4.0, 29.0]) },
                vb([-2.0, -1.569, -5.8333], [4.0, 3.0, 1.0], [12.0, 29.0]),
            ],
        ),
        vpart([3.0, 19.0, -5.0], 0.0, vec![vb([-7.0, -7.0, -1.0], [8.0, 6.0, 12.0], [0.0, 0.0])]),
    ];
    p.extend(baby_legs(v, [3.0, 6.0, 3.0], [([-2.5, 18.0, -3.5], [22.0, 18.0]), ([2.5, 18.0, -3.5], [34.0, 18.0]), ([-2.5, 18.0, 3.5], [22.0, 27.0]), ([2.5, 18.0, 3.5], [34.0, 27.0])]));
    p
}

/// Vache froide (poils et grandes cornes) ou chaude (cornes recourbées).
fn cow_variant(v: &View, model: &str) -> Vec<Part> {
    let mut p = cow(v);
    let pitch = v.pitch.to_radians();
    if model == "cold" {
        p[0] = vpart([0.0, 4.0, -8.0], pitch, vec![vb([-4.0, -4.0, -6.0], [8.0, 8.0, 6.0], [0.0, 0.0]), vb([-3.0, 1.0, -7.0], [6.0, 3.0, 1.0], [9.0, 33.0])]);
        p[1] = vpart(
            [0.0, 5.0, 2.0],
            BODY_ROT,
            vec![VBox { inflate: 0.5, ..vb([-6.0, -10.0, -7.0], [12.0, 18.0, 10.0], [20.0, 32.0]) }, vb([-6.0, -10.0, -7.0], [12.0, 18.0, 10.0], [18.0, 4.0]), vb([-2.0, 2.0, -8.0], [4.0, 6.0, 1.0], [52.0, 0.0])],
        );
        p.push(vchild([0.0, 4.0, -8.0], pitch, [-4.5, -2.5, -3.5], [1.5708, 0.0, 0.0], vec![vb([-1.5, -4.5, -0.5], [2.0, 6.0, 2.0], [0.0, 40.0])]));
        p.push(vchild([0.0, 4.0, -8.0], pitch, [5.5, -2.5, -5.0], [1.5708, 0.0, 0.0], vec![vb([-1.5, -3.0, -0.5], [2.0, 6.0, 2.0], [0.0, 32.0])]));
    } else if model == "warm" {
        p[0] = vpart(
            [0.0, 4.0, -8.0],
            pitch,
            vec![
                vb([-4.0, -4.0, -6.0], [8.0, 8.0, 6.0], [0.0, 0.0]),
                vb([-3.0, 1.0, -7.0], [6.0, 3.0, 1.0], [1.0, 33.0]),
                vb([-8.0, -3.0, -5.0], [4.0, 2.0, 2.0], [27.0, 0.0]),
                vb([-8.0, -5.0, -5.0], [2.0, 2.0, 2.0], [39.0, 0.0]),
                VBox { mirror: true, ..vb([4.0, -3.0, -5.0], [4.0, 2.0, 2.0], [27.0, 0.0]) },
                VBox { mirror: true, ..vb([6.0, -5.0, -5.0], [2.0, 2.0, 2.0], [39.0, 0.0]) },
            ],
        );
    }
    p
}

fn baby_chicken(v: &View) -> Vec<Part> {
    let s = (v.limb * 0.6662).cos() * 1.4 * v.limb_amount;
    vec![
        vpart([0.0, 20.25, -1.25], 0.0, vec![vb([-2.0, -2.25, -0.75], [4.0, 4.0, 4.0], [0.0, 0.0]), vb([-1.0, -0.25, -1.75], [2.0, 1.0, 1.0], [10.0, 8.0])]),
        vpart([1.0, 22.0, 0.5], -s, vec![vb([-0.5, 0.0, 0.0], [1.0, 2.0, 0.0], [2.0, 2.0]), vb([-0.5, 2.0, -1.0], [1.0, 0.0, 1.0], [0.0, 1.0])]),
        vpart([-1.0, 22.0, 0.5], s, vec![vb([-0.5, 0.0, 0.0], [1.0, 2.0, 0.0], [0.0, 2.0]), vb([-0.5, 2.0, -1.0], [1.0, 0.0, 1.0], [0.0, 0.0])]),
        vpart([2.0, 20.0, 0.0], 0.0, vec![vb([0.0, 0.0, -1.0], [1.0, 0.0, 2.0], [6.0, 8.0])]),
        vpart([-2.0, 20.0, 0.0], 0.0, vec![vb([-1.0, 0.0, -1.0], [1.0, 0.0, 2.0], [4.0, 8.0])]),
    ]
}

/// Poulet froid : capuche de plumes et queue (ColdChickenModel).
fn cold_chicken(v: &View) -> Vec<Part> {
    let mut p = chicken(v);
    p[0].cubes.extend(vpart([0.0, 15.0, -4.0], 0.0, vec![vb([-3.0, -7.0, -2.015], [6.0, 3.0, 4.0], [44.0, 0.0])]).cubes);
    p[1].cubes.extend(vpart([0.0, 16.0, 0.0], 0.0, vec![vb([0.0, 3.0, -1.0], [0.0, 3.0, 5.0], [38.0, 9.0])]).cubes);
    p
}

fn baby_sheep(v: &View) -> Vec<Part> {
    let mut p = vec![
        vpart([0.0, 17.0, 0.5], 0.0, vec![vb([-3.0, -2.0, -4.5], [6.0, 4.0, 9.0], [0.0, 10.0])]),
        vpart([0.0, 15.5, -2.5], v.pitch.to_radians(), vec![vb([-2.5, -4.5, -3.5], [5.0, 5.0, 5.0], [0.0, 0.0])]),
    ];
    p.extend(baby_legs(v, [2.0, 5.0, 2.0], [([-2.0, 19.0, -2.0], [8.0, 23.0]), ([2.0, 19.0, -2.0], [24.0, 5.0]), ([-2.0, 19.0, 3.0], [0.0, 23.0]), ([2.0, 19.0, 3.0], [24.0, 12.0])]));
    p
}

fn baby_zombie(v: &View) -> Vec<Part> {
    let s = (v.limb * 0.6662).cos() * 1.4 * v.limb_amount;
    let arm = -std::f32::consts::FRAC_PI_2;
    vec![
        vpart([0.0, 17.5, 0.0], 0.0, vec![vb([-2.0, -2.5, -1.0], [4.0, 5.0, 2.0], [16.0, 16.0])]),
        vpart([0.0, 15.25, 0.0], v.pitch.to_radians(), vec![vb([-3.0, -6.25, -3.0], [6.0, 6.0, 6.0], [3.0, 3.0]), VBox { inflate: 0.25, ..vb([-3.0, -6.15, -3.0], [6.0, 6.0, 6.0], [35.0, 3.0]) }]),
        vpart([-3.0, 15.5, 0.0], arm + s * 0.5, vec![vb([-1.0, -0.5, -1.0], [2.0, 5.0, 2.0], [36.0, 16.0])]),
        vpart([3.0, 15.5, 0.0], arm - s * 0.5, vec![vb([-1.0, -0.5, -1.0], [2.0, 5.0, 2.0], [28.0, 16.0])]),
        vpart([-1.0, 20.0, 0.0], s, vec![vb([-1.0, 0.0, -1.0], [2.0, 4.0, 2.0], [8.0, 16.0])]),
        vpart([1.0, 20.0, 0.0], -s, vec![vb([-1.0, 0.0, -1.0], [2.0, 4.0, 2.0], [0.0, 16.0])]),
    ]
}

/// Araignée (SpiderModel) : 8 pattes inclinées qui balaient (Y) et se lèvent (Z).
fn spider(v: &View) -> Vec<Part> {
    let pos = v.limb * 0.6662;
    let sp = v.limb_amount;
    let swing = |ph: f32| -((pos * 2.0 + ph).cos() * 0.4) * sp;
    let step = |ph: f32| ((pos + ph).sin() * 0.4).abs() * sp;
    use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI};
    let (y8, z58) = (0.3926991, 0.58119464);
    let right = || vec![vb([-15.0, -1.0, -1.0], [16.0, 2.0, 2.0], [18.0, 0.0])];
    let left = || vec![VBox { mirror: true, ..vb([-1.0, -1.0, -1.0], [16.0, 2.0, 2.0], [18.0, 0.0]) }];
    let mut p = vec![
        vpart([0.0, 15.0, -3.0], v.pitch.to_radians(), vec![vb([-4.0, -4.0, -8.0], [8.0, 8.0, 8.0], [32.0, 4.0])]),
        vpart([0.0, 15.0, 0.0], 0.0, vec![vb([-3.0, -3.0, -3.0], [6.0, 6.0, 6.0], [0.0, 0.0])]),
        vpart([0.0, 15.0, 9.0], 0.0, vec![vb([-5.0, -4.0, -6.0], [10.0, 8.0, 12.0], [0.0, 12.0])]),
    ];
    // (z du pivot, rotation Y, rotation Z, phase du balancement, phase du pas)
    for (z, ry, rz, ph_s, ph_t) in [(2.0, FRAC_PI_4, FRAC_PI_4, 0.0, 0.0), (1.0, y8, z58, PI, PI), (0.0, -y8, z58, FRAC_PI_2, FRAC_PI_2), (-1.0, -FRAC_PI_4, FRAC_PI_4, 3.0 * FRAC_PI_2, 3.0 * FRAC_PI_2)] {
        let (sw, st) = (swing(ph_s), step(ph_t));
        p.push(vpart_r([-4.0, 15.0, z], [0.0, ry + sw, -rz + st], right()));
        p.push(vpart_r([4.0, 15.0, z], [0.0, -ry - sw, rz - st], left()));
    }
    p
}

/// Enderman : humanoïde aux membres de 30 pixels (EndermanModel), mouvements atténués.
fn enderman(v: &View) -> Vec<Part> {
    let s = ((v.limb * 0.6662).cos() * 1.4 * v.limb_amount * 0.5).clamp(-0.4, 0.4);
    let a = ((v.limb * 0.6662).cos() * v.limb_amount * 0.5).clamp(-0.4, 0.4);
    let limb = |uv_mirror: bool, top: f32| vec![VBox { mirror: uv_mirror, ..vb([-1.0, top, -1.0], [2.0, 30.0, 2.0], [56.0, 0.0]) }];
    vec![
        vpart([0.0, -13.0, 0.0], v.pitch.to_radians(), vec![vb([-4.0, -8.0, -4.0], [8.0, 8.0, 8.0], [0.0, 0.0]), VBox { inflate: -0.5, ..vb([-4.0, -8.0, -4.0], [8.0, 8.0, 8.0], [0.0, 16.0]) }]),
        vpart([0.0, -14.0, 0.0], 0.0, vec![vb([-4.0, 0.0, -2.0], [8.0, 12.0, 4.0], [32.0, 16.0])]),
        vpart([-5.0, -12.0, 0.0], a, limb(false, -2.0)),
        vpart([5.0, -12.0, 0.0], -a, limb(true, -2.0)),
        vpart([-2.0, -5.0, 0.0], -s, limb(false, 0.0)),
        vpart([2.0, -5.0, 0.0], s, limb(true, 0.0)),
    ]
}

/// Objet au sol : son icône, qui tourne sur elle-même et flotte (comme le jeu, vue des deux côtés).
fn dropped_item(v: &View, uv: [f32; 4], out: &mut (Vec<Vertex>, Vec<u32>)) {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let t = START.get_or_init(std::time::Instant::now).elapsed().as_secs_f32() * 20.0 + v.seed * 10.0;
    let bob = (t / 10.0).sin() * 0.1 + 0.1;
    let m = Mat4::from_translation(v.pos + Vec3::new(0.0, bob + 0.05, 0.0)) * Mat4::from_rotation_y(t / 20.0);
    let h = 0.25;
    let light = [v.light.0 * 17, v.light.1 * 17, 0, 0];
    let quad = [Vec3::new(-h, 0.0, 0.0), Vec3::new(h, 0.0, 0.0), Vec3::new(h, 2.0 * h, 0.0), Vec3::new(-h, 2.0 * h, 0.0)];
    let uvs = [[uv[0], uv[3]], [uv[2], uv[3]], [uv[2], uv[1]], [uv[0], uv[1]]];
    for back in [false, true] {
        let base = out.0.len() as u32;
        for i in 0..4 {
            let (p, u) = if back { (quad[3 - i], uvs[3 - i]) } else { (quad[i], uvs[i]) };
            out.0.push(Vertex { pos: m.transform_point3(p).to_array(), uv: u, color: [255, 255, 255, 255], light });
        }
        out.1.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
}

/// Ombrage par face, comme les blocs.
const SHADE: [f32; 6] = [0.5, 1.0, 0.8, 0.8, 0.6, 0.6];

/// Ajoute les sommets des entités (pour le pipeline opaque, atlas d'interface).
pub fn build(views: &[View], atlas: &UiAtlas, out: &mut (Vec<Vertex>, Vec<u32>)) {
    for v in views {
        let baby_tex: String;
        let layers: Vec<(&str, Vec<Part>, [f32; 2])> = match v.kind {
            "player" => {
                let (tex, slim) = match &v.skin {
                    Some(sk) if atlas.uv(&sk.sprite).is_some() => (sk.sprite.as_str(), sk.slim),
                    _ => ("entity/player/wide/steve", false),
                };
                vec![(tex, player(v, slim), [64.0, 64.0])]
            }
            "zombie" | "husk" | "drowned" => {
                let base = match v.kind {
                    "husk" => "entity/zombie/husk",
                    "drowned" => "entity/zombie/drowned",
                    _ => "entity/zombie/zombie",
                };
                if v.baby {
                    baby_tex = format!("{base}_baby");
                    vec![(baby_tex.as_str(), baby_zombie(v), [64.0, 64.0])]
                } else {
                    vec![(base, humanoid(v, false, true, true), [64.0, 64.0])]
                }
            }
            "skeleton" | "stray" => vec![(if v.kind == "stray" { "entity/skeleton/stray" } else { "entity/skeleton/skeleton" }, humanoid(v, true, false, false), [64.0, 32.0])],
            "creeper" => vec![("entity/creeper/creeper", creeper(v), [64.0, 32.0])],
            "pig" | "cow" | "chicken" => {
                let model = v.variant.as_ref().map(|x| x.1.as_str()).unwrap_or("");
                let def = format!("entity/{0}/{0}_temperate{1}", v.kind, if v.baby { "_baby" } else { "" });
                baby_tex = v.variant.as_ref().map(|x| x.0.clone()).filter(|t| atlas.uv(t).is_some()).unwrap_or(def);
                let tex = baby_tex.as_str();
                match (v.kind, v.baby) {
                    ("pig", true) => vec![(tex, baby_pig(v), [32.0, 32.0])],
                    ("pig", false) if model == "cold" => vec![(tex, cold_pig(v), [64.0, 64.0])],
                    ("pig", false) => vec![(tex, pig(v), [64.0, 64.0])],
                    ("cow", true) => vec![(tex, baby_cow(v), [64.0, 64.0])],
                    ("cow", false) => vec![(tex, cow_variant(v, model), [64.0, 64.0])],
                    ("chicken", true) => vec![(tex, baby_chicken(v), [16.0, 16.0])],
                    (_, _) if model == "cold" => vec![(tex, cold_chicken(v), [64.0, 32.0])],
                    _ => vec![(tex, chicken(v), [64.0, 32.0])],
                }
            }
            "sheep" if v.baby => vec![("entity/sheep/sheep_baby", baby_sheep(v), [64.0, 32.0])],
            "sheep" => vec![("entity/sheep/sheep", sheep(v), [64.0, 32.0]), ("entity/sheep/sheep_wool", sheep_wool(v), [64.0, 32.0])],
            "spider" | "cave_spider" => {
                let tex = if v.kind == "spider" { "entity/spider/spider" } else { "entity/spider/cave_spider" };
                vec![(tex, spider(v), [64.0, 32.0]), ("entity/spider/spider_eyes", spider(v), [64.0, 32.0])]
            }
            "enderman" => vec![("entity/enderman/enderman", enderman(v), [64.0, 32.0]), ("entity/enderman/enderman_eyes", enderman(v), [64.0, 32.0])],
            "item" => {
                if let Some(uv) = v.icon.as_deref().and_then(|n| atlas.uv(n)) {
                    dropped_item(v, uv, out);
                }
                continue;
            }
            _ => {
                generic_box(v, atlas, out);
                continue;
            }
        };
        if layers.iter().any(|l| atlas.uv(l.0).is_none()) {
            generic_box(v, atlas, out);
            continue;
        }
        for (tex, parts, tex_size) in layers {
            // Yeux de l'araignée et de l'enderman : toujours éclairés.
            draw_parts(v, atlas.uv(tex).unwrap(), &parts, tex_size, tex.ends_with("_eyes"), out);
        }
    }
}

fn draw_parts(v: &View, uv: [f32; 4], parts: &[Part], tex_size: [f32; 2], glow: bool, out: &mut (Vec<Vertex>, Vec<u32>)) {
    {
        let (du, dv) = ((uv[2] - uv[0]) / tex_size[0], (uv[3] - uv[1]) / tex_size[1]);
        let scale = if v.kind == "cave_spider" { 0.7 } else { 1.0 };
        let to_world = Mat4::from_translation(v.pos) * Mat4::from_rotation_y(-v.yaw.to_radians()) * Mat4::from_scale(Vec3::splat(scale / 16.0));
        let light = if glow { [255, 255, 0, 0] } else { [v.light.0 * 17, v.light.1 * 17, 0, 0] };
        for part in parts {
            let pv = Vec3::from(part.pivot);
            let mut m = to_world;
            if let Some((pp, rx)) = part.parent {
                let pp = Vec3::from(pp);
                m = m * Mat4::from_translation(pp) * Mat4::from_rotation_x(rx) * Mat4::from_translation(-pp);
            }
            let rot = Mat4::from_rotation_z(part.rot_yz[1]) * Mat4::from_rotation_y(part.rot_yz[0]) * Mat4::from_rotation_x(part.rot_x);
            let m = m * Mat4::from_translation(pv) * rot * Mat4::from_translation(-pv);
            for c in &part.cubes {
                for (n, corners, r) in faces(c) {
                    let k = (SHADE[n] * 255.0) as u8;
                    let (mut ul, mut ur) = (uv[0] + r[0] * du, uv[0] + (r[0] + r[2]) * du);
                    if c.mirror {
                        std::mem::swap(&mut ul, &mut ur);
                    }
                    let (vt, vb) = (uv[1] + r[1] * dv, uv[1] + (r[1] + r[3]) * dv);
                    let uvs = [[ul, vb], [ur, vb], [ur, vt], [ul, vt]];
                    let base = out.0.len() as u32;
                    for i in 0..4 {
                        out.0.push(Vertex { pos: m.transform_point3(corners[i]).to_array(), uv: uvs[i], color: [k, k, k, 255], light });
                    }
                    out.1.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
                }
            }
        }
    }
}

/// Boîte de la taille de l'entité, teinte d'après son type (en attendant un vrai modèle).
fn generic_box(v: &View, atlas: &UiAtlas, out: &mut (Vec<Vertex>, Vec<u32>)) {
    let Some(uv) = atlas.uv("white") else { return };
    let h = v.kind.bytes().fold(2166136261u32, |a, b| (a ^ b as u32).wrapping_mul(16777619));
    let col = [(h & 0xFF) as f32 / 255.0, ((h >> 8) & 0xFF) as f32 / 255.0, ((h >> 16) & 0xFF) as f32 / 255.0].map(|c| 0.35 + c * 0.6);
    let c = Cube { from: [-v.width * 8.0, 0.0, -v.width * 8.0], size: [v.width * 16.0, v.height * 16.0, v.width * 16.0], uv: [0.0, 0.0], mirror: false, inflate: 0.0 };
    let m = Mat4::from_translation(v.pos) * Mat4::from_rotation_y(-v.yaw.to_radians()) * Mat4::from_scale(Vec3::splat(1.0 / 16.0));
    let light = [v.light.0 * 17, v.light.1 * 17, 0, 0];
    let mid = [(uv[0] + uv[2]) / 2.0, (uv[1] + uv[3]) / 2.0];
    for (n, corners, _) in faces(&c) {
        let k = SHADE[n];
        let color = [(col[0] * k * 255.0) as u8, (col[1] * k * 255.0) as u8, (col[2] * k * 255.0) as u8, 255];
        let base = out.0.len() as u32;
        for p in corners {
            out.0.push(Vertex { pos: m.transform_point3(p).to_array(), uv: mid, color, light });
        }
        out.1.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
}

/// Personnage de l'inventaire : le modèle projeté à plat (vue orthographique de face), faces triées
/// de la plus lointaine à la plus proche. `center` : centre à l'écran ; `px` : pixels par bloc.
pub fn figure(v: &View, atlas: &UiAtlas, center: (f32, f32), px: f32, out: &mut (Vec<UiVertex>, Vec<u32>)) {
    let mut m = (Vec::new(), Vec::new());
    build(std::slice::from_ref(v), atlas, &mut m);
    let mut faces: Vec<(f32, usize)> = (0..m.0.len() / 4).map(|f| ((0..4).map(|i| m.0[f * 4 + i].pos[2]).sum::<f32>(), f)).collect();
    faces.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, f) in faces {
        let base = out.0.len() as u32;
        for i in 0..4 {
            let p = &m.0[f * 4 + i];
            out.0.push(UiVertex { pos: [center.0 + p.pos[0] * px, center.1 - p.pos[1] * px], uv: p.uv, color: p.color });
        }
        out.1.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
}
