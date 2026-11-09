//! Icônes d'objets à la demande : piles dont l'apparence dépend de leurs composants
//! (`item_model`, `custom_model_data`, `custom_data`…), fréquentes avec les packs de
//! serveur. La définition d'objet est évaluée pour la pile, puis un fil de rendu dessine
//! les couches dans des emplacements réservés de l'atlas d'interface (`dicon/0` …).

use crate::assets::{split_id, Resources};
use crate::itemdef::Layer;
use crate::ui::UiAtlas;
use azalea_inventory::components::{CustomData, CustomModelData, ItemModel};
use azalea_inventory::ItemStack;
use image::RgbaImage;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Instant;

/// Emplacements réservés dans l'atlas d'interface.
pub const SLOTS: usize = 128;
/// Taille d'un emplacement (les textures des packs dépassent souvent 16 px).
pub const SIZE: u32 = 64;

enum State {
    Pending,
    Ready(usize),
    Failed,
}

type Done = (u64, String, Option<RgbaImage>);

pub struct Icons {
    res: Option<Arc<Resources>>,
    gen: u64,
    defs: HashMap<String, Option<Arc<Value>>>,
    by_key: HashMap<String, State>,
    slots: Vec<Option<(String, RgbaImage, Instant)>>,
    jobs: Option<mpsc::Sender<(u64, String, Vec<Layer>)>>,
    tx: mpsc::Sender<Done>,
    rx: mpsc::Receiver<Done>,
    dirty: Vec<usize>,
}

impl Default for Icons {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Icons {
            res: None,
            gen: 0,
            defs: HashMap::new(),
            by_key: HashMap::new(),
            slots: (0..SLOTS).map(|_| None).collect(),
            jobs: None,
            tx,
            rx,
            dirty: Vec::new(),
        }
    }
}

/// Rend les couches d'une icône (fil de rendu).
pub fn render(res: &Resources, layers: &[Layer]) -> Option<RgbaImage> {
    let mut baker = crate::models::ModelBaker::new(res);
    let ms: Vec<_> = layers.iter().filter_map(|(m, t)| baker.item_model_from(m, t)).collect();
    if ms.is_empty() {
        return None;
    }
    let atlas = crate::atlas::Atlas::build(res, &baker.textures.names);
    crate::items::render_layers(res, &atlas, &ms, Some(SIZE))
}

impl Icons {
    /// Nouvelles ressources (chargement ou pack du serveur) : on repart de zéro.
    pub fn set_resources(&mut self, res: Arc<Resources>) {
        self.gen += 1;
        self.defs.clear();
        self.by_key.clear();
        self.slots.iter_mut().for_each(|s| *s = None);
        self.dirty.clear();
        let (jtx, jrx) = mpsc::channel::<(u64, String, Vec<Layer>)>();
        let (done, r) = (self.tx.clone(), res.clone());
        let spawned = std::thread::Builder::new().name("icones".into()).spawn(move || {
            while let Ok((gen, key, layers)) = jrx.recv() {
                let img = render(&r, &layers);
                if done.send((gen, key, img)).is_err() {
                    break;
                }
            }
        });
        self.jobs = spawned.ok().map(|_| jtx);
        self.res = Some(res);
    }

    fn def(&mut self, id: &str) -> Option<Arc<Value>> {
        if let Some(d) = self.defs.get(id) {
            return d.clone();
        }
        let (ns, p) = split_id(id);
        let d = self.res.as_ref()?.read_json(&format!("{ns}/items/{p}.json")).and_then(|v| v.get("model").cloned()).map(Arc::new);
        self.defs.insert(id.to_string(), d.clone());
        d
    }

    /// Sprite de l'icône propre à cette pile, ou None (pile ordinaire : icône pré-rendue
    /// `item:<id>` ; ou rendu en cours).
    pub fn sprite(&mut self, stack: &ItemStack, selected: bool, carried: bool) -> Option<String> {
        let patch = stack.component_patch();
        if patch.get::<ItemModel>().is_none() && patch.get::<CustomModelData>().is_none() && patch.get::<CustomData>().is_none() {
            return None;
        }
        let id = stack.get_component::<ItemModel>().map(|m| m.resource_location.to_string())?;
        let def = self.def(&id)?;
        let ctx = crate::itemdef::ctx(stack, selected, carried);
        let mut layers = Vec::new();
        crate::itemdef::resolve(&def, &ctx, &mut layers);
        if layers.is_empty() {
            return None;
        }
        let key = format!("{layers:?}");
        match self.by_key.get(&key) {
            Some(State::Ready(i)) => {
                let i = *i;
                if let Some(s) = &mut self.slots[i] {
                    s.2 = Instant::now();
                }
                Some(format!("dicon/{i}"))
            }
            Some(_) => None,
            None => {
                let ok = self.jobs.as_ref().is_some_and(|j| j.send((self.gen, key.clone(), layers)).is_ok());
                self.by_key.insert(key, if ok { State::Pending } else { State::Failed });
                None
            }
        }
    }

    /// Range les icônes rendues dans des emplacements libres (ou les moins récemment vus).
    pub fn poll(&mut self) {
        while let Ok((gen, key, img)) = self.rx.try_recv() {
            if gen != self.gen {
                continue;
            }
            let Some(img) = img else {
                log::warn!("icône impossible à rendre : {key}");
                self.by_key.insert(key, State::Failed);
                continue;
            };
            let i = match self.slots.iter().position(|s| s.is_none()) {
                Some(i) => i,
                None => {
                    let i = (0..SLOTS).min_by_key(|&i| self.slots[i].as_ref().map(|s| s.2)).unwrap_or(0);
                    if let Some((old, _, _)) = &self.slots[i] {
                        self.by_key.remove(old);
                    }
                    i
                }
            };
            self.slots[i] = Some((key.clone(), img, Instant::now()));
            self.by_key.insert(key, State::Ready(i));
            self.dirty.push(i);
        }
    }

    /// Recopie les icônes en attente dans l'atlas ; true si l'atlas a changé.
    pub fn blit(&mut self, atlas: &mut UiAtlas) -> bool {
        let mut changed = false;
        for i in std::mem::take(&mut self.dirty) {
            if let Some((_, img, _)) = &self.slots[i] {
                changed |= atlas.blit(&format!("dicon/{i}"), img);
            }
        }
        changed
    }
}
