//! Sons : index d'assets Mojang (les .ogg sont téléchargés à la demande puis gardés en cache),
//! sounds.json (vanilla, surchargé par les packs), décodage Vorbis (lewton) et petit mixeur sur cpal.
//! Sans périphérique audio, tout est simplement muet.

use crate::assets::{Resources, MC_VERSION};
use anyhow::{anyhow, Result};
use glam::Vec3;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

const MAX_VOICES: usize = 32;

fn index_file(data: &Path) -> PathBuf {
    data.join("assets/indexes").join(format!("{MC_VERSION}.json"))
}

fn object_file(data: &Path, hash: &str) -> PathBuf {
    data.join("assets/objects").join(&hash[..2]).join(hash)
}

/// Télécharge l'index d'assets de la version (une fois).
pub async fn ensure_index(data: &Path) -> Result<()> {
    let file = index_file(data);
    if !file.exists() {
        download_index(data, &file).await?;
    }
    // sounds.json est un fichier de l'index, pas du jar.
    let index: serde_json::Value = serde_json::from_slice(&std::fs::read(&file)?)?;
    let hash = index["objects"]["minecraft/sounds.json"]["hash"].as_str().ok_or_else(|| anyhow!("sounds.json absent de l'index"))?;
    fetch_object(data, hash).await?;
    Ok(())
}

async fn download_index(data: &Path, file: &Path) -> Result<()> {
    let _ = data;
    std::fs::create_dir_all(file.parent().unwrap())?;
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
    let body = http.get(index_url).send().await?.error_for_status()?.bytes().await?;
    let tmp = file.with_extension("part");
    std::fs::write(&tmp, &body)?;
    std::fs::rename(&tmp, file)?;
    Ok(())
}

/// Fichier de l'index (cache disque, sinon téléchargement).
async fn fetch_object(data: &Path, hash: &str) -> Result<Vec<u8>> {
    let file = object_file(data, hash);
    if let Ok(b) = std::fs::read(&file) {
        return Ok(b);
    }
    let body = reqwest::get(format!("https://resources.download.minecraft.net/{}/{hash}", &hash[..2]))
        .await?
        .error_for_status()?
        .bytes()
        .await?
        .to_vec();
    std::fs::create_dir_all(file.parent().unwrap())?;
    let tmp = file.with_extension("part");
    std::fs::write(&tmp, &body)?;
    std::fs::rename(&tmp, &file)?;
    Ok(body)
}

/// Une entrée de sounds.json.
#[derive(Clone, Debug)]
struct Variant {
    /// « ns:chemin » d'un fichier, ou d'un autre événement si `event`.
    name: String,
    volume: f32,
    pitch: f32,
    range: f32,
    event: bool,
}

fn with_ns(name: &str, ns: &str) -> String {
    if name.contains(':') { name.to_string() } else { format!("{ns}:{name}") }
}

fn parse_defs(json: &serde_json::Value, ns: &str, out: &mut HashMap<String, Vec<Variant>>) {
    let Some(obj) = json.as_object() else { return };
    for (key, def) in obj {
        let mut list = Vec::new();
        for s in def["sounds"].as_array().into_iter().flatten() {
            let v = match s {
                serde_json::Value::String(n) => Variant { name: with_ns(n, ns), volume: 1.0, pitch: 1.0, range: 16.0, event: false },
                _ => Variant {
                    name: with_ns(s["name"].as_str().unwrap_or_default(), ns),
                    volume: s["volume"].as_f64().unwrap_or(1.0) as f32,
                    pitch: s["pitch"].as_f64().unwrap_or(1.0) as f32,
                    range: s["attenuation_distance"].as_f64().unwrap_or(16.0) as f32,
                    event: s["type"].as_str() == Some("event"),
                },
            };
            // Le poids devient des copies (borné), pour un tirage simple.
            let w = s["weight"].as_u64().unwrap_or(1).clamp(1, 10);
            for _ in 0..w {
                list.push(v.clone());
            }
        }
        let entry = out.entry(with_ns(key, ns)).or_default();
        if def["replace"].as_bool() == Some(true) {
            entry.clear();
        }
        entry.extend(list);
    }
}

/// Son décodé, mono.
struct Pcm {
    samples: Vec<f32>,
    rate: u32,
}

fn decode(bytes: Vec<u8>) -> Result<Pcm> {
    let mut r = lewton::inside_ogg::OggStreamReader::new(std::io::Cursor::new(bytes))?;
    let ch = r.ident_hdr.audio_channels.max(1) as usize;
    let rate = r.ident_hdr.audio_sample_rate;
    let mut samples = Vec::new();
    while let Some(p) = r.read_dec_packet_itl()? {
        for f in p.chunks(ch) {
            samples.push(f.iter().map(|&x| x as f32).sum::<f32>() / (ch as f32 * 32768.0));
        }
    }
    Ok(Pcm { samples, rate })
}

struct Voice {
    pcm: Arc<Pcm>,
    pos: f64,
    step: f64,
    gl: f32,
    gr: f32,
}

/// Une lecture demandée : gains déjà calculés.
#[derive(Clone, Copy)]
struct Play {
    gl: f32,
    gr: f32,
    pitch: f32,
    at: Instant,
}

enum Slot {
    Loading(Vec<Play>),
    Ready(Arc<Pcm>),
    Failed,
}

/// Flux de sortie : un thread garde le stream cpal (il n'est pas `Send` partout).
struct Output {
    voices: Arc<Mutex<Vec<Voice>>>,
    rate: u32,
}

impl Output {
    fn open() -> Option<Output> {
        let voices: Arc<Mutex<Vec<Voice>>> = Default::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let v = voices.clone();
        std::thread::Builder::new()
            .name("audio".into())
            .spawn(move || match start_stream(v) {
                Ok((stream, rate)) => {
                    let _ = tx.send(Some(rate));
                    loop {
                        std::thread::park();
                        let _ = &stream;
                    }
                }
                Err(e) => {
                    log::warn!("audio indisponible : {e:#}");
                    let _ = tx.send(None);
                }
            })
            .ok()?;
        let rate = rx.recv().ok().flatten()?;
        log::info!("audio : {rate} Hz");
        Some(Output { voices, rate })
    }

    fn push(&self, pcm: Arc<Pcm>, p: Play) {
        let step = p.pitch as f64 * pcm.rate as f64 / self.rate as f64;
        let mut v = self.voices.lock();
        if v.len() >= MAX_VOICES {
            v.remove(0);
        }
        v.push(Voice { pcm, pos: 0.0, step, gl: p.gl, gr: p.gr });
    }
}

fn start_stream(voices: Arc<Mutex<Vec<Voice>>>) -> Result<(cpal::Stream, u32)> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::SampleFormat;
    let device = cpal::default_host().default_output_device().ok_or_else(|| anyhow!("aucune sortie audio"))?;
    let config = device.default_output_config()?;
    let format = config.sample_format();
    let config: cpal::StreamConfig = config.into();
    let rate = config.sample_rate;
    let stream = match format {
        SampleFormat::F32 => build::<f32>(&device, &config, voices)?,
        SampleFormat::I16 => build::<i16>(&device, &config, voices)?,
        SampleFormat::U16 => build::<u16>(&device, &config, voices)?,
        SampleFormat::I32 => build::<i32>(&device, &config, voices)?,
        f => return Err(anyhow!("format audio non géré : {f:?}")),
    };
    stream.play()?;
    Ok((stream, rate))
}

fn build<T>(device: &cpal::Device, config: &cpal::StreamConfig, voices: Arc<Mutex<Vec<Voice>>>) -> Result<cpal::Stream>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    use cpal::traits::DeviceTrait;
    use cpal::Sample;
    let channels = config.channels as usize;
    let mut buf: Vec<[f32; 2]> = Vec::new();
    let stream = device.build_output_stream(
        config.clone(),
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            let frames = data.len() / channels.max(1);
            buf.clear();
            buf.resize(frames, [0.0; 2]);
            mix(&mut voices.lock(), &mut buf);
            for (frame, [l, r]) in data.chunks_mut(channels.max(1)).zip(buf.iter()) {
                let (l, r) = (soft_clip(*l), soft_clip(*r));
                for (i, s) in frame.iter_mut().enumerate() {
                    let v = match (channels, i) {
                        (1, _) => (l + r) * 0.5,
                        (_, 0) => l,
                        (_, 1) => r,
                        _ => 0.0,
                    };
                    *s = T::from_sample(v);
                }
            }
        },
        |e| log::warn!("flux audio : {e}"),
        None,
    )?;
    Ok(stream)
}

/// Limiteur doux : linéaire jusqu'à 0,8, puis compression vers 1 (évite la saturation quand les sons s'empilent).
fn soft_clip(x: f32) -> f32 {
    let a = x.abs();
    if a <= 0.8 { x } else { x.signum() * (0.8 + 0.2 * ((a - 0.8) / 0.2).tanh()) }
}

/// Additionne les voix (interpolation linéaire pour le changement de hauteur) et retire les finies.
fn mix(voices: &mut Vec<Voice>, out: &mut [[f32; 2]]) {
    voices.retain_mut(|v| {
        let s = &v.pcm.samples;
        for o in out.iter_mut() {
            let i = v.pos as usize;
            if i + 1 >= s.len() {
                return false;
            }
            let f = (v.pos - i as f64) as f32;
            let x = s[i] + (s[i + 1] - s[i]) * f;
            o[0] += x * v.gl;
            o[1] += x * v.gr;
            v.pos += v.step;
        }
        true
    });
}

pub struct Sounds {
    data: PathBuf,
    rt: tokio::runtime::Handle,
    out: Option<Arc<Output>>,
    res: Option<Arc<Resources>>,
    index: Arc<HashMap<String, String>>,
    defs: HashMap<String, Vec<Variant>>,
    cache: Arc<Mutex<HashMap<String, Slot>>>,
    rng: u64,
    /// Oreille : position et lacet (degrés) du joueur.
    pub listener: (Vec3, f32),
    pub master: f32,
}

impl Sounds {
    pub fn new(data: PathBuf, rt: tokio::runtime::Handle) -> Sounds {
        Sounds {
            data,
            rt,
            out: Output::open().map(Arc::new),
            res: None,
            index: Default::default(),
            defs: HashMap::new(),
            cache: Default::default(),
            rng: 0x9E37_79B9_7F4A_7C15,
            listener: (Vec3::ZERO, 0.0),
            master: 1.0,
        }
    }

    /// Après (re)chargement des ressources : index, sounds.json vanilla puis celui des packs.
    pub fn set_resources(&mut self, res: Arc<Resources>) {
        let index: HashMap<String, String> = std::fs::read(index_file(&self.data))
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .and_then(|j| {
                Some(j["objects"].as_object()?.iter().filter_map(|(k, v)| Some((k.clone(), v["hash"].as_str()?.to_string()))).collect())
            })
            .unwrap_or_default();
        let mut defs = HashMap::new();
        if let Some(b) = index.get("minecraft/sounds.json").and_then(|h| std::fs::read(object_file(&self.data, h)).ok()) {
            if let Ok(j) = serde_json::from_slice(&b) {
                parse_defs(&j, "minecraft", &mut defs);
            }
        }
        if let Some(j) = res.read_json("minecraft/sounds.json") {
            parse_defs(&j, "minecraft", &mut defs);
        }
        log::info!("{} sons connus, {} fichiers dans l'index", defs.len(), index.len());
        self.defs = defs;
        self.index = Arc::new(index);
        self.res = Some(res);
        self.cache.lock().clear();
    }

    fn rand(&mut self) -> u64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        self.rng
    }

    /// Joue l'événement `event` (« entity.pig.ambient », avec ou sans espace de noms) ;
    /// `pos` : None = sans position (interface).
    pub fn play(&mut self, event: &str, pos: Option<Vec3>, volume: f32, pitch: f32) {
        if self.out.is_none() || self.res.is_none() {
            return;
        }
        let mut key = with_ns(event, "minecraft");
        let mut v = None;
        for _ in 0..3 {
            let r = self.rand();
            let Some(list) = self.defs.get(&key).filter(|l| !l.is_empty()) else { break };
            let pick = list[(r % list.len() as u64) as usize].clone();
            if pick.event {
                key = pick.name.clone();
                continue;
            }
            v = Some(pick);
            break;
        }
        let Some(v) = v else { return };
        let vol = volume * v.volume;
        let pitch = (pitch * v.pitch).clamp(0.5, 2.0);
        let (mut gl, mut gr) = (vol.min(1.0) * self.master, vol.min(1.0) * self.master);
        if let Some(p) = pos {
            let (ear, yaw) = self.listener;
            let range = v.range * vol.max(1.0);
            let d = p.distance(ear);
            if d >= range {
                return;
            }
            let g = gl * (1.0 - d / range);
            let yaw = yaw.to_radians();
            let right = Vec3::new(-yaw.cos(), 0.0, -yaw.sin());
            let pan = if d > 0.01 { (p - ear).normalize().dot(right) * 0.7 } else { 0.0 };
            gl = g * (1.0 - pan.max(0.0));
            gr = g * (1.0 + pan.min(0.0));
        }
        let play = Play { gl, gr, pitch, at: Instant::now() };
        let out = self.out.clone().unwrap();
        let mut cache = self.cache.lock();
        match cache.get_mut(&v.name) {
            Some(Slot::Ready(pcm)) => out.push(pcm.clone(), play),
            Some(Slot::Loading(waiting)) => waiting.push(play),
            Some(Slot::Failed) => {}
            None => {
                cache.insert(v.name.clone(), Slot::Loading(vec![play]));
                drop(cache);
                self.load(v.name, out);
            }
        }
    }

    fn load(&self, name: String, out: Arc<Output>) {
        let (res, index, data, cache) = (self.res.clone().unwrap(), self.index.clone(), self.data.clone(), self.cache.clone());
        self.rt.spawn(async move {
            let (ns, path) = name.split_once(':').unwrap_or(("minecraft", &name));
            let file = format!("{ns}/sounds/{path}.ogg");
            let bytes = match res.read(&file) {
                Some(b) => Ok(b),
                None => match index.get(&file) {
                    Some(h) => fetch_object(&data, h).await,
                    None => Err(anyhow!("introuvable")),
                },
            };
            let pcm = match bytes {
                Ok(b) => tokio::task::spawn_blocking(move || decode(b)).await.map_err(|e| anyhow!("{e}")).and_then(|r| r),
                Err(e) => Err(e),
            };
            let mut cache = cache.lock();
            let waiting = match cache.remove(&name) {
                Some(Slot::Loading(w)) => w,
                _ => Vec::new(),
            };
            match pcm {
                Ok(pcm) => {
                    let pcm = Arc::new(pcm);
                    for p in waiting.into_iter().filter(|p| p.at.elapsed().as_secs_f32() < 1.5) {
                        out.push(pcm.clone(), p);
                    }
                    cache.insert(name, Slot::Ready(pcm));
                }
                Err(e) => {
                    log::warn!("son {file} : {e:#}");
                    cache.insert(name, Slot::Failed);
                }
            }
        });
    }
}

/// Famille de sons d'un bloc, devinée d'après son nom (le jeu la code en dur, pas dans les données).
pub fn block_group(name: &str) -> &'static str {
    let n = name.trim_start_matches("minecraft:");
    let has = |s: &str| n.contains(s);
    if has("glass") || n.ends_with("ice") || has("beacon") {
        "glass"
    } else if has("wool") || has("carpet") {
        "wool"
    } else if (has("sand") && !has("sandstone")) || has("concrete_powder") {
        "sand"
    } else if has("gravel") || n == "dirt" || has("coarse_dirt") || has("podzol") || has("farmland") || has("clay") || has("dirt_path") {
        "gravel"
    } else if has("grass") || has("leaves") || has("fern") || has("flower") || has("tulip") || has("dandelion") || has("poppy") || has("sapling") || has("hay") || has("vine") || has("kelp") || has("sugar_cane") || has("mycelium") {
        "grass"
    } else if has("snow") || has("powder_snow") {
        "snow"
    } else if has("copper") {
        "copper"
    } else if has("deepslate") {
        "deepslate"
    } else if has("netherrack") || has("nether_gold_ore") || has("nether_quartz_ore") {
        "netherrack"
    } else if has("iron_") || has("gold_block") || has("anvil") || has("hopper") || has("cauldron") || has("rail") || has("lantern") || has("chain") {
        "metal"
    } else if ["oak", "spruce", "birch", "jungle", "acacia", "mangrove", "cherry", "bamboo", "crimson", "warped", "planks", "log", "chest", "barrel", "crafting_table", "bookshelf", "note_block", "jukebox", "ladder", "lectern", "loom", "composter"]
        .iter()
        .any(|w| has(w))
    {
        "wood"
    } else {
        "stone"
    }
}
