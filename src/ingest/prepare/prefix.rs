//! Take one immutable startup clip from yt-dlp's growing HTTPS files.
//! Never give the decoder the live downloader directory or persist a partial.
use super::*;

#[derive(Default)]
pub(super) struct Startup {
    next: u64,
    done: bool,
}

impl Startup {
    pub(super) fn poll(&mut self, dir: &Path, asset: &Asset, tx: &Updates) {
        if self.done {
            return;
        }
        match self.try_start(dir, asset) {
            Ok(Some(start)) => {
                self.done = true;
                let _ = tx.send(Ok(start));
            }
            Err(err) => eprintln!("Startup clip unavailable: {err}"),
            Ok(None) => {}
        }
    }

    fn try_start(&mut self, dir: &Path, asset: &Asset) -> Result<Option<Asset>> {
        let mut video = None;
        let mut audio = None;
        for entry in fs::read_dir(dir)?.take(8) {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with("video.") {
                continue;
            }
            if name.ends_with(".part") {
                video = Some(entry.path());
            } else if name.starts_with("video.f") {
                audio = Some(entry.path());
            }
        }
        let Some(video) = video else { return Ok(None) };
        let split = video
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("video.f");
        if split != audio.is_some() {
            return Ok(None);
        }
        let size = fs::symlink_metadata(&video)?.len();
        const MB: u64 = 1 << 20;
        if size < self.next.max(4 * MB) || !space_for(128 * MB) {
            return Ok(None);
        }
        self.next = size.saturating_mul(2);
        self.done = self.next > 32 * MB;
        let temp = || {
            tempfile::Builder::new()
                .prefix("prepare-")
                .tempdir_in(".watch-party/work")
        };
        let inputs = temp()?;
        let clip = temp()?;
        let mut cmd = sandbox::command("ffmpeg", Some(inputs.path()), Some(clip.path()))?;
        cmd.args(["-nostdin", "-v", "error"]);
        for (src, name, limit) in [(Some(video), "video", 32 * MB), (audio, "audio", 8 * MB)] {
            let Some(src) = src else { continue };
            let file = File::options()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(src)?;
            if !file.metadata()?.is_file() {
                return Ok(None);
            }
            std::io::copy(
                &mut file.take(limit),
                &mut File::create(inputs.path().join(name))?,
            )?;
            cmd.args([
                "-protocol_whitelist",
                "file",
                "-format_whitelist",
                FORMATS,
                "-i",
            ])
            .arg(sandbox::input(inputs.path()).join(name));
        }
        cmd.args([
            "-map",
            "0:v:0",
            "-map",
            if split { "1:a:0" } else { "0:a:0" },
            "-t",
            "120",
            "-shortest",
            "-c",
            "copy",
        ])
        .arg(sandbox::output(clip.path()).join("start.mp4"));
        run_tool(&mut cmd, 5)?;
        sandbox::validate(clip.path())?;
        let mut start = asset.clone();
        let info = probe(&mut start, &clip.path().join("start.mp4"), 5)?;
        let audio = info["streams"]
            .as_array()
            .and_then(|streams| streams.iter().find(|s| s["codec_type"] == "audio"))
            .and_then(|s| s["duration"].as_str())
            .ok_or("no audio")?
            .parse::<f64>()?;
        // Leave the possibly truncated last packet outside the playable range.
        start.duration = start
            .duration
            .min((audio * 1000.) as u64)
            .saturating_sub(500)
            / windows::WINDOW_MS
            * windows::WINDOW_MS;
        if start.duration < 16000 {
            return Ok(None);
        }
        start.prefix = Some(std::sync::Arc::new(clip));
        Ok(Some(start))
    }
}
