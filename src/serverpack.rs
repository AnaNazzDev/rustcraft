//! Resource packs envoyés par le serveur : téléchargement (avec cache), contrôle SHA-1.
//! L'application se fait dans `game.rs` en rechargeant toutes les ressources.

use anyhow::{anyhow, Result};
use std::path::{Path, PathBuf};

/// Taille maximale acceptée (les gros packs ItemsAdder dépassent souvent 100 Mo).
const MAX_SIZE: u64 = 1024 * 1024 * 1024;

/// Demande reçue du serveur.
#[derive(Clone, Debug)]
pub struct PackRequest {
    pub id: String,
    pub url: String,
    pub hash: String,
    /// Pseudo et UUID (sans tirets) du joueur, envoyés en en-têtes comme le jeu officiel.
    pub user: String,
    pub uuid: String,
}

fn cache_name(req: &PackRequest) -> String {
    let h = req.hash.trim().to_ascii_lowercase();
    if h.len() == 40 && h.chars().all(|c| c.is_ascii_hexdigit()) {
        h
    } else {
        format!("url-{}", sha1_smol::Sha1::from(req.url.as_bytes()).digest())
    }
}

/// Télécharge le pack (ou le reprend du cache) ; renvoie le chemin du zip.
pub async fn fetch(data: &Path, req: &PackRequest, progress: impl Fn(String)) -> Result<PathBuf> {
    let dir = data.join("server-packs");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{}.zip", cache_name(req)));
    if path.exists() {
        log::info!("pack serveur en cache : {}", path.display());
        return Ok(path);
    }
    // Mêmes en-têtes que DownloadedPackSource.createDownloadHeaders() du client 26.2.
    let http = reqwest::Client::builder().user_agent("Minecraft Java/26.2").build()?;
    let resp = http
        .get(&req.url)
        .header("X-Minecraft-Username", &req.user)
        .header("X-Minecraft-UUID", &req.uuid)
        .header("X-Minecraft-Version", "26.2")
        .header("X-Minecraft-Version-ID", "26.2")
        .header("X-Minecraft-Pack-Format", "88")
        .send()
        .await
        .map_err(|e| anyhow!("téléchargement impossible : {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        let body: String = body.chars().take(120).collect();
        return Err(anyhow!("le serveur du pack répond HTTP {status} {}", body.trim()));
    }
    let mut resp = resp;
    let total = resp.content_length().unwrap_or(0);
    if total > MAX_SIZE {
        return Err(anyhow!("pack trop gros ({} Mo)", total / 1_000_000));
    }
    let mut buf = Vec::with_capacity(total as usize);
    let mut last = u64::MAX;
    while let Some(chunk) = resp.chunk().await? {
        buf.extend_from_slice(&chunk);
        if buf.len() as u64 > MAX_SIZE {
            return Err(anyhow!("pack trop gros"));
        }
        let step = if total > 0 { buf.len() as u64 * 100 / total } else { buf.len() as u64 / 1_000_000 };
        if step != last {
            last = step;
            progress(if total > 0 { format!("Pack du serveur : {step} %") } else { format!("Pack du serveur : {step} Mo") });
        }
    }
    let got = sha1_smol::Sha1::from(&buf).digest().to_string();
    let want = req.hash.trim().to_ascii_lowercase();
    if want.len() == 40 && got != want {
        // Le jeu officiel refuse ; beaucoup de serveurs ont pourtant un hash périmé : on prévient et on garde.
        log::warn!("pack serveur : SHA-1 {got} au lieu de {want}");
    }
    zip::ZipArchive::new(std::io::Cursor::new(&buf)).map_err(|e| anyhow!("ce n'est pas un zip valide : {e}"))?;
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, &buf)?;
    std::fs::rename(&tmp, &path)?;
    // Cache borné : on garde les 5 packs les plus récents.
    if let Ok(rd) = std::fs::read_dir(&dir) {
        let mut files: Vec<(std::time::SystemTime, PathBuf)> =
            rd.flatten().filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
        files.sort();
        files.reverse();
        for (_, p) in files.into_iter().skip(5) {
            let _ = std::fs::remove_file(p);
        }
    }
    Ok(path)
}
