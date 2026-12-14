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
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
    time::Instant,
};
use tokio::sync::{Mutex, Semaphore, oneshot};

const CHUNK: usize = 4 << 20;
const RETENTION: Duration = Duration::from_secs(3600);

struct Partial {
    tmp: TempDir,
    hash: Sha256,
    offset: u64,
    touched: Instant,
}

#[derive(Default)]
struct Registry {
    pending: HashMap<(i64, String), Arc<Mutex<Partial>>>,
    // Answer a retry after the final acknowledgement was lost without
    // keeping the staging file or requiring the entire upload again.
    completed: VecDeque<String>,
}

#[derive(Clone, Default)]
pub struct Transfers(Arc<Mutex<Registry>>);

impl Transfers {
    pub fn new() -> Self {
        let uploads = Self::default();
        let pending = uploads.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(60)).await;
                let expired: Vec<_> = pending
                    .0
                    .lock()
                    .await
                    .pending
                    .extract_if(|_, part| {
                        Arc::get_mut(part)
                            .is_some_and(|p| p.get_mut().touched.elapsed() >= RETENTION)
                    })
                    .collect();
                if !expired.is_empty() {
                    tokio::task::spawn_blocking(move || drop(expired));
                }
            }
        });
        uploads
    }

    async fn open(
        &self,
        key: &(i64, String),
        offset: u64,
    ) -> std::result::Result<Option<Arc<Mutex<Partial>>>, Status> {
        let mut registry = self.0.lock().await;
        if registry.completed.iter().any(|done| done == &key.1) {
            return Ok(None);
        }
        let pending = &mut registry.pending;
        if let Some(part) = pending.get(key) {
            return Ok(Some(part.clone()));
        }
        if offset != 0 {
            return Err(Status::GONE);
        }
        if pending.len() >= 128 || pending.keys().filter(|k| k.0 == key.0).count() >= 16 {
            return Err(Status::TOO_MANY_REQUESTS);
        }
        let tmp = tempfile::Builder::new()
            .prefix("prepare-")
            .tempdir_in(".watch-party/work")
            .map_err(|_| Status::INSUFFICIENT_STORAGE)?;
        let part = Arc::new(Mutex::new(Partial {
            tmp,
            hash: Sha256::new(),
            offset: 0,
            touched: Instant::now(),
        }));
        pending.insert(key.clone(), part.clone());
        Ok(Some(part))
    }
}

pub async fn receive(
    State(service): State<Service>,
    Extension(session): Extension<Session>,
    headers: HeaderMap,
    mut body: Body,
) -> std::result::Result<Status, Status> {
    static SLOTS: Semaphore = Semaphore::const_new(2);
    let permit = tokio::time::timeout(Duration::from_secs(30), SLOTS.acquire())
        .await
        .map_err(|_| Status::TOO_MANY_REQUESTS)?
        .expect("upload slots never close");
    let header = |key: &str| {
        headers
            .get(key)
            .and_then(|h| h.to_str().ok())
            .ok_or(Status::BAD_REQUEST)
    };
    let number = |key| header(key)?.parse::<u64>().map_err(|_| Status::BAD_REQUEST);
    let name = url::form_urlencoded::parse(header("x-upload-name")?.as_bytes())
        .next()
        .map(|(name, _)| name.into_owned())
        .ok_or(Status::BAD_REQUEST)?;
    let id = header("x-upload-id")?;
    let size = number("x-upload-size")?;
    let offset = number("x-upload-offset")?;
    if size > 16 << 30 {
        return Err(Status::PAYLOAD_TOO_LARGE);
    }
    if offset >= size || !offset.is_multiple_of(CHUNK as u64) || id.len() != 36 {
        return Err(Status::BAD_REQUEST);
    }
    let length = (size - offset).min(CHUNK as u64);
    if number("content-length")? != length {
        return Err(Status::BAD_REQUEST);
    }
    let key = (
        session.0,
        crate::ingest::hash(format!("upload:{}:{id}:{size}:{name}", session.0).as_bytes()),
    );
    if !space_for(size - offset) {
        return Err(Status::INSUFFICIENT_STORAGE);
    }
    // Don't advance the checkpoint for a request interrupted mid-chunk.
    let mut bytes = Vec::with_capacity(length as usize);
    while let Some(frame) = tokio::time::timeout(Duration::from_secs(60), body.frame())
        .await
        .map_err(|_| Status::REQUEST_TIMEOUT)?
    {
        if let Ok(data) = frame.map_err(|_| Status::BAD_REQUEST)?.into_data() {
            if bytes.len() + data.len() > length as usize {
                return Err(Status::BAD_REQUEST);
            }
            bytes.extend_from_slice(&data);
        }
    }
    if bytes.len() as u64 != length {
        return Err(Status::BAD_REQUEST);
    }
    let Some(part) = service.uploads.open(&key, offset).await? else {
        return Ok(Status::CREATED);
    };
    let mut part = part.try_lock_owned().map_err(|_| Status::CONFLICT)?;
    if offset > part.offset {
        return Err(Status::CONFLICT);
    }
    let (part, permit) = tokio::task::spawn_blocking(move || {
        part.touched = Instant::now();
        // Replaying the last chunk after a lost acknowledgement is harmless.
        if offset == part.offset {
            File::options()
                .create(true)
                .truncate(false)
                .write(true)
                .open(part.tmp.path().join("source"))
                .and_then(|f| f.write_all_at(&bytes, offset))
                .map_err(|_| Status::INSUFFICIENT_STORAGE)?;
            part.hash.update(&bytes);
            part.offset += length;
        }
        Ok::<_, Status>((part, permit))
    })
    .await
    .map_err(|_| Status::INTERNAL_SERVER_ERROR)??;
    if offset + length < size {
        return Ok(Status::NO_CONTENT);
    }
    // Keep the final handoff alive even if the response is lost.
    tokio::spawn(async move {
        let result = finish(&service, session, &key.1, name, &part).await;
        if matches!(result, Ok(_) | Err(Status::UNSUPPORTED_MEDIA_TYPE)) {
            let mut registry = service.uploads.0.lock().await;
            registry.pending.remove(&key);
            if result.is_ok() {
                registry.completed.push_front(key.1);
                registry.completed.truncate(128);
            }
        }
        drop(permit);
        result
    })
    .await
    .map_err(|_| Status::INTERNAL_SERVER_ERROR)?
}

async fn finish(
    service: &Service,
    session: Session,
    key: &str,
    name: String,
    part: &Partial,
) -> std::result::Result<Status, Status> {
    let digest = hex::encode(part.hash.clone().finalize());
    let staged = part.tmp.path().join("source");
    let (mut asset, staged) = tokio::task::spawn_blocking(move || {
        let mut asset = Asset::new(Source::Upload, crate::ingest::title(Path::new(&name)));
        probe(&mut asset, &staged, 60).map_err(|_| Status::UNSUPPORTED_MEDIA_TYPE)?;
        Ok::<_, Status>((asset, staged))
    })
    .await
    .map_err(|_| Status::INTERNAL_SERVER_ERROR)??;
    if !service.access.active(session).await {
        return Err(Status::UNAUTHORIZED);
    }
    let (tx, rx) = oneshot::channel();
    let events = service.events.clone();
    let op = format!("upload:{key}");
    tokio::task::spawn_blocking(move || {
        let dest = original(&digest);
        if let Err(err) = fs::hard_link(staged, dest)
            && err.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(Status::INSUFFICIENT_STORAGE);
        }
        asset.digest = Some(digest);
        reconcile(&mut asset);
        let command = Command {
            op,
            entry: None,
            generation: 0,
            action: Action::Upload(Box::new(asset)),
        };
        events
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
