//! Maillage d'une section de 16×16×16 blocs.

use crate::atlas::Atlas;
use crate::models::{Baked, Tint, DIRS};
use azalea::block::BlockState;
use azalea::core::position::{ChunkBiomePos, ChunkBlockPos, ChunkPos};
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
    /// x = lumière du ciel, y = lumière des blocs (0..15 × 17).
    pub light: [u8; 4],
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
    /// textures/colormap/grass.png et foliage.png (256x256)
    pub grass_map: Option<image::RgbaImage>,
    pub foliage_map: Option<image::RgbaImage>,
    /// Couleurs par biome (indice = identifiant réseau), calculées au premier besoin.
    pub biomes: parking_lot::Mutex<Option<Arc<Vec<BiomeTint>>>>,
}

impl BlockRegistry {
    #[inline]
    pub fn get(&self, s: BlockState) -> &Baked {
        &self.baked[s.id() as usize]
    }

    /// Table des teintes de biome, construite depuis le registre envoyé par le serveur.
    pub fn biome_table(&self, world: &World) -> Arc<Vec<BiomeTint>> {
        let mut g = self.biomes.lock();
        if let Some(t) = g.as_ref() {
            return t.clone();
        }
        let key = azalea::Identifier::new("minecraft:worldgen/biome");
        let Some(reg) = world.registries.extra.get(&key) else {
            return Arc::new(Vec::new());
        };
        let t: Vec<BiomeTint> = reg.map.values().map(|b| self.biome_tint(b)).collect();
        let t = Arc::new(t);
        if !t.is_empty() {
            *g = Some(t.clone());
        }
        t
    }

    pub fn reset_biomes(&self) {
        *self.biomes.lock() = None;
    }

    fn biome_tint(&self, b: &simdnbt::owned::NbtCompound) -> BiomeTint {
        let temp = b.float("temperature").unwrap_or(0.8);
        let down = b.float("downfall").unwrap_or(0.4);
        let fx = b.compound("effects");
        let col = |name: &str| -> Option<u32> {
            let t = fx?.get(name)?;
            if let Some(i) = t.int() {
                return Some(i as u32 & 0xFFFFFF);
            }
            let s = t.string()?.to_str();
            u32::from_str_radix(s.trim_start_matches('#'), 16).ok()
        };
        let modifier = fx.and_then(|f| f.string("grass_color_modifier")).map(|s| s.to_str().into_owned());
        let sample = |map: &Option<image::RgbaImage>, def: u32| -> u32 {
            let Some(m) = map else { return def };
            let t = temp.clamp(0.0, 1.0);
            let d = down.clamp(0.0, 1.0) * t;
            let x = (((1.0 - t) * 255.0) as u32).min(m.width() - 1);
            let y = (((1.0 - d) * 255.0) as u32).min(m.height() - 1);
            let p = m.get_pixel(x, y).0;
            (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32
        };
        let mut grass = col("grass_color").unwrap_or_else(|| sample(&self.grass_map, 0x91BD59));
        match modifier.as_deref() {
            Some("dark_forest") => grass = ((grass & 0xFEFEFE) + 0x28340A) >> 1,
            // le vrai marais alterne deux teintes selon un bruit ; on garde la plus fréquente
            Some("swamp") => grass = 0x6A7039,
            _ => {}
        }
        let foliage = col("foliage_color").unwrap_or_else(|| sample(&self.foliage_map, 0x77AB2F));
        let water = col("water_color").unwrap_or(0x3F76E4);
        // 26.2 : ciel et brouillard sont des attributs d'environnement du biome (visual/sky_color...).
        let attrs = b.compound("attributes");
        let attr = |name: &str| -> Option<u32> {
            let a = attrs?;
            let t = a.get(name).or_else(|| a.get(name.trim_start_matches("minecraft:")))?;
            if let Some(i) = t.int() {
                return Some(i as u32 & 0xFFFFFF);
            }
            let s = t.string()?.to_str();
            u32::from_str_radix(s.trim_start_matches('#'), 16).ok().map(|v| v & 0xFFFFFF)
        };
        let sky = attr("minecraft:visual/sky_color").or_else(|| col("sky_color")).unwrap_or(0x78A7FF);
        let fog = attr("minecraft:visual/fog_color").or_else(|| col("fog_color")).unwrap_or(0xC0D8FF);
        BiomeTint { grass: rgb(grass), foliage: rgb(foliage), water: rgb(water), sky: rgb(sky), fog: rgb(fog) }
    }

    /// Teinte du biome à une position du monde (None si le tronçon n'est pas chargé).
    pub fn biome_at(&self, world: &World, p: IVec3) -> Option<BiomeTint> {
        let min_y = world.chunks.min_y();
        let ch = world.chunks.get(&ChunkPos::new(p.x.div_euclid(16), p.z.div_euclid(16)))?;
        let bp = ChunkBlockPos { x: p.x.rem_euclid(16) as u8, y: p.y.clamp(min_y, min_y + world.chunks.height() as i32 - 1), z: p.z.rem_euclid(16) as u8 };
        let b = ch.read().get_biome(ChunkBiomePos::from(&bp), min_y)?;
        self.biome_table(world).get(u32::from(b) as usize).copied()
    }
}

#[derive(Clone, Copy)]
pub struct BiomeTint {
    pub grass: [f32; 3],
    pub foliage: [f32; 3],
    pub water: [f32; 3],
    pub sky: [f32; 3],
    pub fog: [f32; 3],
}

impl Default for BiomeTint {
    fn default() -> Self {
        BiomeTint { grass: rgb(0x91BD59), foliage: rgb(0x77AB2F), water: rgb(0x3F76E4), sky: rgb(0x78A7FF), fog: rgb(0xC0D8FF) }
    }
}

fn rgb(c: u32) -> [f32; 3] {
    [((c >> 16) & 255) as f32 / 255.0, ((c >> 8) & 255) as f32 / 255.0, (c & 255) as f32 / 255.0]
}

const SHADE: [f32; 6] = [0.5, 1.0, 0.8, 0.8, 0.6, 0.6];
const AO: [f32; 4] = [0.45, 0.62, 0.8, 1.0];

fn tint_color(nb: &Neighborhood, t: Tint, x: i32, z: i32) -> [f32; 3] {
    let c = nb.tints[(z * 16 + x) as usize];
    match t {
        Tint::None => [1.0, 1.0, 1.0],
        Tint::Grass => c.grass,
        Tint::Foliage => c.foliage,
        Tint::Birch => rgb(0x80A755),
        Tint::Spruce => rgb(0x619961),
        Tint::Water => c.water,
    }
}

/// Copie des états de bloc d'une section + une bordure d'un bloc.
pub struct Neighborhood {
    states: Vec<u16>,
    /// Teintes de biome lissées (fondu 5x5 comme le jeu), par colonne de la section.
    tints: Vec<BiomeTint>,
    /// Lumière par bloc (ciel << 4 | bloc), même grille que `states`.
    light: Vec<u8>,
}

const P: i32 = 18;

impl Neighborhood {
    /// Renvoie None si la section est entièrement vide (rien à mailler).
    pub fn gather(reg: &BlockRegistry, world: &World, cx: i32, sy: i32, cz: i32) -> Option<Neighborhood> {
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
        // Lumière (ciel, bloc) envoyée par le serveur.
        let mut light = vec![0xF0u8; (P * P * P) as usize];
        {
            let st = crate::light::store().read();
            let cols: Vec<Vec<Option<&crate::light::ChunkLight>>> = (0..3)
                .map(|dx| (0..3).map(|dz| st.get(&[cx + dx - 1, cz + dz - 1])).collect())
                .collect();
            for y in -1..17 {
                let wy = base_y + y;
                let si = (wy - min_y).div_euclid(16) + 1;
                if si < 0 {
                    continue;
                }
                let ly = wy.rem_euclid(16);
                for z in -1..17 {
                    for x in -1..17 {
                        let (dx, lx) = (((x + 16) / 16) as usize, (x + 16) % 16);
                        let (dz, lz) = (((z + 16) / 16) as usize, (z + 16) % 16);
                        let Some(cl) = cols[dx][dz] else { continue };
                        let (sk, bl) = cl.get(si as usize, lx, ly, lz);
                        light[Self::idx(x, y, z)] = (sk << 4) | bl;
                    }
                }
            }
        }
        // Teintes : biome de chaque colonne sur 20x20 (bordure de 2), au milieu de la section, puis moyenne 5x5.
        let table = reg.biome_table(world);
        let mid_y = (base_y + 8).clamp(min_y, min_y + height - 1);
        let mut raw = vec![BiomeTint::default(); 20 * 20];
        for z in -2..18 {
            for x in -2..18 {
                let (dx, lx) = (((x + 16) / 16) as usize, (x + 16) % 16);
                let (dz, lz) = (((z + 16) / 16) as usize, (z + 16) % 16);
                let Some(ch) = &guards[dx][dz] else { continue };
                let bp = ChunkBlockPos { x: lx as u8, y: mid_y, z: lz as u8 };
                if let Some(b) = ch.get_biome(ChunkBiomePos::from(&bp), min_y) {
                    if let Some(t) = table.get(u32::from(b) as usize) {
                        raw[((z + 2) * 20 + x + 2) as usize] = *t;
                    }
                }
            }
        }
        let mut tints = vec![BiomeTint::default(); 256];
        for z in 0..16 {
            for x in 0..16 {
                let mut acc = [[0f32; 3]; 3];
                for oz in 0..5 {
                    for ox in 0..5 {
                        let t = &raw[((z + oz) * 20 + x + ox) as usize];
                        for i in 0..3 {
                            acc[0][i] += t.grass[i];
                            acc[1][i] += t.foliage[i];
                            acc[2][i] += t.water[i];
                        }
                    }
                }
                let f = |a: [f32; 3]| a.map(|v| v / 25.0);
                tints[(z * 16 + x) as usize] = BiomeTint { grass: f(acc[0]), foliage: f(acc[1]), water: f(acc[2]), ..BiomeTint::default() };
            }
        }
        Some(Neighborhood { states, tints, light })
    }

    #[inline]
    fn idx(x: i32, y: i32, z: i32) -> usize {
        ((y + 1) * P * P + (z + 1) * P + (x + 1)) as usize
    }

    #[inline]
    fn light_at(&self, p: IVec3) -> u8 {
        self.light[Self::idx(p.x, p.y, p.z)]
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
                    let tint = tint_color(nb, q.tint, x, z);
                    let (uv0, uvs) = reg.atlas.rect(q.tex);
                    let normal = IVec3::from(DIRS[q.normal]);
                    let mut colors = [[0u8; 4]; 4];
                    let mut lights = [[0u8; 4]; 4];
                    for (i, corner) in q.pos.iter().enumerate() {
                        let (ao, l) = vertex_ao(nb, &full, p, normal, *corner, q.shade);
                        lights[i] = l;
                        let k = shade * ao;
                        colors[i] = [
                            (tint[0] * k * 255.0) as u8,
                            (tint[1] * k * 255.0) as u8,
                            (tint[2] * k * 255.0) as u8,
                            255,
                        ];
                    }
                    let target = if b.translucent { &mut out.translucent } else { &mut out.solid };
                    push_quad(target, bpos, &q.pos, &q.uv, uv0, uvs, &colors, &lights);
                }
                if b.fluid != 0 {
                    mesh_fluid(reg, nb, p, bpos, b, &mut out);
                }
            }
        }
    }
    out
}

/// Occlusion ambiante et lumière lissée d'un sommet (comme l'éclairage doux du jeu).
fn vertex_ao(nb: &Neighborhood, full: &impl Fn(BlockState) -> bool, p: IVec3, n: IVec3, corner: Vec3, shade: bool) -> (f32, [u8; 4]) {
    let unpack = |l: u8| [((l >> 4) * 17), ((l & 15) * 17), 0, 0];
    // Seulement pour les sommets sur le bord du bloc, côté de la normale.
    let axis = if n.x != 0 { 0 } else if n.y != 0 { 1 } else { 2 };
    let plane = corner[axis];
    let on_face = if n[axis] > 0 { plane > 0.999 } else { plane < 0.001 };
    if !on_face {
        return (1.0, unpack(nb.light_at(p)));
    }
    let base = p + n;
    // Face collée à un bloc plein (herbes en croix, faces non masquées) : on prend la lumière du bloc lui-même.
    let c = if full(nb.at(base)) { nb.light_at(p) } else { nb.light_at(base) };
    if !shade {
        return (1.0, unpack(c));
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
    let o1 = full(nb.at(base + t1));
    let o2 = full(nb.at(base + t2));
    let oc = full(nb.at(base + t1 + t2));
    let level = if o1 && o2 { 0 } else { 3 - (o1 as usize + o2 as usize + oc as usize) };
    // Lumière : moyenne des 4 blocs autour du sommet ; un bloc plein (lumière 0) prend la valeur du centre.
    let pick = |q: IVec3| {
        let l = nb.light_at(q);
        if l == 0 { c } else { l }
    };
    let l1 = pick(base + t1);
    let l2 = pick(base + t2);
    let lc = if o1 && o2 { l1 } else { pick(base + t1 + t2) };
    let (mut sk, mut bl) = (0u32, 0u32);
    for l in [c, l1, l2, lc] {
        sk += (l >> 4) as u32;
        bl += (l & 15) as u32;
    }
    (AO[level], [(sk * 17 / 4) as u8, (bl * 17 / 4) as u8, 0, 0])
}

fn push_quad(
    target: &mut (Vec<Vertex>, Vec<u32>),
    bpos: Vec3,
    pos: &[Vec3; 4],
    uv: &[Vec2; 4],
    uv0: [f32; 2],
    uvs: [f32; 2],
    colors: &[[u8; 4]; 4],
    lights: &[[u8; 4]; 4],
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
            light: lights[i],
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
    let tint = if b.fluid == 1 { tint_color(nb, Tint::Water, p.x, p.z) } else { [1.0; 3] };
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
        let l = nb.light_at(p).max(nb.light_at(p + IVec3::Y));
        let lv = [(l >> 4) * 17, (l & 15) * 17, 0, 0];
        let uv = [Vec2::new(0., 0.), Vec2::new(0., 1.), Vec2::new(1., 1.), Vec2::new(1., 0.)];
        push_quad(target, bpos, &pos, &uv, uv0, uvs, &[c; 4], &[lv; 4]);
    }
}
