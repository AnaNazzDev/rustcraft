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
