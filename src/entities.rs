//! Entités : joueurs et mobs, en modèles « boîtes » comme le jeu (tête, corps, bras, jambes),
//! textures vanilla prises dans l'atlas d'interface. Les mobs sans modèle dédié sont dessinés
//! comme une boîte de leur taille réelle.

use crate::mesh::Vertex;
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
}

/// Textures d'entités chargées dans l'atlas d'interface (nom → chemin).
pub const TEXTURES: [(&str, &str); 7] = [
    ("entity/player", "entity/player/wide/steve"),
    ("entity/zombie", "entity/zombie/zombie"),
    ("entity/husk", "entity/zombie/husk"),
    ("entity/drowned", "entity/zombie/drowned"),
    ("entity/skeleton", "entity/skeleton/skeleton"),
    ("entity/stray", "entity/skeleton/stray"),
    ("entity/creeper", "entity/creeper/creeper"),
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
struct Part {
    pivot: [f32; 3],
    rot_x: f32,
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
        Part { pivot: [0.0, 24.0, 0.0], rot_x: v.pitch.to_radians(), cubes: head },
        Part { pivot: [0.0, 24.0, 0.0], rot_x: 0.0, cubes: vec![cube([-4.0, 12.0, -2.0], [8.0, 12.0, 4.0], [16.0, 16.0])] },
        // Bras droit (côté -X), bras gauche (+X).
        Part { pivot: [-5.0, 22.0, 0.0], rot_x: arm_base + arm_swing, cubes: vec![limb(-arm_x, 12.0, 12.0, [40.0, 16.0], None)] },
        Part { pivot: [5.0, 22.0, 0.0], rot_x: arm_base - arm_swing, cubes: vec![limb(arm_x - lw, 12.0, 12.0, [40.0, 16.0], Some([32.0, 48.0]))] },
        // Jambes.
        Part { pivot: [-2.0, 12.0, 0.0], rot_x: -swing, cubes: vec![limb(-leg_x, 0.0, 12.0, [0.0, 16.0], None)] },
        Part { pivot: [2.0, 12.0, 0.0], rot_x: swing, cubes: vec![limb(leg_x - lw, 0.0, 12.0, [0.0, 16.0], Some([16.0, 48.0]))] },
    ]
}

fn creeper(v: &View) -> Vec<Part> {
    let s = (v.limb * 0.6662).cos() * 1.4 * v.limb_amount;
    let leg = |x: f32, z: f32, a: f32| Part { pivot: [x + 2.0, 6.0, z + 2.0], rot_x: a, cubes: vec![cube([x, 0.0, z], [4.0, 6.0, 4.0], [0.0, 16.0])] };
    vec![
        Part { pivot: [0.0, 18.0, 0.0], rot_x: v.pitch.to_radians(), cubes: vec![cube([-4.0, 18.0, -4.0], [8.0, 8.0, 8.0], [0.0, 0.0])] },
        Part { pivot: [0.0, 18.0, 0.0], rot_x: 0.0, cubes: vec![cube([-4.0, 6.0, -2.0], [8.0, 12.0, 4.0], [16.0, 16.0])] },
        leg(-4.0, 2.0, s),
        leg(0.0, 2.0, -s),
        leg(-4.0, -6.0, -s),
        leg(0.0, -6.0, s),
    ]
}

/// Ombrage par face, comme les blocs.
const SHADE: [f32; 6] = [0.5, 1.0, 0.8, 0.8, 0.6, 0.6];

/// Ajoute les sommets des entités (pour le pipeline opaque, atlas d'interface).
pub fn build(views: &[View], atlas: &UiAtlas, out: &mut (Vec<Vertex>, Vec<u32>)) {
    for v in views {
        let (tex, parts, tex_size) = match v.kind {
            "player" => ("entity/player", humanoid(v, false, true, false), [64.0, 64.0]),
            "zombie" | "husk" | "drowned" => (
                match v.kind {
                    "husk" => "entity/husk",
                    "drowned" => "entity/drowned",
                    _ => "entity/zombie",
                },
                humanoid(v, false, true, true),
                [64.0, 64.0],
            ),
            "skeleton" | "stray" => (if v.kind == "stray" { "entity/stray" } else { "entity/skeleton" }, humanoid(v, true, false, false), [64.0, 32.0]),
            "creeper" => ("entity/creeper", creeper(v), [64.0, 32.0]),
            _ => {
                generic_box(v, atlas, out);
                continue;
            }
        };
        let Some(uv) = atlas.uv(tex) else {
            generic_box(v, atlas, out);
            continue;
        };
        let (du, dv) = ((uv[2] - uv[0]) / tex_size[0], (uv[3] - uv[1]) / tex_size[1]);
        let to_world = Mat4::from_translation(v.pos) * Mat4::from_rotation_y(-v.yaw.to_radians()) * Mat4::from_scale(Vec3::splat(1.0 / 16.0));
        let light = [v.light.0 * 17, v.light.1 * 17, 0, 0];
        for part in &parts {
            let pv = Vec3::from(part.pivot);
            let m = to_world * Mat4::from_translation(pv) * Mat4::from_rotation_x(part.rot_x) * Mat4::from_translation(-pv);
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
