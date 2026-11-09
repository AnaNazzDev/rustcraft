//! Écrans d'inventaire et de conteneurs : fond du jeu (textures gui/container) et position des cases,
//! reprises des écrans vanilla. Les conteneurs sans écran dédié utilisent la grille des coffres.

use azalea_inventory::Menu;

/// Partie d'une texture de 256×256 : (x, y, l, h) source, puis (x, y) de destination dans le panneau.
pub type Part = ([f32; 4], [f32; 2]);

pub struct Layout {
    pub tex: &'static str,
    pub parts: Vec<Part>,
    pub w: f32,
    pub h: f32,
    /// (index de case dans le menu, x, y) en pixels d'interface.
    pub slots: Vec<(usize, f32, f32)>,
}

pub const TEXTURES: [&str; 4] = ["inventory", "generic_54", "crafting_table", "furnace"];

fn player(slots: &mut Vec<(usize, f32, f32)>, start: usize, top: f32) {
    for i in 0..27 {
        slots.push((start + i, 8.0 + (i % 9) as f32 * 18.0, top + (i / 9) as f32 * 18.0));
    }
    for i in 0..9 {
        slots.push((start + 27 + i, 8.0 + i as f32 * 18.0, top + 58.0));
    }
}

fn full(tex: &'static str, slots: Vec<(usize, f32, f32)>) -> Layout {
    Layout { tex, parts: vec![([0.0, 0.0, 176.0, 166.0], [0.0, 0.0])], w: 176.0, h: 166.0, slots }
}

pub fn layout(menu: &Menu) -> Layout {
    let start = *menu.player_slots_range().start();
    let mut slots = Vec::new();
    match menu {
        Menu::Player(_) => {
            slots.push((0, 154.0, 28.0));
            for i in 0..4 {
                slots.push((1 + i, 98.0 + (i % 2) as f32 * 18.0, 18.0 + (i / 2) as f32 * 18.0));
                slots.push((5 + i, 8.0, 8.0 + i as f32 * 18.0));
            }
            slots.push((45, 77.0, 62.0));
            player(&mut slots, 9, 84.0);
            full("inventory", slots)
        }
        Menu::Crafting { .. } => {
            slots.push((0, 124.0, 35.0));
            for i in 0..9 {
                slots.push((1 + i, 30.0 + (i % 3) as f32 * 18.0, 17.0 + (i / 3) as f32 * 18.0));
            }
            player(&mut slots, start, 84.0);
            full("crafting_table", slots)
        }
        Menu::Furnace { .. } | Menu::BlastFurnace { .. } | Menu::Smoker { .. } => {
            slots.push((0, 56.0, 17.0));
            slots.push((1, 56.0, 53.0));
            slots.push((2, 116.0, 35.0));
            player(&mut slots, start, 84.0);
            full("furnace", slots)
        }
        _ => {
            // Grille de coffre : 9 colonnes, autant de rangées que nécessaire (6 au plus).
            let n = start.min(54);
            let rows = n.div_ceil(9).max(1);
            let top = rows as f32 * 18.0 + 17.0;
            for i in 0..n {
                slots.push((i, 8.0 + (i % 9) as f32 * 18.0, 18.0 + (i / 9) as f32 * 18.0));
            }
            player(&mut slots, start, top + 14.0);
            Layout {
                tex: "generic_54",
                parts: vec![([0.0, 0.0, 176.0, top], [0.0, 0.0]), ([0.0, 126.0, 176.0, 96.0], [0.0, top])],
                w: 176.0,
                h: top + 96.0,
                slots,
            }
        }
    }
}
