//! Téléchargement du client.jar officiel et lecture des ressources
//! (client.jar + resource packs du joueur, par ordre de priorité).

use anyhow::{anyhow, Context, Result};
use parking_lot::Mutex;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

pub const MC_VERSION: &str = "26.2";
pub const MANIFEST: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";

/// Télécharge le client.jar de la version visée s'il manque ou s'il est abîmé.
pub async fn ensure_client_jar(data: &Path, progress: impl Fn(String)) -> Result<PathBuf> {
    let dir = data.join("versions");
    std::fs::create_dir_all(&dir)?;
    let jar = dir.join(format!("{MC_VERSION}.jar"));
    let sha_file = dir.join(format!("{MC_VERSION}.sha1"));
    if jar.exists() && sha_file.exists() {
        return Ok(jar);
    }
    let http = reqwest::Client::new();
    progress("Lecture du manifeste Mojang…".into());
    let manifest: serde_json::Value = http.get(MANIFEST).send().await?.json().await?;
    let url = manifest["versions"]
        .as_array()
        .and_then(|v| v.iter().find(|e| e["id"] == MC_VERSION))
        .and_then(|e| e["url"].as_str())
        .ok_or_else(|| anyhow!("version {MC_VERSION} absente du manifeste"))?
        .to_string();
    let version: serde_json::Value = http.get(&url).send().await?.json().await?;
    let client = &version["downloads"]["client"];
    let jar_url = client["url"].as_str().ok_or_else(|| anyhow!("url du client absente"))?;
    let sha = client["sha1"].as_str().unwrap_or_default().to_string();
    let total = client["size"].as_u64().unwrap_or(0);

    let mut resp = http.get(jar_url).send().await?.error_for_status()?;
    let mut buf = Vec::with_capacity(total as usize);
    let mut last = 0;
    while let Some(chunk) = resp.chunk().await? {
        buf.extend_from_slice(&chunk);
        let pct = if total > 0 { buf.len() as u64 * 100 / total } else { 0 };
        if pct != last {
            last = pct;
            progress(format!("Téléchargement du jeu {MC_VERSION} : {pct} %"));
        }
    }
    let got = sha1_smol::Sha1::from(&buf).digest().to_string();
    if !sha.is_empty() && got != sha {
        return Err(anyhow!("client.jar corrompu (sha1 {got} au lieu de {sha})"));
    }
    let tmp = jar.with_extension("part");
    std::fs::write(&tmp, &buf)?;
    std::fs::rename(&tmp, &jar)?;
    std::fs::write(&sha_file, got)?;
    Ok(jar)
}

/// Une archive de ressources (resource pack ou client.jar).
struct Pack {
    name: String,
    zip: Mutex<zip::ZipArchive<File>>,
    /// Racines à consulter, de la plus prioritaire à la moins prioritaire : overlays actifs
    /// de `pack.mcmeta` (le dernier listé gagne), puis la racine du pack (avec son éventuel
    /// sous-dossier).
    roots: Vec<String>,
}

/// Format de resource pack du client 26.2 (version.json : resource_major 88).
pub const PACK_FORMAT: i64 = 88;

/// Une borne de format : `46`, `[88, 0]` ou `{"min_inclusive": 88, ...}` (ancienne forme) → major.
fn format_major(v: &serde_json::Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_array()?.first()?.as_i64())
}

/// Dossiers d'overlay actifs pour notre format, dans l'ordre du fichier.
fn active_overlays(meta: &serde_json::Value) -> Vec<String> {
    let Some(entries) = meta.pointer("/overlays/entries").and_then(|e| e.as_array()) else { return Vec::new() };
    entries
        .iter()
        .filter_map(|e| {
            let dir = e.get("directory")?.as_str()?;
            let (min, max) = match (e.get("min_format").and_then(format_major), e.get("max_format").and_then(format_major)) {
                (Some(a), Some(b)) => (a, b),
                _ => match e.get("formats")? {
                    serde_json::Value::Array(a) if a.len() == 2 => (a[0].as_i64()?, a[1].as_i64()?),
                    serde_json::Value::Object(o) => (o.get("min_inclusive")?.as_i64()?, o.get("max_inclusive")?.as_i64()?),
                    v => (v.as_i64()?, v.as_i64()?),
                },
            };
            (min..=max).contains(&PACK_FORMAT).then(|| dir.to_string())
        })
        .collect()
}

/// Accès aux fichiers `assets/...` en respectant la priorité des packs.
pub struct Resources {
    packs: Vec<Pack>,
}

impl Resources {
    /// `packs_dir` : dossier des resource packs (.zip). Ordre : nom inverse,
    /// le pack au nom le plus « grand » gagne ; client.jar en dernier recours.
    /// `server` : packs envoyés par le serveur, du moins au plus prioritaire ; ils passent devant tout.
    pub fn open(client_jar: &Path, packs_dir: &Path, server: &[PathBuf]) -> Result<Self> {
        let mut packs = Vec::new();
        for z in server.iter().rev() {
            match Self::open_pack(z) {
                Ok(p) => {
                    log::info!("pack du serveur chargé : {}", p.name);
                    packs.push(p)
                }
                Err(e) => log::warn!("pack du serveur ignoré {}: {e:#}", z.display()),
            }
        }
        if let Ok(rd) = std::fs::read_dir(packs_dir) {
            let mut zips: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")))
                .collect();
            zips.sort();
            zips.reverse();
            for z in zips {
                match Self::open_pack(&z) {
                    Ok(p) => {
                        log::info!("resource pack chargé : {}", p.name);
                        packs.push(p)
                    }
                    Err(e) => log::warn!("pack ignoré {}: {e:#}", z.display()),
                }
            }
        }
        packs.push(Self::open_pack(client_jar).context("ouverture du client.jar")?);
        Ok(Self { packs })
    }

    fn open_pack(path: &Path) -> Result<Pack> {
        let mut zip = zip::ZipArchive::new(File::open(path)?)?;
        let mut prefix = String::new();
        if zip.by_name("assets/minecraft/").is_err() && zip.by_name("pack.mcmeta").is_err() {
            // pack zippé avec un dossier racine
            let names: Vec<String> = zip.file_names().map(|s| s.to_string()).collect();
            if let Some(n) = names.iter().find(|n| n.ends_with("pack.mcmeta")) {
                prefix = n.trim_end_matches("pack.mcmeta").to_string();
            }
        }
        let meta: serde_json::Value = match zip.by_name(&format!("{prefix}pack.mcmeta")) {
            Ok(mut f) => {
                let mut v = Vec::new();
                let _ = f.read_to_end(&mut v);
                serde_json::from_slice(&v).unwrap_or_default()
            }
            Err(_) => serde_json::Value::Null,
        };
        let overlays = active_overlays(&meta);
        if !overlays.is_empty() {
            log::info!("{} : overlays actifs {:?}", path.display(), overlays);
        }
        let mut roots: Vec<String> = overlays.iter().rev().map(|d| format!("{prefix}{d}/")).collect();
        roots.push(prefix);
        Ok(Pack {
            name: path.file_name().unwrap_or_default().to_string_lossy().into(),
            zip: Mutex::new(zip),
            roots,
        })
    }

    /// Lit `assets/<path>` depuis le pack le plus prioritaire qui l'a.
    pub fn read(&self, path: &str) -> Option<Vec<u8>> {
        for p in &self.packs {
            let mut z = p.zip.lock();
            for root in &p.roots {
                if let Ok(mut f) = z.by_name(&format!("{root}assets/{path}")) {
                    let mut v = Vec::with_capacity(f.size() as usize);
                    if f.read_to_end(&mut v).is_ok() {
                        return Some(v);
                    }
                }
            }
        }
        None
    }

    /// Lit `assets/<path>` dans chaque pack qui l'a, du moins au plus prioritaire
    /// (pour les fichiers qui se cumulent entre packs, comme les polices).
    pub fn read_all(&self, path: &str) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        for p in self.packs.iter().rev() {
            let mut z = p.zip.lock();
            for root in &p.roots {
                if let Ok(mut f) = z.by_name(&format!("{root}assets/{path}")) {
                    let mut v = Vec::with_capacity(f.size() as usize);
                    if f.read_to_end(&mut v).is_ok() {
                        out.push(v);
                        break;
                    }
                }
            }
        }
        out
    }

    pub fn read_json(&self, path: &str) -> Option<serde_json::Value> {
        serde_json::from_slice(&self.read(path)?).ok()
    }

    /// Lit une image PNG en RGBA8.
    pub fn read_png(&self, path: &str) -> Option<image::RgbaImage> {
        let bytes = self.read(path)?;
        image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
            .ok()
            .map(|i| i.to_rgba8())
    }
}

/// "minecraft:block/stone" ou "block/stone" -> ("minecraft", "block/stone")
pub fn split_id(id: &str) -> (&str, &str) {
    match id.split_once(':') {
        Some((ns, p)) => (ns, p),
        None => ("minecraft", id),
    }
}
