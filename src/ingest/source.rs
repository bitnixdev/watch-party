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
    Local { id: String, version: String },
    Youtube { id: String },
}

#[derive(Clone, Default)]
pub struct Library {
    pub files: BTreeMap<String, PathBuf>,
    pub proxy: Option<String>,
    pub direct_youtube: bool,
}

impl Library {
    pub fn open(
        root: Option<PathBuf>,
        proxy: Option<String>,
        direct_youtube: bool,
    ) -> crate::store::Result<Self> {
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
        if let Some(address) = &proxy {
            let url = url::Url::parse(address)?;
            if url.scheme() != "http"
                || url.host().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
                || url.path() != "/"
                || url.query().is_some()
                || url.fragment().is_some()
            {
                return Err("WATCH_YOUTUBE_PROXY must be a filtering HTTP proxy origin".into());
            }
        }
        Ok(Self {
            files,
            proxy,
            direct_youtube,
        })
    }

    pub fn youtube_enabled(&self) -> bool {
        self.direct_youtube || self.proxy.is_some()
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
            self.youtube_enabled().then_some(())?;
            let id = youtube_id(value)?;
            Some((
                format!("youtube:{id}"),
                Asset::new(
                    Source::Youtube { id: id.clone() },
                    format!("YouTube · {id}"),
                ),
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

fn youtube_id(value: &str) -> Option<String> {
    let url = url::Url::parse(value.trim()).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return None;
    }
    let path = url.path();
    let id = match url.host_str()? {
        "youtu.be" => path.strip_prefix('/')?.to_string(),
        "www.youtube.com" | "youtube.com" | "m.youtube.com" => match path {
            "/watch" => url.query_pairs().find(|(k, _)| k == "v")?.1.into_owned(),
            _ => path
                .strip_prefix("/shorts/")
                .or_else(|| path.strip_prefix("/embed/"))?
                .to_string(),
        },
        _ => return None,
    };
    (id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
    .then_some(id)
}

#[test]
fn only_canonical_video_ids_reach_the_downloader() {
    let id = "abcdefgh-_0";
    for url in [
        "https://youtu.be/abcdefgh-_0?t=12",
        "https://www.youtube.com/watch?v=abcdefgh-_0&list=ignored",
        "https://youtube.com/shorts/abcdefgh-_0",
    ] {
        assert_eq!(youtube_id(url).as_deref(), Some(id));
    }
    for url in [
        "file:///etc/passwd",
        "https://youtube.com.evil.test/watch?v=abcdefgh-_0",
        "https://youtube.com/playlist?list=abcdefgh-_0",
        "https://youtu.be/abcdefgh-_0/extra",
        "https://user@youtu.be/abcdefgh-_0",
    ] {
        assert!(youtube_id(url).is_none());
    }
}
