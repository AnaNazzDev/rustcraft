//! Maillage d'une section de 16×16×16 blocs.

use crate::atlas::Atlas;
use crate::models::{Baked, Tint, DIRS};
use azalea::block::BlockState;
use azalea::core::position::{ChunkBlockPos, ChunkPos};
use azalea::world::World;
use bytemuck::{Pod, Zeroable};
use glam::{IVec3, Vec2, Vec3};
use std::sync::Arc;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    pub color: [u8; 4],
}

#[derive(Default)]
pub struct MeshData {
    pub solid: (Vec<Vertex>, Vec<u32>),
    pub translucent: (Vec<Vertex>, Vec<u32>),
}

/// Tous les états de bloc cuits, indexés par identifiant d'état.
pub struct BlockRegistry {
    pub baked: Vec<Baked>,
    pub atlas: Atlas,
    pub fluid_tex: [u32; 2],
}

impl BlockRegistry {
    #[inline]
    pub fn get(&self, s: BlockState) -> &Baked {
        &self.baked[s.id() as usize]
    }
}

const SHADE: [f32; 6] = [0.5, 1.0, 0.8, 0.8, 0.6, 0.6];
const AO: [f32; 4] = [0.45, 0.62, 0.8, 1.0];

fn tint_color(t: Tint) -> [f32; 3] {
    let c = match t {
        Tint::None => return [1.0, 1.0, 1.0],
        Tint::Grass => 0x91BD59,
        Tint::Foliage => 0x77AB2F,
        Tint::Birch => 0x80A755,
        Tint::Spruce => 0x619961,
        Tint::Water => 0x3F76E4,
    };
    [((c >> 16) & 255) as f32 / 255.0, ((c >> 8) & 255) as f32 / 255.0, (c & 255) as f32 / 255.0]
}

/// Copie des états de bloc d'une section + une bordure d'un bloc.
pub struct Neighborhood {
    states: Vec<u16>,
}

const P: i32 = 18;

impl Neighborhood {
    /// Renvoie None si la section est entièrement vide (rien à mailler).
    pub fn gather(world: &World, cx: i32, sy: i32, cz: i32) -> Option<Neighborhood> {
        let min_y = world.chunks.min_y();
        let height = world.chunks.height() as i32;
        let mut chunks: [[Option<Arc<parking_lot::RwLock<azalea::world::Chunk>>>; 3]; 3] = Default::default();
        for dx in 0..3 {
            for dz in 0..3 {
                chunks[dx][dz] = world.chunks.get(&ChunkPos::new(cx + dx as i32 - 1, cz + dz as i32 - 1));
            }
        }
        let center = chunks[1][1].as_ref()?;
        {
            let c = center.read();
            let idx = ((sy * 16 - min_y) / 16) as usize;
            if c.sections.get(idx).is_none_or(|s| s.block_count == 0 && s.fluid_count == 0) {
                return None;
            }
        }
        let guards: Vec<Vec<_>> = chunks
            .iter()
            .map(|row| row.iter().map(|c| c.as_ref().map(|c| c.read())).collect())
            .collect();
        let mut states = vec![0u16; (P * P * P) as usize];
        let base_y = sy * 16;
        for y in -1..17 {
            let wy = base_y + y;
            if wy < min_y || wy >= min_y + height {
                continue;
            }
            for z in -1..17 {
                for x in -1..17 {
                    let (dx, lx) = (((x + 16) / 16) as usize, (x + 16) % 16);
                    let (dz, lz) = (((z + 16) / 16) as usize, (z + 16) % 16);
                    let Some(ch) = &guards[dx][dz] else { continue };
                    let pos = ChunkBlockPos { x: lx as u8, y: wy, z: lz as u8 };
                    if let Some(s) = ch.get_block_state(&pos, min_y) {
                        states[Self::idx(x, y, z)] = s.id();
                    }
                }
            }
        }
        Some(Neighborhood { states })
    }

    #[inline]
    fn idx(x: i32, y: i32, z: i32) -> usize {
        ((y + 1) * P * P + (z + 1) * P + (x + 1)) as usize
    }

    #[inline]
    fn at(&self, p: IVec3) -> BlockState {
        BlockState::try_from(self.states[Self::idx(p.x, p.y, p.z)]).unwrap_or(BlockState::AIR)
    }
}

pub fn mesh_section(reg: &BlockRegistry, nb: &Neighborhood, origin: Vec3) -> MeshData {
    let mut out = MeshData::default();
    let full = |s: BlockState| reg.get(s).opaque_faces == 0x3F;
    for y in 0..16 {
        for z in 0..16 {
            for x in 0..16 {
                let p = IVec3::new(x, y, z);
                let s = nb.at(p);
                if s.is_air() {
                    continue;
                }
                let b = reg.get(s);
                let bpos = origin + p.as_vec3();
                for q in &b.quads {
                    if let Some(c) = q.cull {
                        let n = nb.at(p + IVec3::from(DIRS[c]));
                        if reg.get(n).opaque_faces & (1 << (c ^ 1)) != 0 {
                            continue;
                        }
                        // verre contre verre identique : on ne dessine pas la face commune
                        if b.translucent && n == s {
                            continue;
                        }
                    }
                    let shade = if q.shade { SHADE[q.normal] } else { 1.0 };
                    let tint = tint_color(q.tint);
                    let (uv0, uvs) = reg.atlas.rect(q.tex);
                    let normal = IVec3::from(DIRS[q.normal]);
                    let mut colors = [[0u8; 4]; 4];
                    for (i, corner) in q.pos.iter().enumerate() {
                        let ao = if q.shade { vertex_ao(nb, &full, p, normal, *corner) } else { 1.0 };
                        let k = shade * ao;
                        colors[i] = [
                            (tint[0] * k * 255.0) as u8,
                            (tint[1] * k * 255.0) as u8,
                            (tint[2] * k * 255.0) as u8,
                            255,
                        ];
                    }
                    let target = if b.translucent { &mut out.translucent } else { &mut out.solid };
                    push_quad(target, bpos, &q.pos, &q.uv, uv0, uvs, &colors);
                }
                if b.fluid != 0 {
                    mesh_fluid(reg, nb, p, bpos, b, &mut out);
                }
            }
        }
    }
    out
}

fn vertex_ao(nb: &Neighborhood, full: &impl Fn(BlockState) -> bool, p: IVec3, n: IVec3, corner: Vec3) -> f32 {
    // Seulement pour les sommets sur le bord du bloc, côté de la normale.
    let axis = if n.x != 0 { 0 } else if n.y != 0 { 1 } else { 2 };
    let plane = corner[axis];
    let on_face = if n[axis] > 0 { plane > 0.999 } else { plane < 0.001 };
    if !on_face {
        return 1.0;
    }
    let (a1, a2) = match axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    };
    let s1 = if corner[a1] > 0.5 { 1 } else { -1 };
    let s2 = if corner[a2] > 0.5 { 1 } else { -1 };
    let mut t1 = IVec3::ZERO;
    t1[a1] = s1;
    let mut t2 = IVec3::ZERO;
    t2[a2] = s2;
    let base = p + n;
    let o1 = full(nb.at(base + t1)) as usize;
    let o2 = full(nb.at(base + t2)) as usize;
    let oc = full(nb.at(base + t1 + t2)) as usize;
    let level = if o1 == 1 && o2 == 1 { 0 } else { 3 - (o1 + o2 + oc) };
    AO[level]
}

fn push_quad(
    target: &mut (Vec<Vertex>, Vec<u32>),
    bpos: Vec3,
    pos: &[Vec3; 4],
    uv: &[Vec2; 4],
    uv0: [f32; 2],
    uvs: [f32; 2],
    colors: &[[u8; 4]; 4],
) {
    let base = target.0.len() as u32;
    // Léger retrait pour éviter de baver sur la tuile voisine de l'atlas.
    let e = 0.0005;
    for i in 0..4 {
        let u = uv[i].x.clamp(e, 1.0 - e);
        let v = uv[i].y.clamp(e, 1.0 - e);
        target.0.push(Vertex {
            pos: (bpos + pos[i]).to_array(),
            uv: [uv0[0] + u * uvs[0], uv0[1] + v * uvs[1]],
            color: colors[i],
        });
    }
    target.1.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

fn mesh_fluid(reg: &BlockRegistry, nb: &Neighborhood, p: IVec3, bpos: Vec3, b: &Baked, out: &mut MeshData) {
    let same = |q: IVec3| reg.get(nb.at(q)).fluid == b.fluid;
    let h = if same(p + IVec3::Y) {
        1.0
    } else if b.fluid_level == 0 || b.fluid_level >= 8 {
        if b.fluid_level >= 8 { 1.0 } else { 8.0 / 9.0 }
    } else {
        (8 - b.fluid_level) as f32 / 9.0
    };
    let tex = reg.fluid_tex[(b.fluid - 1) as usize];
    let (uv0, uvs) = reg.atlas.rect(tex);
    let tint = if b.fluid == 1 { tint_color(Tint::Water) } else { [1.0; 3] };
    let target = if b.fluid == 1 { &mut out.translucent } else { &mut out.solid };
    let v = Vec3::new;
    let faces: [(usize, [Vec3; 4]); 6] = [
        (0, [v(0., 0., 1.), v(0., 0., 0.), v(1., 0., 0.), v(1., 0., 1.)]),
        (1, [v(0., h, 0.), v(0., h, 1.), v(1., h, 1.), v(1., h, 0.)]),
        (2, [v(1., h, 0.), v(1., 0., 0.), v(0., 0., 0.), v(0., h, 0.)]),
        (3, [v(0., h, 1.), v(0., 0., 1.), v(1., 0., 1.), v(1., h, 1.)]),
        (4, [v(0., h, 0.), v(0., 0., 0.), v(0., 0., 1.), v(0., h, 1.)]),
        (5, [v(1., h, 1.), v(1., 0., 1.), v(1., 0., 0.), v(1., h, 0.)]),
    ];
    for (d, pos) in faces {
        let q = p + IVec3::from(DIRS[d]);
        if same(q) {
            continue;
        }
        let nbk = reg.get(nb.at(q));
        if nbk.opaque_faces & (1 << (d ^ 1)) != 0 && d != 1 {
            continue;
        }
        let k = SHADE[d];
        let c = [(tint[0] * k * 255.0) as u8, (tint[1] * k * 255.0) as u8, (tint[2] * k * 255.0) as u8, 255];
        let uv = [Vec2::new(0., 0.), Vec2::new(0., 1.), Vec2::new(1., 1.), Vec2::new(1., 0.)];
        push_quad(target, bpos, &pos, &uv, uv0, uvs, &[c; 4]);
    }
}
