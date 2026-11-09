//! Lumière envoyée par le serveur (ciel et blocs), comme le client vanilla :
//! azalea ne la garde pas, on lit nous-mêmes les paquets `LevelChunkWithLight` et `LightUpdate`.
//! Une colonne a une section de plus en dessous et une au-dessus du monde (index 0 = min_section - 1).

use azalea::protocol::packets::game::c_light_update::ClientboundLightUpdatePacketData;
use parking_lot::RwLock;
use std::collections::HashMap;
use std::sync::LazyLock;

pub type Layer = Option<Box<[u8]>>;

#[derive(Default)]
pub struct ChunkLight {
    pub sky: Vec<Layer>,
    pub block: Vec<Layer>,
}

static STORE: LazyLock<RwLock<HashMap<[i32; 2], ChunkLight>>> = LazyLock::new(Default::default);

pub fn store() -> &'static RwLock<HashMap<[i32; 2], ChunkLight>> {
    &STORE
}

pub fn has(cx: i32, cz: i32) -> bool {
    STORE.read().contains_key(&[cx, cz])
}

pub fn clear() {
    STORE.write().clear();
}

pub fn remove(cx: i32, cz: i32) {
    STORE.write().remove(&[cx, cz]);
}

fn bit(set: &azalea::core::bitset::BitSet, i: usize) -> bool {
    set.get(i).unwrap_or(false)
}

/// Applique des données de lumière ; renvoie les index de section modifiés.
pub fn apply(cx: i32, cz: i32, d: &ClientboundLightUpdatePacketData) -> Vec<usize> {
    let mut changed = Vec::new();
    let mut st = STORE.write();
    let ch = st.entry([cx, cz]).or_default();
    let n = d.sky_y_mask.len().max(d.block_y_mask.len()).max(d.empty_sky_y_mask.len()).max(d.empty_block_y_mask.len());
    for (layers, mask, empty, data) in [
        (&mut ch.sky, &d.sky_y_mask, &d.empty_sky_y_mask, &d.sky_updates),
        (&mut ch.block, &d.block_y_mask, &d.empty_block_y_mask, &d.block_updates),
    ] {
        let mut it = data.iter();
        for i in 0..n {
            let new = if bit(mask, i) {
                it.next().filter(|a| a.len() == 2048).map(|a| a.clone())
            } else if bit(empty, i) {
                Some(vec![0u8; 2048].into_boxed_slice())
            } else {
                continue;
            };
            if layers.len() <= i {
                layers.resize_with(i + 1, || None);
            }
            layers[i] = new;
            changed.push(i);
        }
    }
    changed.sort_unstable();
    changed.dedup();
    changed
}

#[inline]
pub fn nibble(layer: &[u8], x: i32, y: i32, z: i32) -> u8 {
    let i = ((y << 8) | (z << 4) | x) as usize;
    (layer[i >> 1] >> ((i & 1) * 4)) & 0xF
}

impl ChunkLight {
    /// Lumière (ciel, bloc) d'un bloc ; `si` = index de section (0 = sous le monde).
    pub fn get(&self, si: usize, x: i32, y: i32, z: i32) -> (u8, u8) {
        let sky = match self.sky.get(si) {
            Some(Some(l)) => nibble(l, x, y, z),
            // Pas de données : au-dessus de tout ce qui est connu, plein ciel ; sinon noir.
            _ => {
                if self.sky.iter().skip(si + 1).any(|l| l.is_some()) { 0 } else { 15 }
            }
        };
        let block = match self.block.get(si) {
            Some(Some(l)) => nibble(l, x, y, z),
            _ => 0,
        };
        (sky, block)
    }
}

/// Lumière (ciel, bloc) d'un bloc du monde ; `min_y` = bas du monde.
pub fn at(x: i32, y: i32, z: i32, min_y: i32) -> (u8, u8) {
    let st = STORE.read();
    let Some(cl) = st.get(&[x.div_euclid(16), z.div_euclid(16)]) else { return (15, 0) };
    let si = (y - min_y).div_euclid(16) + 1;
    if si < 0 {
        return (0, 0);
    }
    cl.get(si as usize, x.rem_euclid(16), y.rem_euclid(16), z.rem_euclid(16))
}

// ---------------------------------------------------------------------------
// Propagation côté client. Le serveur n'envoie la lumière d'un changement de bloc
// qu'aux joueurs en bord de vue : comme le client vanilla, on la recalcule nous-mêmes.

/// Lumière émise par un état de bloc (valeurs vanilla).
pub fn emission(id: &str, props: &HashMap<&'static str, &'static str>) -> u8 {
    let lit = props.get("lit") == Some(&"true");
    let n = |k: &str| props.get(k).and_then(|v| v.parse::<u8>().ok()).unwrap_or(0);
    match id {
        "glowstone" | "sea_lantern" | "lantern" | "jack_o_lantern" | "beacon" | "shroomlight" | "conduit" | "end_gateway" | "end_portal"
        | "lava" | "fire" | "ochre_froglight" | "verdant_froglight" | "pearlescent_froglight" => 15,
        "torch" | "wall_torch" | "end_rod" | "copper_torch" | "copper_wall_torch" | "copper_lantern" | "exposed_copper_lantern"
        | "weathered_copper_lantern" | "oxidized_copper_lantern" | "waxed_copper_lantern" | "waxed_exposed_copper_lantern"
        | "waxed_weathered_copper_lantern" | "waxed_oxidized_copper_lantern" => 14,
        "cave_vines" | "cave_vines_plant" => if props.get("berries") == Some(&"true") { 14 } else { 0 },
        "redstone_lamp" | "campfire" => if lit { 15 } else { 0 },
        "furnace" | "blast_furnace" | "smoker" => if lit { 13 } else { 0 },
        "nether_portal" => 11,
        "soul_torch" | "soul_wall_torch" | "soul_lantern" | "soul_fire" | "crying_obsidian" => 10,
        "soul_campfire" => if lit { 10 } else { 0 },
        "redstone_ore" | "deepslate_redstone_ore" => if lit { 9 } else { 0 },
        "enchanting_table" | "ender_chest" | "glow_lichen" => 7,
        "redstone_torch" | "redstone_wall_torch" => if lit { 7 } else { 0 },
        "amethyst_cluster" => 5,
        "large_amethyst_bud" => 4,
        "magma_block" => 3,
        "medium_amethyst_bud" => 2,
        "small_amethyst_bud" | "brewing_stand" | "brown_mushroom" | "dragon_egg" | "end_portal_frame" | "sculk_sensor"
        | "calibrated_sculk_sensor" => 1,
        "light" => n("level"),
        "respawn_anchor" => [0, 3, 7, 11, 15][n("charges").min(4) as usize],
        "sea_pickle" if props.get("waterlogged") == Some(&"true") => 3 + 3 * n("pickles"),
        "trial_spawner" | "vault" => if props.get("trial_spawner_state").is_some_and(|s| *s != "inactive") || props.get("vault_state").is_some_and(|s| *s != "inactive") { 12 } else { 6 },
        s if s.ends_with("candle") && lit => 3 * n("candles"),
        s if s.ends_with("copper_bulb") && lit => match s.trim_start_matches("waxed_") {
            "copper_bulb" => 15,
            "exposed_copper_bulb" => 12,
            "weathered_copper_bulb" => 8,
            _ => 4,
        },
        _ => 0,
    }
}

/// Atténuation propre au bloc, hors cubes pleins opaques (qui valent 15, voir `models::finalize`).
pub fn base_damp(id: &str, props: &HashMap<&'static str, &'static str>) -> u8 {
    if id.ends_with("leaves") || matches!(id, "water" | "bubble_column" | "cobweb" | "ice" | "frosted_ice" | "slime_block" | "honey_block")
        || props.get("waterlogged") == Some(&"true")
    {
        1
    } else {
        0
    }
}

/// Couches modifiables : une couche absente est créée (ciel : 15 au-dessus de tout ce qui est connu, sinon 0).
fn layer_mut(ch: &mut ChunkLight, sky: bool, si: usize) -> &mut [u8] {
    let fill = if sky && !ch.sky.iter().skip(si + 1).any(|l| l.is_some()) { 0xFF } else { 0 };
    let layers = if sky { &mut ch.sky } else { &mut ch.block };
    if layers.len() <= si {
        layers.resize_with(si + 1, || None);
    }
    layers[si].get_or_insert_with(|| vec![fill; 2048].into_boxed_slice())
}

struct Grid<'a> {
    st: &'a mut HashMap<[i32; 2], ChunkLight>,
    min_y: i32,
    height: i32,
    sky: bool,
    touched: &'a mut std::collections::HashSet<[i32; 3]>,
}

impl Grid<'_> {
    fn get(&self, x: i32, y: i32, z: i32) -> u8 {
        if y >= self.min_y + self.height {
            return if self.sky { 15 } else { 0 };
        }
        if y < self.min_y {
            return 0;
        }
        let Some(cl) = self.st.get(&[x.div_euclid(16), z.div_euclid(16)]) else { return 0 };
        let si = ((y - self.min_y).div_euclid(16) + 1) as usize;
        let (s, b) = cl.get(si, x.rem_euclid(16), y.rem_euclid(16), z.rem_euclid(16));
        if self.sky { s } else { b }
    }
    fn set(&mut self, x: i32, y: i32, z: i32, v: u8) {
        if y < self.min_y || y >= self.min_y + self.height {
            return;
        }
        let (cx, cz) = (x.div_euclid(16), z.div_euclid(16));
        let Some(cl) = self.st.get_mut(&[cx, cz]) else { return };
        let si = ((y - self.min_y).div_euclid(16) + 1) as usize;
        let l = layer_mut(cl, self.sky, si);
        let i = ((y.rem_euclid(16) << 8) | (z.rem_euclid(16) << 4) | x.rem_euclid(16)) as usize;
        let sh = (i & 1) * 4;
        l[i >> 1] = (l[i >> 1] & !(0xF << sh)) | (v << sh);
        self.touched.insert([cx, si as i32, cz]);
    }
}

const DIRS: [[i32; 3]; 6] = [[0, -1, 0], [0, 1, 0], [-1, 0, 0], [1, 0, 0], [0, 0, -1], [0, 0, 1]];

/// Recalcule la lumière autour des blocs modifiés. `props(x, y, z)` = (émission, atténuation),
/// `None` si le bloc n'est pas chargé. Renvoie les sections touchées ([cx, index, cz]).
pub fn relight(changes: &[[i32; 3]], min_y: i32, height: i32, props: impl Fn(i32, i32, i32) -> Option<(u8, u8)>) -> Vec<[i32; 3]> {
    use std::collections::VecDeque;
    let mut st = STORE.write();
    let mut touched = std::collections::HashSet::new();
    for sky in [false, true] {
        let mut g = Grid { st: &mut *st, min_y, height, sky, touched: &mut touched };
        let mut dec: VecDeque<([i32; 3], u8)> = VecDeque::new();
        let mut inc: VecDeque<[i32; 3]> = VecDeque::new();
        for &[x, y, z] in changes {
            if !g.st.contains_key(&[x.div_euclid(16), z.div_euclid(16)]) {
                continue;
            }
            let old = g.get(x, y, z);
            if old > 0 {
                g.set(x, y, z, 0);
                dec.push_back(([x, y, z], old));
            }
            if !sky {
                if let Some((e, _)) = props(x, y, z).filter(|p| p.0 > 0) {
                    g.set(x, y, z, e);
                    inc.push_back([x, y, z]);
                }
            }
            for d in DIRS {
                inc.push_back([x + d[0], y + d[1], z + d[2]]);
            }
        }
        // Retrait : on éteint tout ce qui dépendait de l'ancienne valeur.
        while let Some(([x, y, z], lvl)) = dec.pop_front() {
            for d in DIRS {
                let (nx, ny, nz) = (x + d[0], y + d[1], z + d[2]);
                let nl = g.get(nx, ny, nz);
                if nl == 0 || ny >= min_y + height {
                    continue;
                }
                let down15 = sky && d[1] == -1 && lvl == 15 && nl == 15;
                if nl < lvl || down15 {
                    let own = if sky { 0 } else { props(nx, ny, nz).map_or(0, |p| p.0) };
                    g.set(nx, ny, nz, own);
                    if own > 0 {
                        inc.push_back([nx, ny, nz]);
                    }
                    dec.push_back(([nx, ny, nz], nl));
                } else {
                    inc.push_back([nx, ny, nz]);
                }
            }
        }
        // Propagation.
        while let Some([x, y, z]) = inc.pop_front() {
            let lvl = g.get(x, y, z);
            if lvl <= 1 {
                continue;
            }
            for d in DIRS {
                let (nx, ny, nz) = (x + d[0], y + d[1], z + d[2]);
                if ny < min_y || ny >= min_y + height {
                    continue;
                }
                let Some((_, damp)) = props(nx, ny, nz) else { continue };
                if damp >= 15 {
                    continue;
                }
                let new = if sky && d[1] == -1 && lvl == 15 && damp == 0 { 15 } else { lvl.saturating_sub(1 + damp) };
                if new > g.get(nx, ny, nz) {
                    g.set(nx, ny, nz, new);
                    inc.push_back([nx, ny, nz]);
                }
            }
        }
    }
    touched.into_iter().collect()
}
