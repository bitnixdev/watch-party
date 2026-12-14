use super::{Asset, hash};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Source {
    Upload,
    Local { id: String, version: String },
    Youtube { id: String },
    Remote { url: String },
}

#[derive(Clone, Default)]
pub struct Library {
    pub files: BTreeMap<String, PathBuf>,
    pub downloads: bool,
}

impl Library {
    pub fn open(root: Option<PathBuf>, downloads: bool) -> crate::store::Result<Self> {
        let mut files = BTreeMap::new();
        if let Some(root) = root {
            let root = root.canonicalize()?;
            let state = std::env::current_dir()?
                .canonicalize()?
                .join(".watch-party");
            let state = if state.exists() {
                state.canonicalize()?
            } else {
                state
            };
            if root.starts_with(&state) || state.starts_with(&root) {
                return Err(
                    "WATCH_LIBRARY and the private state directory must be separate".into(),
                );
            }
            for item in fs::read_dir(root)? {
                let item = item?;
                let path = item.path();
                let ext = path
                    .extension()
                    .and_then(|x| x.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if item.file_type()?.is_file()
                    && matches!(ext.as_str(), "mp4" | "m4v" | "mov" | "mkv" | "webm" | "avi")
                {
                    files.insert(hash(path.as_os_str().as_encoded_bytes()), path);
                }
            }
        }
        Ok(Self { files, downloads })
    }

    pub fn resolve(&self, value: &str) -> Option<(String, Asset)> {
        if let Some(path) = self.files.get(value) {
            let version = version(path)?;
            let key = format!("local:{value}:{version}");
            let title = title(path);
            Some((
                key,
                Asset::new(
                    Source::Local {
                        id: value.into(),
                        version,
                    },
                    title,
                ),
            ))
        } else {
            self.downloads.then_some(())?;
            let url = https(value)?;
            if let Some(id) = youtube_id(&url) {
                // Keep the original key and serialized variant for existing caches.
                return Some((
                    format!("youtube:{id}"),
                    Asset::new(
                        Source::Youtube { id: id.clone() },
                        format!("YouTube · {id}"),
                    ),
                ));
            }
            let (site, url) = public_video(&url)?;
            Some((
                format!("remote:{url}"),
                Asset::new(Source::Remote { url }, format!("{site} video")),
            ))
        }
    }
}

pub fn title(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .chars()
        .take(150)
        .collect()
}

// The file stamp identifies a candidate version; only its SHA-256 keys artifacts.
pub fn version(path: &Path) -> Option<String> {
    let m = fs::symlink_metadata(path).ok()?;
    if !m.is_file() {
        return None;
    }
    Some(hash(
        format!(
            "{}:{}:{}:{}:{}:{}:{}",
            m.dev(),
            m.ino(),
            m.len(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec()
        )
        .as_bytes(),
    ))
}

fn https(value: &str) -> Option<url::Url> {
    let url = url::Url::parse(value.trim()).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return None;
    }
    Some(url)
}

fn youtube_id(url: &url::Url) -> Option<String> {
    let path = url.path().trim_end_matches('/');
    let id = match url.host_str()? {
        "youtu.be" => path.strip_prefix('/')?.to_string(),
        "www.youtube.com" | "youtube.com" | "m.youtube.com" | "music.youtube.com" => match path {
            "/watch" => url.query_pairs().find(|(k, _)| k == "v")?.1.into_owned(),
            _ => path
                .strip_prefix("/shorts/")
                .or_else(|| path.strip_prefix("/embed/"))
                .or_else(|| path.strip_prefix("/live/"))?
                .to_string(),
        },
        _ => return None,
    };
    (id.len() == 11 && slug(&id)).then_some(id)
}

fn slug(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 200
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn number(id: &str) -> bool {
    !id.is_empty() && id.len() <= 24 && id.bytes().all(|b| b.is_ascii_digit())
}

// Only reconstruct known individual posts. Never hand arbitrary paths, tracking
// queries, credentials, playlist URLs or generic web pages to the downloader.
fn public_video(url: &url::Url) -> Option<(&'static str, String)> {
    let host = url.host_str()?;
    let host = host.strip_prefix("www.").unwrap_or(host);
    let path = url.path().trim_end_matches('/').strip_prefix('/')?;
    let parts = path.split('/').collect::<Vec<_>>();
    let (site, target) = match (host, parts.as_slice()) {
        (
            "x.com" | "twitter.com" | "mobile.twitter.com" | "mobile.x.com",
            [_, "status" | "statuses", id] | ["i", "web", "status", id],
        ) if number(id) => ("X", format!("x.com/i/status/{id}")),
        (
            "x.com" | "twitter.com" | "mobile.twitter.com" | "mobile.x.com",
            [_, "status", id, "photo", index @ ("1" | "2" | "3" | "4")],
        ) if number(id) => ("X", format!("x.com/i/status/{id}/photo/{index}")),
        ("x.com" | "twitter.com", [_, "status", id, "video", index])
            if number(id) && number(index) =>
        {
            ("X", format!("x.com/i/status/{id}/video/{index}"))
        }
        ("tiktok.com" | "m.tiktok.com", [user, "video", id])
            if (user.starts_with('@') || *user == "share") && number(id) =>
        {
            ("TikTok", format!("www.tiktok.com/share/video/{id}"))
        }
        ("vm.tiktok.com" | "vt.tiktok.com", [code]) if slug(code) => {
            ("TikTok", format!("{host}/{code}/"))
        }
        ("tiktok.com", ["t", code]) if slug(code) => {
            ("TikTok", format!("www.tiktok.com/t/{code}/"))
        }
        ("instagram.com", ["reel" | "reels" | "p" | "tv", code]) if slug(code) => {
            ("Instagram", format!("www.instagram.com/p/{code}/"))
        }
        ("facebook.com" | "m.facebook.com", ["reel", id]) if number(id) => {
            ("Facebook", format!("www.facebook.com/reel/{id}"))
        }
        ("facebook.com" | "m.facebook.com", ["watch" | "video.php"] | [_, "videos", _]) => {
            let id = if parts.len() == 3 {
                parts[2].to_owned()
            } else {
                url.query_pairs().find(|(k, _)| k == "v")?.1.into_owned()
            };
            if !number(&id) {
                return None;
            }
            ("Facebook", format!("www.facebook.com/watch/?v={id}"))
        }
        ("vimeo.com", [id]) | ("player.vimeo.com", ["video", id]) if number(id) => {
            ("Vimeo", format!("vimeo.com/{id}"))
        }
        ("dailymotion.com", ["video", id] | ["embed", "video", id]) | ("dai.ly", [id])
            if slug(id) =>
        {
            ("Dailymotion", format!("www.dailymotion.com/video/{id}"))
        }
        ("reddit.com" | "old.reddit.com", ["r", _, "comments", id, ..] | ["comments", id, ..])
        | ("redd.it", [id])
            if slug(id) =>
        {
            ("Reddit", format!("www.reddit.com/comments/{id}/"))
        }
        ("twitch.tv", [_, "clip", id]) | ("clips.twitch.tv", [id]) if slug(id) => {
            ("Twitch", format!("clips.twitch.tv/{id}"))
        }
        ("streamable.com", [id] | ["e", id]) if slug(id) => {
            ("Streamable", format!("streamable.com/{id}"))
        }
        ("bilibili.com" | "m.bilibili.com", ["video", id])
            if slug(id) && (id.starts_with("BV") || id.starts_with("av")) =>
        {
            ("Bilibili", format!("www.bilibili.com/video/{id}"))
        }
        ("bsky.app", ["profile", user, "post", id])
            if slug(id)
                && (user.split('.').all(slug)
                    || user.strip_prefix("did:plc:").is_some_and(slug)) =>
        {
            ("Bluesky", format!("bsky.app/profile/{user}/post/{id}"))
        }
        ("pinterest.com", ["pin", id]) if number(id) => {
            ("Pinterest", format!("www.pinterest.com/pin/{id}/"))
        }
        ("snapchat.com", ["spotlight", id]) if slug(id) => {
            ("Snapchat", format!("www.snapchat.com/spotlight/{id}"))
        }
        ("rumble.com", [page])
            if page
                .strip_suffix(".html")
                .is_some_and(|s| s.starts_with('v') && slug(s)) =>
        {
            ("Rumble", format!("rumble.com/{page}"))
        }
        ("imgur.com", [id]) if slug(id) => ("Imgur", format!("imgur.com/{id}")),
        ("coub.com", ["view", id]) if slug(id) => ("Coub", format!("coub.com/view/{id}")),
        ("tumblr.com", [user, id, ..]) if slug(user) && number(id) => {
            ("Tumblr", format!("www.tumblr.com/{user}/{id}"))
        }
        ("linkedin.com", ["posts", post]) if slug(post) && post.contains("activity-") => {
            ("LinkedIn", format!("www.linkedin.com/posts/{post}"))
        }
        _ => return None,
    };
    Some((site, format!("https://{target}")))
}

impl Source {
    pub fn download_url(&self) -> Option<String> {
        match self {
            Self::Youtube { id } if id.len() == 11 && slug(id) => {
                Some(format!("https://www.youtube.com/watch?v={id}"))
            }
            Self::Remote { url } => Some(public_video(&https(url)?)?.1),
            _ => None,
        }
    }
}

#[test]
fn public_video_links_are_canonical_and_stable_across_restarts() {
    let library = Library::open(None, true).unwrap();
    for (input, expected) in [
        (
            "mobile.twitter.com/alice/status/123?s=20",
            "x.com/i/status/123",
        ),
        (
            "twitter.com/alice/status/123/photo/2?s=20",
            "x.com/i/status/123/photo/2",
        ),
        ("x.com/i/web/status/123", "x.com/i/status/123"),
        (
            "twitter.com/bob/status/123/video/2",
            "x.com/i/status/123/video/2",
        ),
        (
            "www.tiktok.com/@user.name/video/1234?is_copy_url=1",
            "www.tiktok.com/share/video/1234",
        ),
        ("vm.tiktok.com/Ab3D/", "vm.tiktok.com/Ab3D/"),
        ("vt.tiktok.com/A123/", "vt.tiktok.com/A123/"),
        ("www.tiktok.com/t/ZTest12/", "www.tiktok.com/t/ZTest12/"),
        (
            "instagram.com/reel/ab_C-1/?igsh=tracking",
            "www.instagram.com/p/ab_C-1/",
        ),
        (
            "m.facebook.com/name/videos/1234/",
            "www.facebook.com/watch/?v=1234",
        ),
        ("facebook.com/reel/1234/", "www.facebook.com/reel/1234"),
        (
            "www.reddit.com/r/sub/comments/a123/test/?share=1",
            "www.reddit.com/comments/a123/",
        ),
        ("player.vimeo.com/video/1234", "vimeo.com/1234"),
        ("dai.ly/x123abc", "www.dailymotion.com/video/x123abc"),
        ("twitch.tv/streamer/clip/Clip-1", "clips.twitch.tv/Clip-1"),
        ("streamable.com/e/qw12", "streamable.com/qw12"),
        (
            "bsky.app/profile/blog.test/post/ab12",
            "bsky.app/profile/blog.test/post/ab12",
        ),
        (
            "m.bilibili.com/video/BV1xx411c7mD/",
            "www.bilibili.com/video/BV1xx411c7mD",
        ),
        ("pinterest.com/pin/1234", "www.pinterest.com/pin/1234/"),
        (
            "snapchat.com/spotlight/abc",
            "www.snapchat.com/spotlight/abc",
        ),
        ("rumble.com/v123-abc.html", "rumble.com/v123-abc.html"),
        ("imgur.com/ab123", "imgur.com/ab123"),
        ("coub.com/view/abc", "coub.com/view/abc"),
        ("tumblr.com/name/12345/slug", "www.tumblr.com/name/12345"),
        (
            "linkedin.com/posts/name_activity-1234",
            "www.linkedin.com/posts/name_activity-1234",
        ),
    ] {
        let input = format!("https://{input}");
        let expected = format!("https://{expected}");
        let (key, asset) = library.resolve(&input).unwrap_or_else(|| panic!("{input}"));
        let persisted = serde_json::to_string(&asset.source).unwrap();
        let source: Source = serde_json::from_str(&persisted).unwrap();
        assert_eq!(source.download_url().as_ref(), Some(&expected), "{input}");
        assert_eq!(library.resolve(&expected).unwrap().0, key);
        assert!(Library::default().resolve(&input).is_none());
    }
}

#[test]
fn reject_arbitrary_urls_and_collections() {
    let library = Library::open(None, true).unwrap();
    for input in [
        "http://x.com/user/status/123",
        "https://x.com@evil.example/user/status/123",
        "https://evil.example@x.com/user/status/123",
        "https://twitter.com:8080/user/status/123",
        "https://tiktok.com.evil.example/@name/video/123",
        "https://x.com/user/status/123%2Fredirect",
        "https://www.tiktok.com/@creator",
        "https://www.tiktok.com/@creator/live",
        "https://www.instagram.com/creator/",
        "https://www.facebook.com/watch/?v=https://example.com",
        "https://www.reddit.com/r/example/",
        "https://www.youtube.com/playlist?list=abc",
        "https://vimeo.com/channels/staffpicks",
        "https://127.0.0.1/video.mp4",
        "file:///etc/passwd",
    ] {
        assert!(library.resolve(input).is_none(), "{input}");
    }
}

#[test]
fn only_canonical_video_ids_reach_the_downloader() {
    let id = "abcdefgh-_0";
    for url in [
        "https://youtu.be/abcdefgh-_0?t=12",
        "https://www.youtube.com/watch?v=abcdefgh-_0&list=ignored",
        "https://youtube.com/shorts/abcdefgh-_0",
    ] {
        assert_eq!(
            https(url).as_ref().and_then(youtube_id).as_deref(),
            Some(id)
        );
    }
    for url in [
        "file:///etc/passwd",
        "https://youtube.com.evil.test/watch?v=abcdefgh-_0",
        "https://youtube.com/playlist?list=abcdefgh-_0",
        "https://youtu.be/abcdefgh-_0/extra",
        "https://user@youtu.be/abcdefgh-_0",
    ] {
        assert!(https(url).as_ref().and_then(youtube_id).is_none());
    }
}
