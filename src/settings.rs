//! WATCH_CONFIG contains application settings, not listener or admission policy.
//! Serde intentionally ignores fields introduced by other package versions.
use crate::store::Result;
use serde::Deserialize;
use std::{env, fs::File, num::NonZeroU16, path::PathBuf};

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub library: Option<PathBuf>,
    #[serde(rename = "reserveMB")]
    pub reserve_mb: Option<u64>,
    pub youtube: Option<bool>,
    // Reject non-null legacy proxy configurations rather than silently
    // replacing a restricted deployment's egress policy with direct access.
    #[serde(rename = "youtubeProxy")]
    _removed_youtube_proxy: Option<()>,
    pub max_clients: Option<NonZeroU16>,
    pub max_transfers: Option<NonZeroU16>,
}

impl Settings {
    pub fn load() -> Result<Self> {
        if env::var_os("WATCH_YOUTUBE_PROXY").is_some() {
            return Err("WATCH_YOUTUBE_PROXY was removed; unset it for direct downloads, or disable youtube in WATCH_CONFIG".into());
        }
        let Some(path) = env::var_os("WATCH_CONFIG") else {
            return Ok(Self::default());
        };
        Ok(serde_json::from_reader(File::open(path)?)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_extensions_at_both_levels() {
        let settings: Settings = serde_json::from_str(
            r#"{
            "library": "/media", "reserveMB": 0, "maxClients": 7,
            "youtube": false,
            "future": {"tiers": [1, null, "other"]}
        }"#,
        )
        .unwrap();
        assert_eq!(settings.reserve_mb, Some(0));
        assert_eq!(settings.max_clients.unwrap().get(), 7);
        assert_eq!(settings.youtube, Some(false));
        assert!(serde_json::from_str::<Settings>(r#"{"youtubeProxy":{"port":3128}}"#).is_err());
        assert_eq!(settings.library.unwrap(), PathBuf::from("/media"));
        assert!(serde_json::from_str::<Settings>(r#"{"maxTransfers":0}"#).is_err());
    }
}
