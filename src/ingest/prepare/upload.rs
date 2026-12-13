use super::*;
use crate::{
    Event, Input, Service,
    access::Session,
    room::{Action, Command},
};
use axum::{
    Extension,
    body::Body,
    extract::State,
    http::{HeaderMap, StatusCode as Status},
};
use http_body_util::BodyExt;
use tokio::{
    io::AsyncWriteExt,
    sync::{Semaphore, oneshot},
};

pub async fn receive(
    State(service): State<Service>,
    Extension(session): Extension<Session>,
    headers: HeaderMap,
    mut body: Body,
) -> std::result::Result<Status, Status> {
    static SLOTS: Semaphore = Semaphore::const_new(2);
    let permit = SLOTS.try_acquire().map_err(|_| Status::TOO_MANY_REQUESTS)?;
    let name = headers
        .get("x-upload-name")
        .and_then(|value| url::form_urlencoded::parse(value.as_bytes()).next())
        .map(|(name, _)| name.into_owned())
        .ok_or(Status::BAD_REQUEST)?;
    let size: u64 = headers
        .get("content-length")
        .and_then(|h| h.to_str().ok()?.parse().ok())
        .ok_or(Status::LENGTH_REQUIRED)?;
    if size > 16 << 30 {
        return Err(Status::PAYLOAD_TOO_LARGE);
    }
    if !space_for(size) {
        return Err(Status::INSUFFICIENT_STORAGE);
    }
    let tmp = tempfile::Builder::new()
        .prefix("prepare-")
        .tempdir_in(".watch-party/work")
        .map_err(|_| Status::INSUFFICIENT_STORAGE)?;
    let staged = tmp.path().join("source");
    let file = tokio::fs::File::create(&staged)
        .await
        .map_err(|_| Status::INSUFFICIENT_STORAGE)?;
    let mut out = tokio::io::BufWriter::with_capacity(256 * 1024, file);
    let mut hash = Sha256::new();
    let mut remaining = size;
    let mut checked = size;
    while let Some(frame) = tokio::time::timeout(Duration::from_secs(60), body.frame())
        .await
        .map_err(|_| Status::REQUEST_TIMEOUT)?
    {
        let Ok(bytes) = frame.map_err(|_| Status::BAD_REQUEST)?.into_data() else {
            continue;
        };
        remaining = remaining
            .checked_sub(bytes.len() as u64)
            .ok_or(Status::BAD_REQUEST)?;
        if checked - remaining >= 8 << 20 {
            if !space_for(checked) {
                return Err(Status::INSUFFICIENT_STORAGE);
            }
            checked = remaining;
        }
        hash.update(&bytes);
        out.write_all(&bytes)
            .await
            .map_err(|_| Status::INSUFFICIENT_STORAGE)?;
    }
    if remaining != 0 {
        return Err(Status::BAD_REQUEST);
    }
    out.flush()
        .await
        .map_err(|_| Status::INSUFFICIENT_STORAGE)?;
    drop(out);
    let digest = hex::encode(hash.finalize());
    let (mut asset, tmp, permit) = tokio::task::spawn_blocking(move || {
        let mut asset = Asset::new(Source::Upload, crate::ingest::title(Path::new(&name)));
        probe(&mut asset, &staged, 60).map_err(|_| Status::UNSUPPORTED_MEDIA_TYPE)?;
        Ok::<_, Status>((asset, tmp, permit))
    })
    .await
    .map_err(|_| Status::INTERNAL_SERVER_ERROR)??;
    if !service.access.active(session).await {
        return Err(Status::UNAUTHORIZED);
    }
    let (tx, rx) = oneshot::channel();
    // Publish and hand off together, even if the HTTP client disconnects.
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let dest = original(&digest);
        if let Err(err) = fs::hard_link(tmp.path().join("source"), dest)
            && err.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(Status::INSUFFICIENT_STORAGE);
        }
        asset.digest = Some(digest);
        reconcile(&mut asset);
        let command = Command {
            op: crate::access::token().map_err(|_| Status::INTERNAL_SERVER_ERROR)?,
            entry: None,
            generation: 0,
            action: Action::Upload(Box::new(asset)),
        };
        service
            .events
            .send(Event {
                viewer: 0,
                input: Input::Command(command),
                reply: Some(tx),
            })
            .map_err(|_| Status::SERVICE_UNAVAILABLE)
    })
    .await
    .map_err(|_| Status::INTERNAL_SERVER_ERROR)??;
    if !rx.await.unwrap_or(false) {
        return Err(Status::SERVICE_UNAVAILABLE);
    }
    Ok(Status::CREATED)
}
