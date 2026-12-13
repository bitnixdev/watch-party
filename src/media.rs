//! Per-connection delivery policy. The HTTP path refers to a server-issued
//! version, not a caller-supplied ceiling. No unfiltered file route exists.
#[cfg(test)]
mod tests;

use crate::{
    Service,
    ingest::{Asset, Track, windows},
    ladder::VIDEO,
    room::DURATION,
};
use axum::{
    body::{Body, Bytes},
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use http_body_util::BodyExt;
use include_dir::{Dir, include_dir};
use serde::Serialize;
use std::{
    collections::HashMap,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

static FIXTURE: Dir<'_> = include_dir!("$OUT_DIR/fixture");

#[derive(Serialize, Clone)]
pub struct Policy {
    id: String,
    bytes: u64,
    #[serde(skip)]
    master: String,
    #[serde(skip)]
    tracks: Vec<String>,
}

fn stats(name: &str) -> (u64, u64) {
    let dir = FIXTURE.get_dir(name).unwrap();
    let mut total = 0;
    let mut peak = 0;
    for f in dir.files() {
        let len = f.contents().len() as u64;
        match f.path().extension().unwrap().to_str().unwrap() {
            "mp4" => total += len,
            "m4s" => {
                total += len;
                // Four-second segments. Round up to allow for AAC frame boundaries.
                peak = peak.max((len * 8 * 100).div_ceil(398));
            }
            _ => {}
        }
    }
    (total, peak)
}

pub static POLICIES: LazyLock<Vec<Policy>> = LazyLock::new(|| {
    let mut tracks = vec![];
    for (w, h, _) in VIDEO.into_iter().chain([(0, 0, 0)]) {
        let name = if h == 0 {
            "audio".to_string()
        } else {
            h.to_string()
        };
        let (bytes, peak) = stats(&name);
        tracks.push(Track {
            name,
            width: w,
            height: h,
            bytes,
            peak,
            codec: "avc1.4d4028".into(),
        });
    }
    policies(&tracks, DURATION)
});

fn asset_policies(asset: &Asset) -> Vec<Policy> {
    if asset.on_demand() {
        policies(&windows::tracks(asset), asset.duration)
    } else {
        policies(&asset.tracks, asset.duration)
    }
}

fn policies(available: &[Track], duration: u64) -> Vec<Policy> {
    let Some(sound) = available.iter().find(|t| t.name == "audio") else {
        return vec![];
    };
    let (audio, audio_peak) = (sound.bytes, sound.peak);
    let header = "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-INDEPENDENT-SEGMENTS\n";
    let mut tracks = vec!["audio".to_string()];
    let avg = |bytes: u64| (bytes * 8000).div_ceil(duration);
    let mut choices = vec![Policy {
        id: "audio".into(),
        bytes: audio,
        tracks: tracks.clone(),
        master: format!(
            "{header}#EXT-X-STREAM-INF:BANDWIDTH={audio_peak},AVERAGE-BANDWIDTH={},CODECS=\"mp4a.40.2\"\naudio/index.m3u8\n",
            avg(audio)
        ),
    }];
    let mut master = format!(
        "{header}#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"sound\",NAME=\"Original\",DEFAULT=YES,AUTOSELECT=YES,URI=\"audio/index.m3u8\"\n"
    );
    let mut ceiling = audio;
    for (_, cap, _) in VIDEO {
        let id = cap.to_string();
        if let Some(track) = available.iter().find(|t| t.name == id) {
            let bytes = audio + track.bytes;
            ceiling = ceiling.max(bytes);
            tracks.push(id.clone());
            master.push_str(&format!("#EXT-X-STREAM-INF:BANDWIDTH={},AVERAGE-BANDWIDTH={},RESOLUTION={}x{},CODECS=\"{},mp4a.40.2\",AUDIO=\"sound\"\n{id}/index.m3u8\n",audio_peak+track.peak,avg(bytes),track.width,track.height,track.codec));
        }
        if tracks.len() == 1 {
            continue;
        }
        choices.push(Policy {
            id,
            bytes: ceiling,
            master: master.clone(),
            tracks: tracks.clone(),
        });
    }
    if tracks.len() == 1 {
        return choices;
    }
    choices.push(Policy {
        id: "auto".into(),
        bytes: ceiling,
        master,
        tracks,
    });
    choices
}

#[derive(Clone)]
struct Subscription {
    owner: crate::access::Session,
    version: u64,
    policy: Policy,
    asset: Option<Arc<Asset>>,
    bytes: Arc<AtomicU64>,
    requests: Arc<windows::Requests>,
}

#[derive(Default, Clone)]
pub struct Sessions(Arc<Mutex<HashMap<u64, Subscription>>>, Arc<Mutex<Current>>);

#[derive(Default)]
struct Current {
    entry: Option<u64>,
    asset: Option<Arc<Asset>>,
}

impl Sessions {
    pub fn publish(&self, entry: Option<u64>, asset: Option<&Asset>) -> Vec<Policy> {
        *self.1.lock().unwrap() = Current {
            entry,
            asset: asset.cloned().map(Arc::new),
        };
        asset.map_or_else(|| POLICIES.clone(), asset_policies)
    }

    pub fn select(
        &self,
        viewer: u64,
        owner: crate::access::Session,
        entry: Option<u64>,
        id: &str,
        bytes: Arc<AtomicU64>,
    ) -> Option<String> {
        let current = self.1.lock().unwrap();
        if entry != current.entry {
            return None;
        }
        let asset = current.asset.clone();
        let policy = match asset.as_ref() {
            Some(a) if a.playable() => asset_policies(a).into_iter().find(|p| p.id == id)?,
            Some(_) => return None,
            None => POLICIES.iter().find(|p| p.id == id)?.clone(),
        };
        let mut sessions = self.0.lock().unwrap();
        let version = match sessions.get(&viewer) {
            Some(s)
                if s.policy.id == id
                    && s.policy.master == policy.master
                    && s.asset.as_ref().map(|a| &a.digest) == asset.as_ref().map(|a| &a.digest) =>
            {
                s.version
            }
            Some(s) => s.version + 1,
            None => 1,
        };
        sessions.insert(
            viewer,
            Subscription {
                owner,
                version,
                policy,
                asset,
                bytes,
                requests: Arc::default(),
            },
        );
        Some(format!("/hls/{viewer}/{version}/master.m3u8"))
    }

    pub fn progress(&self, viewer: u64, position: u64) -> Option<(String, Option<u8>)> {
        self.0.lock().unwrap().get(&viewer)?.requests.at(position)
    }

    pub fn remove(&self, viewer: u64) {
        self.0.lock().unwrap().remove(&viewer);
    }

    fn lookup(&self, viewer: u64, version: u64) -> Option<Subscription> {
        self.0
            .lock()
            .unwrap()
            .get(&viewer)
            .filter(|s| s.version == version)
            .cloned()
    }
}

pub async fn serve(
    axum::Extension(identity): axum::Extension<crate::access::Session>,
    State(service): State<Service>,
    Path((viewer, version, path)): Path<(u64, u64, String)>,
    headers: HeaderMap,
) -> Response {
    let Some(session) = service.sessions.lookup(viewer, version) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if session.owner != identity {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Ok(slot) = service.transfers.clone().try_acquire_owned() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let content = if session.asset.is_some() && path != "master.m3u8" {
        session.disk(&path, &service, viewer).await
    } else {
        session.file(&path).ok_or(StatusCode::NOT_FOUND)
    };
    let (data, mime) = match content {
        Ok(content) => content,
        Err(status) => return status.into_response(),
    };
    session.response(data, mime, &headers).map(|body| {
        Body::new(body.map_frame(move |frame| {
            let _ = &slot;
            frame
        }))
    })
}

impl Subscription {
    async fn disk(
        &self,
        path: &str,
        service: &Service,
        viewer: u64,
    ) -> Result<(Bytes, &'static str), StatusCode> {
        let asset = self.asset.as_ref().ok_or(StatusCode::NOT_FOUND)?;
        let (track, file) = path.split_once('/').ok_or(StatusCode::NOT_FOUND)?;
        let numbered = |ext: &str| {
            file.strip_suffix(ext)
                .is_some_and(|n| n.parse::<u32>().is_ok())
        };
        let mime = if track == "preview" && self.policy.id != "audio" {
            if file == "index.vtt" {
                "text/vtt"
            } else if numbered(".jpg") {
                "image/jpeg"
            } else {
                return Err(StatusCode::NOT_FOUND);
            }
        } else if self.policy.tracks.iter().any(|t| t == track) {
            if file == "index.m3u8" {
                "application/vnd.apple.mpegurl"
            } else if file == "init.mp4" || numbered(".m4s") {
                if track == "audio" {
                    "audio/mp4"
                } else {
                    "video/mp4"
                }
            } else {
                return Err(StatusCode::NOT_FOUND);
            }
        } else {
            return Err(StatusCode::NOT_FOUND);
        };
        // Check the subscription's track allowlist before spending any CPU.
        if asset.on_demand() && !windows::complete(asset, track) {
            let data = windows::read(asset.clone(), track, file, &self.requests)
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
                .ok_or(StatusCode::NOT_FOUND)?;
            return Ok((Bytes::from(data), mime));
        }
        let bytes = match tokio::fs::read(asset.folder(track).join(file)).await {
            Ok(data) if !data.is_empty() => data,
            _ => {
                let _ = service.events.try_send(crate::Event {
                    viewer,
                    input: crate::Input::Recheck(
                        asset.digest.clone().ok_or(StatusCode::NOT_FOUND)?,
                    ),
                    reply: None,
                });
                return Err(StatusCode::NOT_FOUND);
            }
        };
        Ok((Bytes::from(bytes), mime))
    }

    fn response(self, data: Bytes, mime: &str, headers: &HeaderMap) -> Response {
        let mut response = range(data, headers);
        response
            .headers_mut()
            .insert(header::CONTENT_TYPE, mime.parse().unwrap());
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, "private, no-store".parse().unwrap());
        response.map(|body| {
            Body::new(body.map_frame(move |frame| {
                if let Some(chunk) = frame.data_ref() {
                    self.bytes.fetch_add(chunk.len() as u64, Ordering::Relaxed);
                }
                frame
            }))
        })
    }

    fn file(&self, path: &str) -> Option<(Bytes, &'static str)> {
        const HLS: &str = "application/vnd.apple.mpegurl";
        if path == "master.m3u8" {
            return Some((Bytes::copy_from_slice(self.policy.master.as_bytes()), HLS));
        }
        let (track, name) = path.split_once('/')?;
        if name.contains('/') || !self.policy.tracks.iter().any(|t| t == track) {
            return None;
        }
        let file = FIXTURE.get_file(path)?;
        let mime = if name == "index.m3u8" {
            HLS
        } else if track == "audio" {
            "audio/mp4"
        } else {
            "video/mp4"
        };
        Some((Bytes::from_static(file.contents()), mime))
    }
}

fn range(data: Bytes, headers: &HeaderMap) -> Response {
    let len = data.len();
    let builder = Response::builder().header(header::ACCEPT_RANGES, "bytes");
    let Some(value) = headers.get(header::RANGE) else {
        return builder.body(Body::from(data)).unwrap();
    };
    let ranges = value
        .to_str()
        .ok()
        .and_then(|s| http_range_header::parse_range_header(s).ok())
        .and_then(|r| r.validate(len as u64).ok());
    let Some([r]) = ranges.as_deref() else {
        return builder
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::CONTENT_RANGE, format!("bytes */{len}"))
            .body(Body::empty())
            .unwrap();
    };
    builder
        .status(StatusCode::PARTIAL_CONTENT)
        .header(
            header::CONTENT_RANGE,
            format!("bytes {}-{}/{len}", r.start(), r.end()),
        )
        .body(Body::from(
            data.slice(*r.start() as usize..=*r.end() as usize),
        ))
        .unwrap()
}
