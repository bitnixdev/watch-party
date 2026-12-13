//! Per-connection delivery policy. The HTTP path refers to a server-issued
//! version, not a caller-supplied ceiling. No unfiltered file route exists.
#[cfg(test)]
mod tests;

use crate::{Service, ladder::VIDEO, room::DURATION};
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

#[derive(Serialize)]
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
    let (audio, audio_peak) = stats("audio");
    let header = "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-INDEPENDENT-SEGMENTS\n";
    let mut tracks = vec!["audio".to_string()];
    let avg = |bytes: u64| (bytes * 8000).div_ceil(DURATION);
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
    for (w, h, _) in VIDEO {
        let id = h.to_string();
        let (video, peak) = stats(&id);
        let bytes = audio + video;
        ceiling = ceiling.max(bytes);
        tracks.push(id.clone());
        master.push_str(&format!("#EXT-X-STREAM-INF:BANDWIDTH={},AVERAGE-BANDWIDTH={},RESOLUTION={w}x{h},FRAME-RATE=25.000,CODECS=\"avc1.4d4028,mp4a.40.2\",AUDIO=\"sound\"\n{id}/index.m3u8\n",audio_peak+peak,avg(bytes)));
        choices.push(Policy {
            id,
            bytes: ceiling,
            master: master.clone(),
            tracks: tracks.clone(),
        });
    }
    choices.push(Policy {
        id: "auto".into(),
        bytes: ceiling,
        master,
        tracks,
    });
    choices
});

#[derive(Clone)]
struct Subscription {
    version: u64,
    policy: &'static Policy,
    bytes: Arc<AtomicU64>,
}

#[derive(Default, Clone)]
pub struct Sessions(Arc<Mutex<HashMap<u64, Subscription>>>);

impl Sessions {
    pub fn select(&self, viewer: u64, id: &str, bytes: Arc<AtomicU64>) -> Option<String> {
        let policy = POLICIES.iter().find(|p| p.id == id)?;
        let mut sessions = self.0.lock().unwrap();
        let version = match sessions.get(&viewer) {
            Some(s) if s.policy.id == id => s.version,
            Some(s) => s.version + 1,
            None => 1,
        };
        sessions.insert(
            viewer,
            Subscription {
                version,
                policy,
                bytes,
            },
        );
        Some(format!("/hls/{viewer}/{version}/master.m3u8"))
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
    State(service): State<Service>,
    Path((viewer, version, path)): Path<(u64, u64, String)>,
    headers: HeaderMap,
) -> Response {
    let Some(session) = service.sessions.lookup(viewer, version) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some((data, mime)) = session.file(&path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    session.response(data, mime, &headers)
}

impl Subscription {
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
            return Some((Bytes::from_static(self.policy.master.as_bytes()), HLS));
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
