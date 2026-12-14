use super::*;
use crate::ingest::Metadata;
use serde_json::Value;

pub(super) struct Photo {
    pub info: Metadata,
    url: String,
}

fn curl(dir: Option<&Path>) -> Result<Command> {
    let mut cmd = sandbox::command("curl", None, dir)?;
    // No user configuration, proxies, URL globbing or redirects.
    cmd.args([
        "-q",
        "--fail",
        "--silent",
        "--globoff",
        "--proxy",
        "",
        "--proto",
        "=https",
    ]);
    Ok(cmd)
}

impl Photo {
    pub fn download(&self, dir: &Path) -> Result<()> {
        run_tool(
            curl(Some(dir))?
                .args(["--max-filesize", "33554432", "-o"])
                .arg(sandbox::output(dir).join("source"))
                .arg(&self.url),
            30,
        )?;
        sandbox::validate(dir)
    }
}

// Called only with canonical download URLs. Preserve yt-dlp for video links,
// mixed posts and ordinary status links when the embed service is unavailable.
pub(super) fn resolve(url: &str) -> Result<Option<Photo>> {
    let Some(post) = url.strip_prefix("https://x.com/i/status/") else {
        return Ok(None);
    };
    if post.contains("/video/") {
        return Ok(None);
    }
    let (id, index) = post
        .split_once("/photo/")
        .map_or((post, None), |(id, n)| (id, Some(n)));
    let data = run_tool(
        curl(None)?.args([
            "--max-filesize",
            "1048576",
            &format!("https://cdn.syndication.twimg.com/tweet-result?id={id}&token=1"),
        ]),
        5,
    );
    let photo = data
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .and_then(|tweet| select(&tweet, index));
    if index.is_some() && photo.is_none() {
        return Err("X photo unavailable".into());
    }
    Ok(photo)
}

fn select(tweet: &Value, index: Option<&str>) -> Option<Photo> {
    let media = tweet["mediaDetails"].as_array()?;
    if index.is_none() && media.iter().any(|item| item["type"] != "photo") {
        return None;
    }
    let n = index.unwrap_or("1").parse::<usize>().ok()?;
    let item = media.get(n.checked_sub(1)?)?;
    if item["type"] != "photo" {
        return None;
    }
    let url = item["media_url_https"].as_str()?;
    let file = url.strip_prefix("https://pbs.twimg.com/media/")?;
    let (key, ext) = file.split_once('.')?;
    if key.is_empty()
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        || !matches!(ext, "jpg" | "png" | "webp")
    {
        return None;
    }
    let title = tweet["text"]
        .as_str()
        .unwrap_or("")
        .trim()
        .chars()
        .take(150)
        .collect::<String>();
    Some(Photo {
        url: format!("{url}?name=orig"),
        info: Metadata {
            title: if title.is_empty() {
                format!("Photo {n}")
            } else {
                format!("Photo {n}: {title}")
            },
            duration: Some(STILL_SECONDS as f64),
            uploader: tweet["user"]["name"].as_str().map(String::from),
            extractor: Some("X".into()),
        },
    })
}

#[test]
fn selects_only_attached_photos_on_the_media_cdn() {
    let photo = serde_json::json!({"type":"photo", "media_url_https":"https://pbs.twimg.com/media/abc-1.jpg"});
    let mut post = serde_json::json!({"mediaDetails":[photo,photo]});
    assert!(select(&post, None).is_some());
    post["mediaDetails"][0]["type"] = "video".into();
    assert!(select(&post, None).is_none());
    assert!(select(&post, Some("2")).is_some());
    assert!(select(&post, Some("3")).is_none());
    post["mediaDetails"][1]["media_url_https"] = "https://example.org/media/abc.jpg".into();
    assert!(select(&post, Some("2")).is_none());
}
