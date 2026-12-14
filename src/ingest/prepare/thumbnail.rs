use super::*;

pub async fn thumbnail(asset: Asset, downloads: bool) -> Result<Vec<u8>> {
    let digest = asset.digest.as_deref().ok_or("not acquired")?;
    let url = asset.source.download_url().filter(|_| !asset.still);
    // Different posts can use the same video with different cover artwork.
    let dir = Path::new(ROOT).join("artifacts").join(digest);
    let cover_path = dir.join(format!(
        "cover-{}.jpg",
        crate::ingest::hash(url.as_deref().unwrap_or("").as_bytes())
    ));
    if let Ok(bytes) = tokio::fs::read(&cover_path).await {
        return Ok(bytes);
    }
    // Independent of the HLS encoder pool. Recheck after waiting so duplicate
    // playlist entries and concurrent viewers share a single download.
    static SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let permit = SLOT.acquire().await?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        if let Ok(bytes) = fs::read(&cover_path) {
            return Ok(bytes);
        }
        // Don't retry failed workers on every playlist update, but don't
        // let a transient provider outage permanently hide the original art.
        let fallback = cover_path.with_extension("fallback.jpg");
        if let Ok(metadata) = fallback.metadata()
            && metadata.modified()?.elapsed().unwrap_or_default() < Duration::from_secs(3600)
        {
            if metadata.len() == 0 {
                return Err("thumbnail unavailable".into());
            }
            return Ok(fs::read(fallback)?);
        }
        if !space_for(1 << 20) {
            return Err("insufficient space".into());
        }
        let tmp = tempfile::Builder::new()
            .prefix("prepare-")
            .tempdir_in(".watch-party/work")?;
        let artwork = url
            .as_ref()
            .filter(|_| downloads)
            .and_then(|url| cover(url, tmp.path()).ok());
        let (path, bytes) = if let Some(image) = artwork {
            (cover_path, image)
        } else {
            let frame = ffmpeg(&asset, tmp.path(), (asset.duration / 10).min(5000)).and_then(jpeg);
            if url.is_none() && frame.is_ok() {
                (cover_path, frame?)
            } else {
                (fallback, frame.unwrap_or_default())
            }
        };
        fs::create_dir_all(&dir)?;
        let mut output = tempfile::NamedTempFile::new_in(dir)?;
        output.write_all(&bytes)?;
        output.persist(path)?;
        if bytes.is_empty() {
            return Err("thumbnail unavailable".into());
        }
        Ok(bytes)
    })
    .await?
}

// Fetch only artwork, never a second copy of the video. As with playback,
// the downloader has network access but the decoder has none.
fn cover(url: &str, dir: &Path) -> Result<Vec<u8>> {
    run_tool(
        downloader(dir)?.args([
            "--skip-download",
            "--write-thumbnail",
            "--no-check-formats",
            "--socket-timeout",
            "4",
            "--retries",
            "0",
            "--extractor-retries",
            "0",
            "-o",
            "thumbnail:cover.%(ext)s",
            "--",
            url,
        ]),
        12,
    )?;
    sandbox::validate(dir)?;
    let image = fs::read_dir(dir)?
        .flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with("cover."))
        .ok_or("no artwork")?;
    if image.metadata()?.len() > 12 << 20 {
        return Err("oversized artwork".into());
    }
    let path = image.path();
    let mut cmd = sandbox::command("ffmpeg", Some(&path), None)?;
    cmd.args([
        "-nostdin",
        "-loglevel",
        "error",
        "-threads",
        "1",
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        "jpeg_pipe,png_pipe,webp_pipe,gif",
        "-i",
    ])
    .arg(sandbox::input(&path));
    jpeg(cmd)
}

fn jpeg(mut cmd: Command) -> Result<Vec<u8>> {
    let image = run_tool(
        cmd.args([
            "-map",
            "0:V:0",
            "-frames:v",
            "1",
            "-vf",
            "scale=192:108:force_original_aspect_ratio=decrease:force_divisible_by=2,setsar=1",
            "-threads",
            "1",
            "-c:v",
            "mjpeg",
            "-q:v",
            "4",
            "-f",
            "image2pipe",
            "pipe:1",
        ]),
        10,
    )?;
    if !image.starts_with(&[0xff, 0xd8]) || !image.ends_with(&[0xff, 0xd9]) {
        return Err("invalid thumbnail".into());
    }
    Ok(image)
}
