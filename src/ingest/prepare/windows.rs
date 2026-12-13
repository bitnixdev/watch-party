//! Seekable, demand-driven HLS for long sources. The manifest is stable for
//! the life of a subscription. A cache miss costs one short input seek, not
//! an encode of everything from the beginning up to the requested position.
use super::{Asset, Result, Track};
use std::{
    collections::HashMap,
    fmt::Write,
    fs,
    path::PathBuf,
    sync::{
        Arc, LazyLock, Mutex, Weak,
        atomic::{AtomicU8, Ordering},
    },
};
use tokio::sync::{Mutex as AsyncMutex, Semaphore};

// Pick one encoder for the whole process. Switching encoders between
// windows would make later fragments incompatible with the cached init.
pub(super) static VAAPI: LazyLock<bool> = LazyLock::new(|| {
    if !super::sandbox::isolated()
        || std::env::var_os("WATCH_VAAPI_DRIVER").is_none()
        || std::env::var_os("WATCH_SOFTWARE_ONLY").is_some()
    {
        return false;
    }
    let Ok(mut probe) = super::sandbox::vaapi(None, None) else {
        return false;
    };
    probe.args([
        "-v",
        "error",
        "-vaapi_device",
        super::sandbox::RENDER,
        "-f",
        "lavfi",
        "-i",
        "color=s=256x144:r=60",
        "-vf",
        "format=nv12,hwupload,scale_vaapi=format=nv12",
        "-frames:v",
        "4",
        "-c:v",
        "h264_vaapi",
        "-low_power",
        "1",
        "-profile:v",
        "main",
        "-level",
        "4.2",
        "-bf",
        "0",
        "-b:v",
        "72k",
        "-maxrate",
        "72k",
        "-bufsize",
        "144k",
        "-f",
        "null",
        "-",
    ]);
    super::run_tool(&mut probe, 10).is_ok()
});

pub(super) static VIDEOTOOLBOX: LazyLock<bool> = LazyLock::new(|| {
    if !cfg!(target_os = "macos")
        || super::sandbox::isolated()
        || std::env::var_os("WATCH_SOFTWARE_ONLY").is_some()
    {
        return false;
    }
    let mut probe = std::process::Command::new("ffmpeg");
    probe.args([
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        "color=s=256x144:r=60",
        "-frames:v",
        "1",
        "-c:v",
        "h264_videotoolbox",
        "-allow_sw",
        "0",
        "-profile:v",
        "main",
        "-level",
        "4.2",
        "-bf",
        "0",
        "-f",
        "null",
        "-",
    ]);
    super::run_tool(&mut probe, 5).is_ok()
});

const SEGMENT_MS: u64 = 4000;
// Two 4s segments span exactly 375 AAC frames at 48kHz.
pub const WINDOW_MS: u64 = SEGMENT_MS * 2;

pub fn complete(asset: &Asset, name: &str) -> bool {
    if name == "preview" {
        asset.preview
    } else {
        asset.tracks.iter().any(|t| t.name == name)
    }
}

// Use actual stats for previously sealed full tracks. Until an entire track
// exists the rate budget is an estimate; include headroom for container overhead.
pub fn tracks(asset: &Asset) -> Vec<Track> {
    asset
        .plan()
        .into_iter()
        .map(|(name, width, height, rate)| {
            if let Some(track) = asset.tracks.iter().find(|t| t.name == name) {
                return track.clone();
            }
            let bps = u64::from(rate) * 1000;
            Track {
                name,
                width,
                height,
                bytes: (bps * asset.duration).div_ceil(8000),
                peak: bps * 5 / 4,
                codec: if height == 0 {
                    "mp4a.40.2"
                } else if *VAAPI {
                    "avc1.4d4c2a"
                } else if *VIDEOTOOLBOX {
                    "avc1.4d002a"
                } else {
                    "avc1.4d402a"
                }
                .into(),
            }
        })
        .collect()
}

// Do not advertise an empty tail beyond the last frame or AAC packet.
fn segments(duration: u64, audio: bool) -> u64 {
    duration
        .saturating_sub(if audio { 32 } else { 80 })
        .div_ceil(SEGMENT_MS)
}

fn playlist(duration: u64, audio: bool, fps: f64) -> Vec<u8> {
    let mut text = String::from(
        "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:4\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-MAP:URI=\"init.mp4\"\n",
    );
    let mut start = 0;
    let count = segments(duration, audio);
    for i in 0..count {
        // The AAC packet crossing the 4s boundary belongs to the first segment.
        let end = if i + 1 == count {
            duration * 1000
        } else if !audio && fps >= 12.5 {
            // Fractional frame rates put the first sample at or just after
            // the nominal boundary. Native HLS uses EXTINF to join ranges.
            let boundary = ((i + 1) * SEGMENT_MS) as f64 / 1000.;
            (((boundary * fps - 1e-7).ceil() / fps) * 1_000_000.).round() as u64
        } else {
            (i + 1) * SEGMENT_MS * 1000 + if audio && i % 2 == 0 { 10667 } else { 0 }
        };
        writeln!(
            text,
            "#EXTINF:{:.6},\n{i}.m4s",
            (end - start) as f64 / 1_000_000.
        )
        .unwrap();
        start = end;
    }
    text.push_str("#EXT-X-ENDLIST\n");
    text.into_bytes()
}

struct Window {
    dir: PathBuf,
    name: String,
    start: u64,
    file: String,
}

impl Window {
    fn new(asset: &Asset, name: &str, file: &str) -> Result<Self> {
        let number = |suffix: &str| -> Result<u64> {
            let n = file
                .strip_suffix(suffix)
                .ok_or("unexpected file")?
                .parse::<u64>()?;
            if file != format!("{n}{suffix}") {
                return Err("bad number".into());
            }
            Ok(n)
        };
        let (start, local) = if name == "preview" {
            let sheet = number(".jpg")?;
            if sheet >= asset.duration.div_ceil(80000) {
                return Err("unknown sheet".into());
            }
            (sheet * 80000, "0.jpg".to_owned())
        } else if file == "init.mp4" {
            (0, file.to_owned())
        } else {
            let segment = number(".m4s")?;
            if segment >= segments(asset.duration, name == "audio") {
                return Err("unknown segment".into());
            }
            if name == "audio" {
                (segment / 2 * WINDOW_MS, format!("{}.m4s", segment % 2))
            } else {
                (segment * SEGMENT_MS, "0.m4s".into())
            }
        };
        let dir = asset
            .folder(name)
            .with_extension(if *VAAPI && !matches!(name, "audio" | "preview") {
                "windows-ihd-v1"
            } else if *VIDEOTOOLBOX && !matches!(name, "audio" | "preview") {
                "windows-vt-v1"
            } else {
                "windows-v1"
            })
            .join(start.to_string());
        Ok(Self {
            dir,
            start,
            name: name.into(),
            file: local,
        })
    }

    fn generate(&self, asset: &Asset, progress: &Progress) -> Result<()> {
        if !super::space_for(0) {
            return Err("cache space reserve reached".into());
        }
        let tmp = tempfile::Builder::new()
            .prefix("prepare-")
            .tempdir_in(".watch-party/work")?;
        let dir = tmp.path();
        if self.name == "preview" {
            super::sprites(asset, dir, Some(self.start / 80000))?;
            if fs::metadata(dir.join("0.jpg"))?.len() == 0 {
                return Err("empty preview".into());
            }
        } else {
            let (_, w, h, rate) = asset
                .plan()
                .into_iter()
                .find(|v| v.0 == self.name)
                .ok_or("unknown track")?;
            let audio = self.name == "audio";
            let count = (segments(asset.duration, audio) - self.start / SEGMENT_MS).min(if audio {
                2
            } else {
                1
            });
            let remaining = asset.duration - self.start;
            let duration = if !audio && remaining <= SEGMENT_MS + 80 {
                remaining
            } else {
                remaining.min(count * SEGMENT_MS)
            };
            // Give AAC an entire preceding window to prime its encoder, then
            // discard the overlap. Otherwise each join would insert silence.
            let lead = if self.name == "audio" && self.start > 0 {
                WINDOW_MS
            } else {
                0
            };
            let seek = self.start - lead;
            super::encode(
                asset,
                dir,
                &self.name,
                (w, h, rate),
                seek,
                duration + lead,
                Some(progress),
            )?;
            super::seal(dir)?;
            super::inspect(dir, &self.name, w, h, duration + lead)?;
            let skip = lead / SEGMENT_MS;
            for i in 0..skip {
                fs::remove_file(dir.join(format!("{i}.m4s")))?;
            }
            for i in 0..count {
                let path = dir.join(format!("{}.m4s", skip + i));
                let mut data = fs::read(&path)?;
                rebase(&mut data, seek, self.start / SEGMENT_MS + i)?;
                fs::write(dir.join(format!("{i}.m4s")), data)?;
                if skip > 0 {
                    fs::remove_file(path)?;
                }
            }
            fs::remove_file(dir.join("inventory"))?;
            fs::remove_file(dir.join("index.m3u8"))?;
        }
        super::publish(tmp, &self.dir)
    }
}

// Walk only bounded boxes produced by the pinned single-track fMP4 muxer.
// FFmpeg starts tfdt at zero on each invocation; move both decode and index
// times to the shared timeline without touching samples or the init segment.
fn mp4_box<'a>(mut data: &'a mut [u8], kind: &[u8; 4]) -> Result<&'a mut [u8]> {
    while data.len() >= 8 {
        let size = u32::from_be_bytes(data[..4].try_into()?) as usize;
        if !(8..=data.len()).contains(&size) {
            break;
        }
        let (item, rest) = data.split_at_mut(size);
        if &item[4..8] == kind {
            return Ok(&mut item[8..]);
        }
        data = rest;
    }
    Err("missing fMP4 box".into())
}

// FFmpeg may sum rounded packet durations for EXTINF (e.g. 240 × 16 ms
// for 60 fps WebM). The fragment index uses actual timestamp differences.
pub(super) fn fragment_duration(data: &mut [u8]) -> Result<f64> {
    let sidx = mp4_box(data, b"sidx")?;
    if sidx.len() < 44 || sidx[0] != 1 || sidx[30..32] != [0, 1] {
        return Err("invalid fragment index".into());
    }
    let scale = u32::from_be_bytes(sidx[8..12].try_into()?);
    let ticks = u32::from_be_bytes(sidx[36..40].try_into()?);
    if scale == 0 || ticks == 0 {
        return Err("invalid fragment timing".into());
    }
    Ok(f64::from(ticks) / f64::from(scale))
}

fn rebase(data: &mut [u8], seek_ms: u64, index: u64) -> Result<()> {
    let sidx = mp4_box(data, b"sidx")?;
    if sidx.len() < 20 || sidx[0] != 1 {
        return Err("invalid sidx".into());
    }
    let scale = u32::from_be_bytes(sidx[8..12].try_into()?);
    let offset = seek_ms / 1000 * u64::from(scale);
    let time = u64::from_be_bytes(sidx[12..20].try_into()?)
        .checked_add(offset)
        .ok_or("timestamp overflow")?;
    sidx[12..20].copy_from_slice(&time.to_be_bytes());
    let moof = mp4_box(data, b"moof")?;
    let seq = mp4_box(moof, b"mfhd")?
        .get_mut(4..8)
        .ok_or("invalid mfhd")?;
    seq.copy_from_slice(&u32::try_from(index + 1)?.to_be_bytes());
    let tfdt = mp4_box(mp4_box(moof, b"traf")?, b"tfdt")?;
    if tfdt.len() != 12 || tfdt[0] != 1 {
        return Err("invalid tfdt".into());
    }
    // Without B-frames presentation and decode time are equal. sidx
    // includes the first frame's fractional delay after the input seek.
    tfdt[4..12].copy_from_slice(&time.to_be_bytes());
    Ok(())
}

const CHECKING: u8 = 254;
const QUEUED: u8 = 255;
pub(super) struct Progress(AtomicU8);

impl Progress {
    pub(super) fn observe(&self, data: &[u8], duration_ms: u64) {
        // The final record may be torn; ignore it until its newline arrives.
        if let Some(us) = data.rsplit(|&c| c == b'\n').skip(1).find_map(|line| {
            std::str::from_utf8(line.strip_prefix(b"out_time_us=")?)
                .ok()?
                .parse::<u64>()
                .ok()
        }) {
            self.0.fetch_max(
                (us / (duration_ms.max(1) * 10)).min(99) as u8,
                Ordering::Relaxed,
            );
        }
    }
    pub(super) fn finish(&self) {
        self.0.store(100, Ordering::Relaxed);
    }
}

struct Work {
    lock: Arc<AsyncMutex<()>>,
    progress: Progress,
}

// A subscription can only observe windows its authorized media requests
// actually touched. Weak references don't extend job or cache lifetimes.
#[derive(Default)]
pub struct Requests(Mutex<HashMap<(String, u64), Weak<Work>>>);
impl Requests {
    fn track(&self, window: &Window, work: &Arc<Work>) {
        let mut requests = self.0.lock().unwrap();
        requests.retain(|_, w| w.strong_count() != 0);
        requests.insert((window.name.clone(), window.start), Arc::downgrade(work));
    }
    pub fn at(&self, position: u64) -> Option<(String, Option<u8>)> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter_map(|((name, start), weak)| {
                let span = if name == "audio" {
                    WINDOW_MS
                } else {
                    SEGMENT_MS
                };
                if !(*start..*start + span).contains(&position) {
                    return None;
                }
                let value = weak.upgrade()?.progress.0.load(Ordering::Relaxed);
                (value != CHECKING).then(|| (name.clone(), (value != QUEUED).then_some(value)))
            })
            .min_by_key(|(name, _)| name == "audio")
    }
}

#[test]
fn seek_progress_is_scoped_to_the_requested_window() {
    let requests = Requests::default();
    let work = Arc::new(Work {
        lock: Arc::default(),
        progress: Progress(AtomicU8::new(QUEUED)),
    });
    requests.track(
        &Window {
            dir: PathBuf::new(),
            name: "240".into(),
            start: 92000,
            file: "0.m4s".into(),
        },
        &work,
    );
    assert_eq!(requests.at(95000), Some(("240".into(), None)));
    assert_eq!(requests.at(96000), None);
    assert_eq!(Requests::default().at(95000), None);
    work.progress.0.store(0, Ordering::Relaxed);
    work.progress.observe(
        b"out_time_us=N/A\nout_time_us=1500000\nout_time_us=300000",
        4000,
    );
    assert_eq!(requests.at(95000), Some(("240".into(), Some(37))));
    work.progress.observe(b"out_time_us=9000000\n", 4000);
    assert_eq!(requests.at(95000), Some(("240".into(), Some(99))));
    drop(work);
    assert_eq!(requests.at(95000), None);
}

type Locks = HashMap<PathBuf, Weak<Work>>;
static LOCKS: LazyLock<Mutex<Locks>> = LazyLock::new(Mutex::default);
static ENCODERS: Semaphore = Semaphore::const_new(2);

pub async fn read(
    asset: Arc<Asset>,
    name: &str,
    file: &str,
    requests: &Requests,
) -> Result<Option<Vec<u8>>> {
    if file == "index.m3u8" {
        return Ok(Some(playlist(asset.duration, name == "audio", asset.fps)));
    }
    if file == "index.vtt" {
        return super::preview_index(&asset).map(Some);
    }
    let Ok(window) = Window::new(&asset, name, file) else {
        return Ok(None);
    };
    let path = window.dir.join(&window.file);
    let work = {
        let mut locks = LOCKS.lock().unwrap();
        locks.retain(|_, weak| weak.strong_count() != 0);
        let entry = locks.entry(window.dir.clone()).or_default();
        entry.upgrade().unwrap_or_else(|| {
            let lock = Arc::new(Work {
                lock: Arc::new(AsyncMutex::new(())),
                progress: Progress(AtomicU8::new(CHECKING)),
            });
            *entry = Arc::downgrade(&lock);
            lock
        })
    };
    if file.ends_with(".m4s") {
        requests.track(&window, &work);
    }
    let guard = work.lock.clone().lock_owned().await;
    if let Ok(data) = tokio::fs::read(&path).await
        && !data.is_empty()
    {
        return Ok(Some(data));
    }
    work.progress.0.store(QUEUED, Ordering::Relaxed);
    let slot = ENCODERS.acquire().await?;
    tokio::task::spawn_blocking(move || {
        // Cancellation of an HTTP request must not release either lock while
        // FFmpeg is running or another viewer could publish the same window.
        let (_guard, _slot) = (guard, slot);
        work.progress.0.store(0, Ordering::Relaxed);
        if let Err(error) = window.generate(&asset, &work.progress) {
            eprintln!("HLS {} at {} ms: {error}", window.name, window.start);
            return Err(error);
        }
        Ok(Some(fs::read(path)?))
    })
    .await?
}
