mod prepare;
pub use prepare::{upload, windows};
mod sandbox;
pub use sandbox::init as configure_workers;
mod source;
pub use prepare::{fetch_metadata, init, thumbnail};

use crate::{ladder::VIDEO, room::Playback};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use source::Source;
pub use source::{Library, title};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};

fn hash(value: &[u8]) -> String {
    hex::encode(Sha256::digest(value))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Track {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    pub peak: u64,
    pub codec: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Asset {
    source: Source,
    pub title: String,
    pub digest: Option<String>,
    #[serde(skip)]
    prefix: Option<std::sync::Arc<tempfile::TempDir>>,
    #[serde(default)]
    missing_original: bool,
    // Preserve the original yt-dlp merge order on cache repair.
    #[serde(default)]
    audio_first: bool,
    pub duration: u64,
    #[serde(default)]
    pub fps: f64,
    width: u32,
    height: u32,
    #[serde(default)]
    still: bool,
    audio: bool,
    pub tracks: Vec<Track>,
    pub preview: bool,
    pub error: Option<String>,
    #[serde(default)]
    failures: u8,
}

impl Asset {
    fn new(source: Source, title: String) -> Self {
        Self {
            source,
            title,
            digest: None,
            prefix: None,
            missing_original: false,
            audio_first: false,
            duration: 0,
            fps: 0.,
            width: 0,
            height: 0,
            still: false,
            audio: false,
            tracks: vec![],
            preview: false,
            error: None,
            failures: 0,
        }
    }
    // Small clips cost less to prepare once. For longer sources, an HLS
    // request can produce any missing window without waiting for earlier ones.
    pub fn partial(&self) -> bool {
        self.prefix.is_some()
    }

    pub fn on_demand(&self) -> bool {
        if self.partial() {
            return true;
        }
        self.duration > windows::WINDOW_MS * 2 && self.digest.is_some() && !self.missing_original
    }

    pub fn audio_only(&self) -> bool {
        self.audio && self.height == 0
    }

    pub fn playable(&self) -> bool {
        self.on_demand()
            || self.tracks.iter().any(|t| t.name == "audio")
                && (self.audio_only() || self.tracks.iter().any(|t| t.height > 0))
    }
    // Preserve aspect ratio. A source smaller than 144p gets a native-size baseline.
    fn plan(&self) -> Vec<(String, u32, u32, u32)> {
        let mut plan = vec![("audio".into(), 0, 0, 48)];
        if self.audio_only() {
            return plan;
        }
        for (max_w, max_h, rate) in VIDEO {
            let scale = (max_w as f64 / self.width as f64)
                .min(max_h as f64 / self.height as f64)
                .min(1.);
            let w = ((self.width as f64 * scale).round() as u32 & !1).max(2);
            let h = ((self.height as f64 * scale).round() as u32 & !1).max(2);
            plan.push((max_h.to_string(), w, h, rate));
            if scale >= 1. {
                break;
            }
        }
        plan
    }

    fn next(&self) -> Option<Job> {
        if self.error.is_some() {
            return None;
        }
        if self.digest.is_none() || self.missing_original {
            return Some(Job::Acquire);
        }
        if self.on_demand() {
            return None;
        }
        let missing = self
            .plan()
            .into_iter()
            .find(|(name, ..)| !self.tracks.iter().any(|t| t.name == *name));
        if let Some((name, w, h, rate)) = missing {
            return Some(Job::Encode { name, w, h, rate });
        }
        (!self.audio_only() && !self.preview).then_some(Job::Preview)
    }

    pub fn folder(&self, name: &str) -> PathBuf {
        let recipe = if name == "preview" {
            "jpeg-160x90-5s-4x4-v1".to_string()
        } else {
            format!(
                "fmp4-source-fps-v2-{:?}",
                self.plan().into_iter().find(|v| v.0 == name)
            )
        };
        self.prefix
            .as_ref()
            .map_or_else(
                || PathBuf::from(".watch-party/artifacts").join(self.digest.as_deref().unwrap()),
                |dir| dir.path().to_owned(),
            )
            .join(hash(recipe.as_bytes()))
    }

    pub fn stage(&self) -> String {
        match self.next() {
            _ if self.error.is_some() => "Failed".to_string(),
            Some(Job::Acquire) => match self.source {
                Source::Youtube { .. } | Source::Remote { .. } => "Downloading video",
                Source::Local { .. } => "Reading video",
                Source::Upload => "Checking upload",
            }
            .into(),
            Some(Job::Check) => "Checking cache".into(),
            Some(Job::Encode { name, .. }) => {
                if name == "audio" {
                    "Preparing audio".into()
                } else {
                    format!("Preparing {name}p")
                }
            }
            Some(Job::Preview) => "Making previews".into(),
            None => "Ready".into(),
        }
    }

    pub fn progress(&self) -> Option<(usize, usize)> {
        (self.duration > 0 && !self.partial()).then(|| {
            (
                self.tracks.len() + usize::from(self.preview),
                self.plan().len() + usize::from(!self.audio_only()),
            )
        })
    }
}

enum Job {
    Check,
    Acquire,
    Encode {
        name: String,
        w: u32,
        h: u32,
        rate: u32,
    },
    Preview,
}

#[derive(Clone, Default)]
pub struct Catalog {
    pub library: Library,
    pub assets: BTreeMap<String, Asset>,
    pub dirty: BTreeSet<String>,
    pub checks: BTreeSet<String>,
}

#[derive(Deserialize)]
pub struct Metadata {
    pub title: String,
    pub duration: Option<f64>,
    pub uploader: Option<String>,
    pub extractor: Option<String>,
}

pub enum Lookup {
    Cached(Metadata),
    Fetch(String),
}

impl Catalog {
    // Do not create an asset, schedule preparation or mutate the queue here.
    pub fn lookup(&self, link: &str) -> Option<Lookup> {
        if !self.library.downloads {
            return None;
        }
        let (key, candidate) = self.library.resolve(link)?;
        let url = candidate.source.download_url()?;
        if let Some(asset) = self.assets.get(&key).filter(|a| a.digest.is_some()) {
            return Some(Lookup::Cached(Metadata {
                title: asset.title.clone(),
                duration: Some(asset.duration as f64 / 1000.0),
                uploader: None,
                extractor: None,
            }));
        }
        Some(Lookup::Fetch(url))
    }

    pub fn enqueue(&mut self, value: &str) -> Option<String> {
        let (key, asset) = self.library.resolve(value)?;
        self.register(&key, asset);
        Some(key)
    }

    pub fn register(&mut self, key: &str, asset: Asset) {
        // A fresh upload can repair a previously failed or missing original.
        if self
            .assets
            .get(key)
            .is_none_or(|old| asset.digest.is_some() && old.error.is_some())
        {
            self.assets.insert(key.into(), asset);
            self.dirty.insert(key.into());
        } else if self.assets[key].digest.is_some() {
            self.checks.insert(key.into());
        }
    }

    pub fn retry(&mut self, key: &str) -> Option<()> {
        let asset = self.assets.get_mut(key)?;
        asset.error.take()?;
        asset.failures = 0;
        self.dirty.insert(key.into());
        Some(())
    }

    pub fn reconcile(&mut self) {
        for (key, asset) in &mut self.assets {
            if asset.digest.is_some() {
                prepare::reconcile(asset);
                self.dirty.insert(key.clone());
            }
        }
    }
}

// The process-wide room lock is the worker lease. The persisted asset records
// completed steps, not a volatile "running" flag. After a crash the first missing
// artifact is requeued. Re-evaluate queue priority between bounded subprocesses.
#[derive(Default)]
pub struct Worker {
    running: Option<(String, mpsc::Receiver<Result<Asset, String>>)>,
    cooldown: BTreeMap<String, Instant>,
}
impl Worker {
    pub fn poll(&mut self, catalog: &mut Catalog, state: &Playback) {
        if let Some((key, rx)) = &self.running {
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => Err("Preparation stopped unexpectedly. Retry this entry.".into()),
            };
            let asset = catalog.assets.get_mut(key).unwrap();
            match result {
                Ok(updated) if updated.partial() => {
                    *asset = updated;
                    catalog.dirty.insert(key.clone());
                    return;
                }
                Ok(mut updated) => {
                    updated.failures = 0;
                    *asset = updated;
                    self.cooldown.remove(key);
                }
                Err(message) => {
                    if asset.partial() {
                        // Only a first acquisition can publish a prefix.
                        *asset = Asset::new(asset.source.clone(), asset.title.clone());
                    }
                    asset.failures += 1;
                    if asset.failures < 3 {
                        self.cooldown.insert(
                            key.clone(),
                            Instant::now() + Duration::from_secs(1 << asset.failures),
                        );
                    } else {
                        asset.error = Some(message);
                    }
                }
            }
            catalog.dirty.insert(key.clone());
            self.running = None;
        }
        let start = state
            .queue
            .iter()
            .position(|id| Some(*id) == state.entry)
            .unwrap_or(0);
        let keys = state.queue[start..]
            .iter()
            .chain(&state.queue[..start])
            .filter_map(|id| state.sources.get(id));
        let next = keys
            .filter_map(|key| {
                if self
                    .cooldown
                    .get(key)
                    .is_some_and(|when| *when > Instant::now())
                {
                    return None;
                }
                let asset = catalog.assets.get(key)?;
                let job = if catalog.checks.contains(key)
                    && asset.digest.is_some()
                    && asset.error.is_none()
                {
                    Job::Check
                } else {
                    asset.next()?
                };
                let priority = if !asset.playable() {
                    0
                } else if matches!(job, Job::Preview) {
                    2
                } else {
                    1
                };
                Some((priority, key, asset, job))
            })
            .min_by_key(|v| v.0);
        let Some((_, key, asset, job)) = next else {
            return;
        };
        catalog.checks.remove(key);
        let library = catalog.library.clone();
        let progressive = asset.digest.is_none() && asset.failures == 0;
        let asset = asset.clone();
        let (tx, rx) = mpsc::channel();
        self.running = Some((key.clone(), rx));
        std::thread::spawn(move || {
            let result = prepare::run(asset, job, &library, progressive.then_some(&tx));
            let _ = tx.send(result);
        });
    }
}
