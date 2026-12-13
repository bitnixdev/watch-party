//! WATCH_CONFIG contains application settings, not listener or admission policy.
//! Serde intentionally ignores fields introduced by other package versions.
use crate::store::Result;
use serde::Deserialize;
use std::{env, fs::File, net::Ipv4Addr, num::NonZeroU16, path::PathBuf};

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub library: Option<PathBuf>,
    #[serde(rename = "reserveMB")]
    pub reserve_mb: Option<u64>,
    youtube_proxy: Option<Proxy>,
    pub max_clients: Option<NonZeroU16>,
    pub max_transfers: Option<NonZeroU16>,
}

#[derive(Deserialize)]
struct Proxy {
    address: Ipv4Addr,
    port: u16,
}

impl Settings {
    pub fn load() -> Result<Self> {
        let Some(path) = env::var_os("WATCH_CONFIG") else {
            return Ok(Self::default());
        };
        Ok(serde_json::from_reader(File::open(path)?)?)
    }

    pub fn proxy_url(&self) -> Option<String> {
        self.youtube_proxy
            .as_ref()
            .map(|p| format!("http://{}:{}", p.address, p.port))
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
            "youtubeProxy": {"address":"192.0.2.10", "port":3128, "future":true},
            "future": {"tiers": [1, null, "other"]}
        }"#,
        )
        .unwrap();
        assert_eq!(settings.reserve_mb, Some(0));
        assert_eq!(settings.max_clients.unwrap().get(), 7);
        assert_eq!(
            settings.proxy_url().as_deref(),
            Some("http://192.0.2.10:3128")
        );
        assert_eq!(settings.library.unwrap(), PathBuf::from("/media"));
        assert!(serde_json::from_str::<Settings>(r#"{"maxTransfers":0}"#).is_err());
    }
}
