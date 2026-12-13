use super::*;

#[test]
fn ladder_only_advertises_complete_allowed_tracks() {
    let sessions = Sessions::default();
    let bytes = Arc::new(AtomicU64::default());
    assert_eq!(POLICIES.len(), 8);
    for (i, policy) in POLICIES.iter().enumerate() {
        let version = i as u64 + 1;
        let path = sessions
            .select(
                1,
                crate::access::Session(0),
                None,
                &policy.id,
                bytes.clone(),
            )
            .unwrap();
        assert_eq!(
            Some(path),
            sessions.select(
                1,
                crate::access::Session(0),
                None,
                &policy.id,
                bytes.clone()
            )
        );
        let s = sessions.lookup(1, version).unwrap();
        assert!(sessions.lookup(1, version - 1).is_none());
        assert!(s.file("audio/index.m3u8").is_some());
        for (_, h, _) in VIDEO {
            let allowed = policy.id == "auto" || policy.id.parse::<u32>().unwrap_or(0) >= h;
            assert_eq!(
                policy.master.contains(&format!("\n{h}/index.m3u8")),
                allowed
            );
            assert_eq!(s.file(&format!("{h}/init.mp4")).is_some(), allowed);
            assert_eq!(s.file(&format!("{h}/0.m4s")).is_some(), allowed);
        }
        for track in &policy.tracks {
            let (manifest, _) = s.file(&format!("{track}/index.m3u8")).unwrap();
            let text = std::str::from_utf8(&manifest).unwrap();
            assert!(text.contains("#EXT-X-ENDLIST"));
            let mut duration = 0.;
            for line in text.lines() {
                if let Some(seconds) = line.strip_prefix("#EXTINF:") {
                    duration += seconds.trim_end_matches(',').parse::<f64>().unwrap();
                } else if !line.starts_with('#') {
                    assert!(!s.file(&format!("{track}/{line}")).unwrap().0.is_empty());
                }
            }
            assert!((duration - 60.).abs() < 0.04);
        }
    }
    assert!(
        sessions
            .select(1, crate::access::Session(0), None, "bogus", bytes)
            .is_none()
    );
    sessions.remove(1);
    assert!(sessions.lookup(1, 8).is_none());
}

#[tokio::test]
async fn ranges_and_meter_are_connection_local() {
    let sessions = Sessions::default();
    let count = Arc::new(AtomicU64::default());
    sessions.select(1, crate::access::Session(0), None, "audio", count.clone());
    sessions.select(2, crate::access::Session(0), None, "720", Arc::default());
    let s = sessions.lookup(1, 1).unwrap();
    assert!(s.file("720/index.m3u8").is_none());
    assert!(
        sessions
            .lookup(2, 1)
            .unwrap()
            .file("720/index.m3u8")
            .is_some()
    );
    let mut headers = HeaderMap::new();
    headers.insert(header::RANGE, "bytes=10-29".parse().unwrap());
    let (data, mime) = s.file("audio/0.m4s").unwrap();
    let response = s.response(data.clone(), mime, &headers);
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "private, no-store"
    );
    assert_eq!(count.load(Ordering::Relaxed), 0);
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        data.slice(10..30)
    );
    assert_eq!(count.load(Ordering::Relaxed), 20);
    headers.insert(header::RANGE, "bytes=9999999-".parse().unwrap());
    assert_eq!(
        range(data, &headers).status(),
        StatusCode::RANGE_NOT_SATISFIABLE
    );
}
