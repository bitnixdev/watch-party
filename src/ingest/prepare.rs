mod photo;
mod prefix;
mod thumbnail;
pub mod upload;
pub use thumbnail::thumbnail;
pub mod windows;

use super::{Asset, Job, Library, Source, Track, sandbox, source};
use crate::store::Result;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::fs::{FileExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use tempfile::TempDir;
use wait_timeout::ChildExt;

const ROOT: &str = ".watch-party";
const FORMATS: &str =
    "mov,matroska,webm,avi,mp3,wav,flac,ogg,aac,aiff,jpeg_pipe,png_pipe,webp_pipe";
const STILL_SECONDS: u64 = 10;
fn original(digest: &str) -> PathBuf {
    Path::new(ROOT).join("sources").join(digest)
}

static RESERVE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
fn space_for(bytes: u64) -> bool {
    let reserve = *RESERVE.get().unwrap_or(&1_000_000_000);
    fs2::available_space(ROOT)
        .is_ok_and(|available| available.saturating_sub(reserve) >= bytes && available > reserve)
}

pub fn init(reserve_mb: Option<u64>) -> Result<()> {
    let override_mb = std::env::var("WATCH_RESERVE_MB")
        .ok()
        .map(|v| v.parse::<u64>())
        .transpose()?;
    if let Some(mb) = override_mb.or(reserve_mb) {
        let reserve = mb.checked_mul(1_000_000).ok_or("invalid reserveMB")?;
        let _ = RESERVE.set(reserve);
    }
    fs::create_dir_all(".watch-party/sources")?;
    fs::create_dir_all(".watch-party/artifacts")?;
    let work = Path::new(".watch-party/work");
    fs::create_dir_all(work)?;
    eprintln!(
        "On-demand H.264: {}",
        if *windows::VAAPI {
            "Intel VAAPI"
        } else if *windows::VIDEOTOOLBOX {
            "VideoToolbox"
        } else {
            "libx264"
        }
    );
    // The room lock excludes another publisher. Never purge unrelated files.
    for entry in fs::read_dir(work)? {
        let entry = entry?;
        if entry.file_type()?.is_dir()
            && entry.file_name().to_string_lossy().starts_with("prepare-")
        {
            fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}

#[derive(Debug)]
struct ToolFailed(std::process::ExitStatus);
impl std::fmt::Display for ToolFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "worker exited with {}", self.0)
    }
}
impl std::error::Error for ToolFailed {}

fn run_tool(cmd: &mut Command, timeout: u64) -> Result<Vec<u8>> {
    monitor(cmd, timeout, None, || {})
}

fn monitor(
    cmd: &mut Command,
    timeout: u64,
    progress: Option<(&windows::Progress, u64)>,
    mut poll: impl FnMut(),
) -> Result<Vec<u8>> {
    let mut out = tempfile::tempfile_in(".watch-party/work")?;
    let mut child = cmd
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(out.try_clone()?)
        .spawn()?;
    let start = std::time::Instant::now();
    let interval = if progress.is_some() {
        Duration::from_millis(200)
    } else {
        Duration::from_secs(1)
    };
    let status = loop {
        if let Some(status) = child.wait_timeout(interval)? {
            break status;
        }
        poll();
        if let Some((job, duration)) = progress {
            // Read only the latest records without moving the worker's shared file offset.
            let mut tail = [0; 2048];
            if let Ok(meta) = out.metadata()
                && let Ok(n) = out.read_at(&mut tail, meta.len().saturating_sub(2048))
            {
                job.observe(&tail[..n], duration);
            }
        }
        if start.elapsed().as_secs() >= timeout || !space_for(0) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("worker time or space limit reached".into());
        }
    };
    if !status.success() {
        return Err(ToolFailed(status).into());
    }
    std::io::Seek::rewind(&mut out)?;
    let mut bytes = Vec::new();
    out.take(1 << 20).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn downloader(dir: &Path) -> Result<Command> {
    download_command(dir, false)
}

fn download_command(dir: &Path, audio_first: bool) -> Result<Command> {
    // Keep remote manifests away from decoders. For startup, download the
    // smaller audio stream first so we can play the growing video with sound.
    let pair = |video: &str| {
        if audio_first {
            format!("ba[protocol=https]+{video}")
        } else {
            format!("{video}+ba[protocol=https]")
        }
    };
    let formats = [
        pair("bv[width<=1080][height>1080][height<=1920][protocol=https]"),
        "b[width<=1080][height>1080][height<=1920][protocol=https]".into(),
        pair("bv[height<=1080][protocol=https]"),
        "b[height<=1080][protocol=https]".into(),
        "bv[height<=1080][protocol=https]/bv[width<=1080][height<=1920][protocol=https]".into(),
    ]
    .join("/");
    let mut cmd = sandbox::command("yt-dlp", None, Some(dir))?;
    cmd.args([
        "--ignore-config",
        "--no-plugin-dirs",
        "--no-playlist",
        "--no-cache-dir",
        "--no-cookies",
        "--no-cookies-from-browser",
        "--use-extractors",
        "default,-generic",
        "--playlist-items",
        "1",
        "--match-filter",
        "!is_live",
        "--proxy",
        "",
        "-f",
        &formats,
    ]);
    Ok(cmd)
}

pub fn fetch_metadata(url: &str) -> Result<super::Metadata> {
    if let Some(photo) = photo::resolve(url)? {
        return Ok(photo.info);
    }
    let tmp = tempfile::Builder::new()
        .prefix("prepare-")
        .tempdir_in(".watch-party/work")?;
    let output = run_tool(
        downloader(tmp.path())?.args([
            "--simulate",
            "--skip-download",
            "--no-check-formats",
            "--socket-timeout",
            "5",
            "--retries",
            "0",
            "--extractor-retries",
            "0",
            "--print",
            "%(.{title,duration,uploader,extractor})j",
            "--",
            url,
        ]),
        15,
    )?;
    let mut info: super::Metadata = serde_json::from_slice(&output)?;
    info.title = info.title.trim().chars().take(150).collect();
    if info.title.is_empty() {
        return Err("missing video title".into());
    }
    Ok(info)
}

type Updates = std::sync::mpsc::Sender<std::result::Result<Asset, String>>;

pub fn run(
    mut asset: Asset,
    job: Job,
    library: &Library,
    updates: Option<&Updates>,
) -> std::result::Result<Asset, String> {
    if !matches!(job, Job::Check) && !space_for(0) {
        return Err("Cache space reserve reached. Free space and retry.".into());
    }
    let tmp = tempfile::Builder::new()
        .prefix("prepare-")
        .tempdir_in(".watch-party/work")
        .map_err(|_| "Cannot create working files. Check free space.")?;
    match job {
        Job::Check => reconcile(&mut asset),
        Job::Acquire => {
            acquire(&mut asset,library,&tmp,updates).map_err(|error| {
                if error.downcast_ref::<std::io::Error>().is_some_and(|e|e.kind()==std::io::ErrorKind::StorageFull) {
                    return "Not enough space for a source copy. Free space and retry.";
                }
                match &asset.source {
                    Source::Upload => "Original missing. Upload this file again.",
                    Source::Local{..}=>"Cannot read this video. Check the library file and format, then add it again.",
                    Source::Youtube{..} | Source::Remote{..}=>"Download failed. Check that the post is public, opens without signing in and has a supported format.",
                }
            })?;
        }
        Job::Encode { name, w, h, rate } => {
            let dest = asset.folder(&name);
            let track = match inspect(&dest, &name, w, h, asset.duration) {
                Ok(existing) => existing,
                Err(_) => {
                    encode(
                        &asset,
                        tmp.path(),
                        &name,
                        (w, h, rate),
                        0,
                        asset.duration,
                        None,
                    )
                    .map_err(|_| "Encoding failed. Check FFmpeg and free space, then retry.")?;
                    seal(tmp.path())
                        .map_err(|_| "Cannot record segment sizes. Check cache space.")?;
                    let track = inspect(tmp.path(), &name, w, h, asset.duration)
                        .map_err(|_| "Incomplete rendition. Retry preparation.")?;
                    publish(tmp, &dest)
                        .map_err(|_| "Cannot publish media. Check cache permissions.")?;
                    track
                }
            };
            asset.tracks.push(track);
        }
        Job::Preview => {
            let dest = asset.folder("preview");
            if !previews_valid(&dest, asset.duration) {
                previews(&asset, tmp.path())
                    .map_err(|_| "Preview generation failed. Playback is available.")?;
                publish(tmp, &dest)
                    .map_err(|_| "Cannot publish previews. Playback is available.")?;
            }
            asset.preview = true;
        }
    }
    Ok(asset)
}

fn publish(tmp: TempDir, dest: &Path) -> Result<()> {
    fs::create_dir_all(dest.parent().unwrap())?;
    if dest.exists() {
        fs::remove_dir_all(dest)?;
    }
    fs::rename(tmp.path(), dest)?;
    Ok(())
}

fn acquire(
    asset: &mut Asset,
    library: &Library,
    tmp: &TempDir,
    updates: Option<&Updates>,
) -> Result<()> {
    let staged = tmp.path().join("source");
    match &asset.source {
        Source::Upload => {
            reconcile(asset);
            return if asset.missing_original {
                Err("missing upload".into())
            } else {
                Ok(())
            };
        }
        Source::Local { id, version } => {
            let path = library.files.get(id).ok_or("missing")?;
            if source::version(path).as_ref() != Some(version) {
                return Err("changed".into());
            }
            let mut input = File::options()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(path)?;
            if !input.metadata()?.is_file() {
                return Err("not regular".into());
            }
            if !space_for(input.metadata()?.len()) {
                return Err(std::io::Error::from(std::io::ErrorKind::StorageFull).into());
            }
            std::io::copy(&mut input, &mut File::create(&staged)?)?;
            if source::version(path).as_ref() != Some(version) {
                return Err("changed".into());
            }
        }
        source @ (Source::Youtube { .. } | Source::Remote { .. }) => {
            if !library.downloads {
                return Err("Remote downloads disabled".into());
            }
            let url = source.download_url().ok_or("unsupported video URL")?;
            if let Some(photo) = photo::resolve(&url)? {
                photo.download(tmp.path())?;
                asset.title = photo.info.title;
            } else {
                asset.audio_first |= asset.digest.is_none();
                let mut startup = prefix::Startup::default();
                let out = monitor(
                    download_command(tmp.path(), asset.audio_first)?
                        .args([
                            "--socket-timeout",
                            "20",
                            "--retries",
                            "2",
                            "--no-simulate",
                            "--print",
                            "after_move:%(title)s",
                            "--merge-output-format",
                            "mkv",
                            "-o",
                            "video.%(ext)s",
                            "--",
                        ])
                        .arg(url),
                    3600,
                    None,
                    || {
                        if let Some(tx) = updates {
                            startup.poll(tmp.path(), asset, tx);
                        }
                    },
                )?;
                sandbox::validate(tmp.path())?;
                let file = fs::read_dir(tmp.path())?
                    .flatten()
                    .find(|entry| entry.file_name().to_string_lossy().starts_with("video."))
                    .ok_or("no media")?;
                fs::rename(file.path(), &staged)?;
                let title = String::from_utf8_lossy(&out)
                    .trim()
                    .chars()
                    .take(150)
                    .collect::<String>();
                if !title.is_empty() {
                    asset.title = title;
                }
            }
        }
    }
    let mut hash = Sha256::new();
    let mut f = File::open(&staged)?;
    let mut buffer = vec![0; 256 * 1024];
    loop {
        let n = f.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    let digest = hex::encode(hash.finalize());
    if asset.digest.as_ref().is_some_and(|old| old != &digest) {
        return Err("source version changed".into());
    }
    probe(asset, &staged, 60)?;
    let path = original(&digest);
    if !path.exists() {
        fs::rename(staged, path)?;
    }
    asset.digest = Some(digest);
    reconcile(asset);
    Ok(())
}

fn probe(asset: &mut Asset, staged: &Path, timeout: u64) -> Result<serde_json::Value> {
    let output = run_tool(
        sandbox::command("ffprobe", Some(staged), None)?
            .args([
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-format_whitelist",
                FORMATS,
                "-show_entries",
                "stream=codec_type,width,height,duration,avg_frame_rate:stream_disposition=attached_pic:stream_side_data=rotation:format=format_name,duration",
                "-of",
                "json",
            ])
            .arg(sandbox::input(staged)),
        timeout,
    )?;
    let probe: serde_json::Value = serde_json::from_slice(&output)?;
    let streams = probe["streams"].as_array().ok_or("missing streams")?;
    let audio = streams.iter().find(|s| s["codec_type"] == "audio");
    asset.audio = audio.is_some();
    let video = streams
        .iter()
        .find(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1);
    if let Some(video) = video {
        asset.fps = video["avg_frame_rate"]
            .as_str()
            .and_then(|s| s.split_once('/'))
            .and_then(|(n, d)| Some(n.parse::<f64>().ok()? / d.parse::<f64>().ok()?))
            .filter(|fps| fps.is_finite() && *fps > 0.)
            .unwrap_or(0.);
        let dimension = |key: &str| {
            video[key]
                .as_u64()
                .filter(|v| (2..=8192).contains(v))
                .map(|v| v as u32)
                .ok_or("bad dimensions")
        };
        asset.width = dimension("width")?;
        asset.height = dimension("height")?;
        if video["side_data_list"][0]["rotation"].as_i64().unwrap_or(0) % 180 != 0 {
            std::mem::swap(&mut asset.width, &mut asset.height);
        }
    }
    asset.still = matches!(
        probe["format"]["format_name"].as_str(),
        Some("jpeg_pipe" | "png_pipe" | "webp_pipe")
    );
    if asset.still && video.is_some() {
        asset.duration = STILL_SECONDS * 1000;
        asset.fps = 5.;
        return Ok(probe);
    }
    let duration = video.or(audio).ok_or("no media")?["duration"]
        .as_str()
        .or_else(|| probe["format"]["duration"].as_str())
        .ok_or("no duration")?
        .parse::<f64>()?;
    if !(0.1..=86400.).contains(&duration) {
        return Err("invalid duration".into());
    }
    asset.duration = (duration * 1000.).round() as u64;
    Ok(probe)
}

fn ffmpeg(asset: &Asset, dir: &Path, start_ms: u64) -> Result<Command> {
    input(asset, dir, start_ms, None)
}

#[derive(Clone, Copy)]
enum Vaapi {
    Decode,
    Upload,
}

fn input(asset: &Asset, dir: &Path, start_ms: u64, vaapi: Option<Vaapi>) -> Result<Command> {
    let src = asset.prefix.as_ref().map_or_else(
        || original(asset.digest.as_deref().unwrap()),
        |dir| dir.path().join("start.mp4"),
    );
    let mut cmd = if let Some(mode) = vaapi {
        let mut cmd = sandbox::vaapi(Some(&src), Some(dir))?;
        cmd.args(["-vaapi_device", sandbox::RENDER]);
        if matches!(mode, Vaapi::Decode) {
            cmd.args(["-hwaccel", "vaapi", "-hwaccel_output_format", "vaapi"]);
        }
        cmd
    } else {
        sandbox::command("ffmpeg", Some(&src), Some(dir))?
    };
    cmd.args([
        "-nostdin",
        "-loglevel",
        "error",
        "-filter_threads",
        "2",
        "-threads",
        "2",
    ]);
    if asset.still {
        // Bound the input too: preview generation reads until EOF.
        cmd.args([
            "-loop",
            "1",
            "-framerate",
            "5",
            "-t",
            &STILL_SECONDS.to_string(),
        ]);
    } else if start_ms != 0 {
        cmd.args(["-ss", &(start_ms as f64 / 1000.).to_string()]);
    }
    cmd.args([
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        FORMATS,
        "-i",
    ])
    .arg(sandbox::input(&src));
    Ok(cmd)
}

fn output(
    cmd: &mut Command,
    asset: &Asset,
    dir: &Path,
    name: &str,
    (w, h, rate): (u32, u32, u32),
    duration_ms: u64,
    vaapi: Option<Vaapi>,
) {
    let audio = name == "audio";
    let mut seconds = duration_ms as f64 / 1000.;
    if audio {
        if !asset.audio {
            cmd.args([
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=48000:cl=stereo",
                "-map",
                "1:a:0",
            ]);
        } else {
            cmd.args(["-map", "0:a:0"]);
        }
        cmd.args([
            "-af",
            "aresample=48000:async=1:first_pts=0,apad",
            "-ac",
            "2",
            "-c:a",
            "aac",
            "-b:a",
            "48k",
        ]);
        // Account for the AAC encoder's priming frame.
        seconds -= 1024. / 48000.;
    } else {
        let filter = if let Some(mode) = vaapi {
            let prefix = if matches!(mode, Vaapi::Upload) {
                "format=nv12,hwupload,"
            } else {
                ""
            };
            format!("{prefix}scale_vaapi=w={w}:h={h}:format=nv12,setsar=1")
        } else {
            format!("scale={w}:{h},setsar=1")
        };
        cmd.args([
            "-map",
            "0:V:0",
            "-vf",
            &filter,
            "-fps_mode",
            "passthrough",
            "-enc_time_base",
            "1:90000",
            "-force_key_frames",
            "expr:gte(t,n_forced*4)",
        ]);
        if vaapi.is_some() {
            cmd.args(["-c:v", "h264_vaapi", "-low_power", "1"]);
        } else if asset.on_demand() && *windows::VIDEOTOOLBOX {
            cmd.args([
                "-c:v",
                "h264_videotoolbox",
                "-allow_sw",
                "0",
                "-realtime",
                "1",
            ]);
        } else {
            cmd.args([
                "-c:v",
                "libx264",
                "-threads",
                "3",
                "-preset",
                "veryfast",
                "-sc_threshold",
                "0",
            ]);
        }
        if vaapi.is_none() {
            cmd.args(["-pix_fmt", "yuv420p"]);
        }
        cmd.args([
            "-profile:v",
            "main",
            "-level",
            "4.2",
            "-g",
            "9999",
            "-bf",
            "0",
            "-b:v",
            &format!("{rate}k"),
            "-maxrate",
            &format!("{rate}k"),
            "-bufsize",
            &format!("{}k", 2 * rate),
        ]);
    }
    cmd.args([
        "-t",
        &seconds.to_string(),
        "-f",
        "hls",
        "-hls_time",
        if !audio && asset.on_demand() {
            "5"
        } else {
            "4"
        },
        "-hls_playlist_type",
        "vod",
        "-hls_segment_type",
        "fmp4",
        "-hls_segment_filename",
    ])
    .arg(sandbox::output(dir).join("%d.m4s"))
    .arg(sandbox::output(dir).join("index.m3u8"));
}

fn encode(
    asset: &Asset,
    dir: &Path,
    name: &str,
    (w, h, rate): (u32, u32, u32),
    start_ms: u64,
    duration_ms: u64,
    progress: Option<&windows::Progress>,
) -> Result<()> {
    let vaapi = name != "audio" && *windows::VAAPI;
    let run = |mode| -> Result<()> {
        let mut cmd = input(asset, dir, start_ms, mode)?;
        if progress.is_some() {
            cmd.args(["-progress", "pipe:1", "-stats_period", "0.2", "-nostats"]);
        }
        output(&mut cmd, asset, dir, name, (w, h, rate), duration_ms, mode);
        monitor(
            &mut cmd,
            if asset.on_demand() { 60 } else { 7200 },
            progress.map(|job| (job, duration_ms)),
            || {},
        )?;
        Ok(())
    };
    if let Err(err) = run(vaapi.then_some(Vaapi::Decode)) {
        if !vaapi || !err.is::<ToolFailed>() {
            return Err(err);
        }
        // Unsupported input codec or rotation: keep the same VAAPI encoder
        // and init segment, but decode on CPU and upload to the scaler.
        sandbox::validate(dir)?;
        for item in fs::read_dir(dir)? {
            fs::remove_file(item?.path())?;
        }
        eprintln!("VAAPI pipeline failed at {start_ms} ms ({err}); retrying with CPU decode");
        run(Some(Vaapi::Upload))?;
    }
    if let Some(job) = progress {
        job.finish();
    }
    sandbox::validate(dir)?;
    if name != "audio" {
        let playlist = dir.join("index.m3u8");
        let mut text = String::new();
        let mut index = 0;
        for line in fs::read_to_string(&playlist)?.lines() {
            if line.starts_with("#EXTINF:") {
                let mut header = [0; 128];
                let n = File::open(dir.join(format!("{index}.m4s")))?.read(&mut header)?;
                let duration = windows::fragment_duration(&mut header[..n])?;
                text.push_str(&format!("#EXTINF:{duration:.6},"));
                index += 1;
            } else {
                text.push_str(line);
            }
            text.push('\n');
        }
        fs::write(playlist, text)?;
    }
    Ok(())
}

// The immutable manifest and segment lengths form a cheap integrity check on
// startup. Avoid rereading every encoded byte on the coordinator's hot path.
fn inventory(dir: &Path) -> Result<String> {
    let mut sizes = std::collections::BTreeMap::new();
    for file in fs::read_dir(dir)? {
        let f = file?;
        if f.path().extension().is_some_and(|s| s == "m4s") {
            sizes.insert(
                f.file_name().to_string_lossy().into_owned(),
                f.metadata()?.len(),
            );
        }
    }
    let metadata = (
        super::hash(&fs::read(dir.join("init.mp4"))?),
        super::hash(&fs::read(dir.join("index.m3u8"))?),
        sizes,
    );
    Ok(super::hash(&serde_json::to_vec(&metadata)?))
}

fn seal(dir: &Path) -> Result<()> {
    fs::write(dir.join("inventory"), inventory(dir)?)?;
    Ok(())
}

fn inspect(dir: &Path, name: &str, width: u32, height: u32, duration: u64) -> Result<Track> {
    if fs::read_to_string(dir.join("inventory"))? != inventory(dir)? {
        return Err("invalid inventory".into());
    }
    let text = fs::read_to_string(dir.join("index.m3u8"))?;
    if !text.contains("#EXT-X-MAP:URI=\"init.mp4\"") || !text.contains("#EXT-X-ENDLIST") {
        return Err("unpublished".into());
    }
    let init = fs::read(dir.join("init.mp4"))?;
    if init.len() < 100 {
        return Err("bad init".into());
    }
    let codec = if name == "audio" {
        "mp4a.40.2".into()
    } else {
        let config = init
            .windows(8)
            .find(|b| &b[..4] == b"avcC")
            .ok_or("not AVC")?;
        format!("avc1.{}", hex::encode(&config[5..8]))
    };
    let mut bytes = init.len() as u64;
    let mut peak = 0;
    let mut elapsed = 0.;
    let mut segments = 0;
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        if let Some(value) = line.strip_prefix("#EXTINF:") {
            let len = value.trim_end_matches(',').parse::<f64>()?;
            let file = format!("{segments}.m4s");
            if lines.next() != Some(&file) || !(0.001..=4.5).contains(&len) {
                return Err("bad playlist".into());
            }
            let path = dir.join(file);
            let size = path.metadata()?.len();
            if !(100..=16 * 1024 * 1024).contains(&size) {
                return Err("bad segment".into());
            }
            peak = peak.max((size as f64 * 8. / len).ceil() as u64);
            bytes += size;
            elapsed += len;
            segments += 1;
        }
    }
    if segments == 0 || (elapsed * 1000. - duration as f64).abs() > 100. {
        return Err("duration mismatch".into());
    }
    Ok(Track {
        name: name.into(),
        width,
        height,
        bytes,
        peak,
        codec,
    })
}

pub fn reconcile(asset: &mut Asset) {
    asset.missing_original = !original(asset.digest.as_deref().unwrap()).is_file();
    asset.tracks = asset
        .plan()
        .into_iter()
        .filter_map(|(name, w, h, _)| {
            inspect(&asset.folder(&name), &name, w, h, asset.duration).ok()
        })
        .collect();
    asset.preview = previews_valid(&asset.folder("preview"), asset.duration);
}

fn previews_valid(dir: &Path, duration: u64) -> bool {
    dir.join("index.vtt").is_file()
        && (0..duration.div_ceil(80000)).all(|i| {
            dir.join(format!("{i}.jpg"))
                .metadata()
                .is_ok_and(|m| m.len() > 0)
        })
}

fn time(ms: u64) -> String {
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        ms / 3600000,
        ms / 60000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

fn sprites(asset: &Asset, dir: &Path, sheet: Option<u64>) -> Result<()> {
    let mut cmd = ffmpeg(asset, dir, sheet.unwrap_or(0) * 80000)?;
    if sheet.is_some() {
        cmd.args(["-frames:v", "1"]);
    }
    cmd.args(["-map","0:V:0","-vf","fps=1/5:round=up,scale=160:90:force_original_aspect_ratio=decrease,pad=160:90:(ow-iw)/2:(oh-ih)/2,tile=4x4","-q:v","5","-start_number","0"]).arg(sandbox::output(dir).join("%d.jpg"));
    run_tool(&mut cmd, if sheet.is_some() { 60 } else { 3600 })?;
    sandbox::validate(dir)
}

fn preview_index(asset: &Asset) -> Result<Vec<u8>> {
    let mut index = Vec::new();
    writeln!(index, "WEBVTT\n")?;
    for i in 0..asset.duration.div_ceil(5000) {
        writeln!(
            index,
            "{} --> {}\n{}.jpg#xywh={},{},160,90\n",
            time(i * 5000),
            time(asset.duration.min((i + 1) * 5000)),
            i / 16,
            i % 4 * 160,
            i / 4 % 4 * 90
        )?;
    }
    Ok(index)
}

fn previews(asset: &Asset, dir: &Path) -> Result<()> {
    sprites(asset, dir, None)?;
    fs::write(dir.join("index.vtt"), preview_index(asset)?)?;
    if !previews_valid(dir, asset.duration) {
        return Err("incomplete preview".into());
    }
    Ok(())
}
