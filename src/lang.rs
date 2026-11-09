//! Traductions du jeu (fr_fr) : noms d'objets et de blocs.
//! Le fichier de langue n'est pas dans client.jar : on le prend dans les assets Mojang (une fois, mis en cache).

use crate::assets::{Resources, MC_VERSION};
use anyhow::{anyhow, Result};
use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

pub const LANG: &str = "fr_fr";
static TABLE: OnceLock<HashMap<String, String>> = OnceLock::new();

/// Télécharge `lang/fr_fr.json` dans `data/lang/` s'il manque.
pub async fn ensure(data: &Path) -> Result<()> {
    let dir = data.join("lang");
    let file = dir.join(format!("{MC_VERSION}-{LANG}.json"));
    if file.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(&dir)?;
    let http = reqwest::Client::new();
    let manifest: serde_json::Value = http.get(crate::assets::MANIFEST).send().await?.json().await?;
    let url = manifest["versions"]
        .as_array()
        .and_then(|v| v.iter().find(|e| e["id"] == MC_VERSION))
        .and_then(|e| e["url"].as_str())
        .ok_or_else(|| anyhow!("version absente du manifeste"))?
        .to_string();
    let version: serde_json::Value = http.get(&url).send().await?.json().await?;
    let index_url = version["assetIndex"]["url"].as_str().ok_or_else(|| anyhow!("assetIndex absent"))?;
    let index: serde_json::Value = http.get(index_url).send().await?.json().await?;
    let hash = index["objects"][format!("minecraft/lang/{LANG}.json")]["hash"]
        .as_str()
        .ok_or_else(|| anyhow!("{LANG} absent de l'index"))?
        .to_string();
    let body = http
        .get(format!("https://resources.download.minecraft.net/{}/{hash}", &hash[..2]))
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    let tmp = file.with_extension("part");
    std::fs::write(&tmp, &body)?;
    std::fs::rename(&tmp, &file)?;
    Ok(())
}

/// Charge la table : fichier téléchargé, puis surcharges des resource packs.
pub fn load(data: &Path, res: &Resources) {
    let mut map: HashMap<String, String> = HashMap::new();
    let mut add = |v: serde_json::Value| {
        if let Some(o) = v.as_object() {
            for (k, v) in o {
                if let Some(s) = v.as_str() {
                    map.insert(k.clone(), s.to_string());
                }
            }
        }
    };
    if let Ok(b) = std::fs::read(data.join("lang").join(format!("{MC_VERSION}-{LANG}.json"))) {
        if let Ok(v) = serde_json::from_slice(&b) {
            add(v);
        }
    }
    if let Some(v) = res.read_json(&format!("minecraft/lang/{LANG}.json")) {
        add(v);
    }
    let _ = TABLE.set(map);
}

pub fn get(key: &str) -> Option<&'static str> {
    TABLE.get()?.get(key).map(|s| s.as_str())
}

/// Nom affiché d'un objet (`minecraft:oak_planks` → « Planches de chêne »).
pub fn item_name(id: &str) -> String {
    let (ns, path) = crate::assets::split_id(id);
    let ns = if ns.is_empty() { "minecraft" } else { ns };
    for kind in ["item", "block"] {
        if let Some(s) = get(&format!("{kind}.{ns}.{path}")) {
            return s.to_string();
        }
    }
    let t = path.replace('_', " ");
    let mut c = t.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}
