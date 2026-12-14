mod access;
mod ingest;
mod ink;
mod ladder;
mod media;
mod room;
mod settings;
mod store;
mod ui;

use axum::{
    Extension, Router,
    extract::{
        State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use room::Command;
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use store::{Result, Store};
use tokio::sync::{oneshot, watch};

// Per-connection observations only. Never feed these back into playback.
#[derive(Deserialize, serde::Serialize)]
struct ViewerStats {
    rtt: u32,
    lag: Option<i32>,
    generation: u64,
    anchor: Option<u64>,
}

type Stats = BTreeMap<u64, ViewerStats>;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Input {
    Ink {
        entry: u64,
        mark: ink::Mark,
        #[serde(default)]
        color: Option<u32>,
    },
    Join {
        #[serde(default)]
        name: String,
    },
    Rename {
        name: String,
    },
    Leave,
    Report {
        // Malformed optional telemetry must not invalidate the heartbeat.
        stats: Option<serde_json::Value>,
    },
    #[serde(skip)]
    Recheck(String),
    #[serde(skip)]
    Lookup {
        link: String,
        tx: oneshot::Sender<Option<ingest::Lookup>>,
    },
    #[serde(skip)]
    Thumbnail {
        id: u64,
        tx: oneshot::Sender<Option<(ingest::Asset, bool)>>,
    },
    #[serde(skip)]
    Browse {
        collection: ui::Collection,
        tx: oneshot::Sender<ui::Listings>,
    },
    Command(Command),
    SeekStatus {
        request: u64,
        position: u64,
    },
    Ping {
        sent: f64,
        #[serde(default)]
        timing: bool,
    },
    Policy {
        id: String,
        request: u64,
        entry: Option<u64>,
    },
}

struct Event {
    viewer: u64,
    input: Input,
    reply: Option<oneshot::Sender<bool>>,
}

#[derive(Clone)]
struct Service {
    start: Instant,
    origin: String,
    access: access::Access,
    clients: Arc<tokio::sync::Semaphore>,
    transfers: Arc<tokio::sync::Semaphore>,
    sessions: media::Sessions,
    uploads: ingest::upload::Transfers,
    events: mpsc::SyncSender<Event>,
    state: watch::Receiver<String>,
    stats: watch::Receiver<Stats>,
    ink: Arc<ink::Ink>,
}

fn millis(start: Instant) -> u64 {
    start.elapsed().as_millis() as u64
}

fn snapshot(store: &Store, sessions: &media::Sessions) -> String {
    let r = &store.room;
    let s = &r.state;
    let policies = sessions.publish(s.entry, r.current());
    let current = r.current().map(|a| {
        json!({"title":a.title,"fps":a.fps,"stage":a.stage(),"audioOnly":a.audio_only(),"preview":a.preview || (a.on_demand() && !a.partial() && !a.audio_only()),
        "error":a.error,"playable":a.playable(),"partial":a.partial()})
    });
    json!({"type":"state","room":{"generation":s.generation,"entry":s.entry,"position":s.position,
        "revision":s.revision,"playing":s.playing,"current":current},
        "queue":ui::queue(r),"downloads":r.catalog.library.downloads,"duration":r.duration(),"policies":policies,
        "playbackBy":r.playback_by,"anchor":r.anchor,"active":r.active(),"names":r.names()})
    .to_string()
}

fn coordinate(
    mut store: Store,
    start: Instant,
    events: mpsc::Receiver<Event>,
    states: watch::Sender<String>,
    stats: watch::Sender<Stats>,
    sessions: media::Sessions,
    ink: Arc<ink::Ink>,
) -> Result<()> {
    let mut worker = ingest::Worker::default();
    loop {
        let event = match events.recv_timeout(Duration::from_millis(40)) {
            Ok(event) => Some(event),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(_) => return Ok(()),
        };
        let now = millis(start);
        let revision = store.room.state.revision;
        let active = store.room.active();
        let mut viewer = 0;
        let mut reply = None;
        let mut command = None;
        let mut renamed = false;
        if let Some(event) = event {
            viewer = event.viewer;
            reply = event.reply;
            match event.input {
                Input::Join { name } => {
                    store.room.join(viewer, now);
                    renamed = store.room.rename(viewer, &name);
                }
                Input::Rename { name } => renamed = store.room.rename(viewer, &name),
                Input::Leave => store.room.leave(viewer),
                Input::Report { stats: sample } => {
                    store.room.heartbeat(viewer, now);
                    if let Some(sample) = sample
                        && active.contains(&viewer)
                        && let Ok(sample) = serde_json::from_value::<ViewerStats>(sample)
                    {
                        stats.send_modify(|all| {
                            all.insert(viewer, sample);
                        });
                    }
                }
                Input::Lookup { link, tx } => {
                    let _ = tx.send(store.room.catalog.lookup(&link));
                }
                Input::Thumbnail { id, tx } => {
                    let room = &store.room;
                    let asset = room
                        .state
                        .sources
                        .get(&id)
                        .and_then(|key| room.catalog.assets.get(key));
                    let _ = tx.send(
                        asset
                            .filter(|a| room.state.queue.contains(&id) && a.digest.is_some())
                            .map(|a| (a.clone(), room.catalog.library.downloads)),
                    );
                }
                Input::Browse { collection, tx } => {
                    let _ = tx.send(collection.entries(&store.room));
                }
                Input::Recheck(digest) => {
                    let catalog = &mut store.room.catalog;
                    for (key, asset) in &catalog.assets {
                        if asset.digest.as_ref() == Some(&digest) {
                            catalog.checks.insert(key.clone());
                        }
                    }
                }
                Input::Command(cmd) => command = Some(cmd),
                Input::Ink { .. }
                | Input::Ping { .. }
                | Input::SeekStatus { .. }
                | Input::Policy { .. } => unreachable!(),
            }
        }
        worker.poll(&mut store.room.catalog, &store.room.state);
        let ok = store.update(now, viewer, command)?;
        // An idle clock tick or heartbeat shouldn't serialize the whole queue.
        let current = store.room.active();
        if active != current {
            stats.send_modify(|all| all.retain(|id, _| current.contains(id)));
        }
        if revision != store.room.state.revision || renamed || active != current {
            ink.sync(store.room.state.entry, current);
            states.send_replace(snapshot(&store, &sessions));
        }
        if let Some(reply) = reply {
            let _ = reply.send(ok);
        }
    }
}

async fn thumbnail(
    State(service): State<Service>,
    axum::extract::Path(id): axum::extract::Path<u64>,
) -> std::result::Result<impl IntoResponse, StatusCode> {
    let (tx, rx) = oneshot::channel();
    service
        .events
        .try_send(Event {
            viewer: 0,
            input: Input::Thumbnail { id, tx },
            reply: None,
        })
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let (asset, downloads) = rx
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let image = ingest::thumbnail(asset, downloads)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    Ok(([("content-type", "image/jpeg")], image))
}

async fn metadata(
    State(service): State<Service>,
    link: String,
) -> std::result::Result<axum::response::Html<String>, StatusCode> {
    let (tx, rx) = oneshot::channel();
    service
        .events
        .try_send(Event {
            viewer: 0,
            input: Input::Lookup { link, tx },
            reply: None,
        })
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let lookup = rx
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .ok_or(StatusCode::BAD_REQUEST)?;
    let info = match lookup {
        ingest::Lookup::Cached(info) => info,
        ingest::Lookup::Fetch(url) => {
            // Hold the permit until the subprocess exits, even if the browser
            // edits the URL or disconnects while the lookup is in flight.
            static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
            let slot = SLOTS
                .try_acquire()
                .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
            tokio::task::spawn_blocking(move || {
                let _slot = slot;
                ingest::fetch_metadata(&url)
            })
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
            .map_err(|_| StatusCode::BAD_GATEWAY)?
        }
    };
    Ok(axum::response::Html(ui::metadata(info)))
}

// Fetch on demand so a large library or removal history doesn't travel
// with every playback update. Sort and render outside the room writer.
async fn browse(
    State(service): State<Service>,
    axum::extract::Path(collection): axum::extract::Path<ui::Collection>,
) -> std::result::Result<axum::response::Html<String>, StatusCode> {
    let (tx, rx) = oneshot::channel();
    service
        .events
        .try_send(Event {
            viewer: 0,
            input: Input::Browse { collection, tx },
            reply: None,
        })
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let entries = rx.await.map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(axum::response::Html(collection.render(entries)))
}

async fn upgrade(
    Extension(identity): Extension<access::Session>,
    ws: WebSocketUpgrade,
    State(service): State<Service>,
) -> Response {
    let Ok(slot) = service.clients.clone().try_acquire_owned() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_frame_size(4096)
        .max_message_size(4096)
        .on_upgrade(move |socket| async move {
            let _slot = slot;
            session(socket, service, identity).await
        })
}

async fn send(socket: &mut WebSocket, data: String) -> bool {
    matches!(
        tokio::time::timeout(
            Duration::from_secs(3),
            socket.send(Message::Text(data.into()))
        )
        .await,
        Ok(Ok(()))
    )
}

async fn session(mut socket: WebSocket, mut service: Service, identity: access::Session) {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let viewer = NEXT.fetch_add(1, Ordering::Relaxed);
    let bytes = Arc::new(AtomicU64::new(0));
    let mut recheck = tokio::time::interval(Duration::from_secs(1));
    recheck.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let hello = json!({"type":"hello","viewer":viewer,"private":service.access.private()});
    if !send(&mut socket, hello.to_string()).await {
        return;
    }
    let mut marks: Option<tokio::sync::broadcast::Receiver<String>> = None;
    let mut window = Instant::now();
    let mut marks_sent = 0;
    service.state.mark_changed();
    loop {
        tokio::select! {
            _ = recheck.tick(), if service.access.private() => {
                if !service.access.active(identity).await {break;}
            }
            update = async { marks.as_mut().unwrap().recv().await }, if marks.is_some() => {
                let data = match update {
                    Ok(data) => data,
                    Err(_) => {
                        let (board, fresh) = service.ink.subscribe();
                        marks = Some(fresh);
                        board
                    }
                };
                if !send(&mut socket, data).await { break; }
            }
            changed = service.state.changed() => {
                if changed.is_err() || !service.access.active(identity).await { break; }
                let state = service.state.borrow_and_update().clone();
                if !send(&mut socket,state).await { break; }
                // Lobby tabs should not download live pointers or retained ink.
                if !service.ink.active(viewer) {
                    marks = None;
                } else if marks.is_none() {
                    let (board, fresh) = service.ink.subscribe();
                    marks = Some(fresh);
                    if !send(&mut socket,board).await { break; }
                }
            }
            message = socket.recv() => {
                let Some(Ok(message)) = message else { break };
                let Message::Text(data) = message else {
                    if matches!(message,Message::Close(_)) { break; }
                    continue;
                };
                let Ok(input) = serde_json::from_str::<Input>(&data) else { continue };
                if let Input::Ink {entry, mark, color} = input {
                    // Presence is disposable. Bound fan-out and rely on the
                    // periodic session recheck rather than querying SQLite per point.
                    if window.elapsed() >= Duration::from_secs(1) {
                        window = Instant::now();
                        marks_sent = 0;
                    }
                    if marks_sent < 80 {
                        service.ink.publish(viewer, identity, entry, mark, color);
                        marks_sent += 1;
                    }
                    continue;
                }
                if !service.access.active(identity).await {break;}
                if let Input::Policy{id,request,entry} = input {
                    let url=service.sessions.select(viewer,identity,entry,&id,bytes.clone());
                    let policy=json!({"type":"policy","request":request,"id":id,"url":url});
                    if !send(&mut socket,policy.to_string()).await {break;}
                    continue;
                }
                if let Input::SeekStatus{request,position} = input {
                    let job = service.sessions.progress(viewer,position);
                    let reply=json!({"type":"seek_status","request":request,"job":job});
                    if !send(&mut socket,reply.to_string()).await {break;}
                    continue;
                }
                if let Input::Ping{sent,timing} = input {
                    let mut pong = json!({"type":"pong","sent":sent,"now":millis(service.start),"bytes":bytes.load(Ordering::Relaxed)});
                    if timing {
                        pong["stats"] = json!(&*service.stats.borrow());
                    }
                    if !send(&mut socket,pong.to_string()).await { break; }
                    continue;
                }
                let op = match &input { Input::Command(cmd) => Some(cmd.op.clone()), _=>None };
                let (tx,rx) = oneshot::channel();
                if service.events.try_send(Event{viewer,input,reply:Some(tx)}).is_err() { break; }
                let Ok(ok) = rx.await else { break };
                if op.is_some() || !ok {
                    if !service.access.active(identity).await {break;}
                    // Do not consume a pending membership change here: the
                    // state branch also manages the viewer's ink subscription.
                    let state = service.state.borrow().clone();
                    if !send(&mut socket,state).await { break; }
                    let ack = json!({"type":"ack","op":op,"ok":ok});
                    if !send(&mut socket,ack.to_string()).await { break; }
                }
            }
        }
    }
    service.sessions.remove(viewer);
    let _ = service.events.try_send(Event {
        viewer,
        input: Input::Leave,
        reply: None,
    });
}

#[tokio::main]
async fn main() -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, FileTypeExt, PermissionsExt};
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let demo = args == ["demo"];
    let configured = std::env::var("WATCH_ORIGIN").ok();
    if demo && configured.is_some() {
        return Err("Unset WATCH_ORIGIN to run an isolated demo".into());
    }
    let private_origin = if demo {
        None
    } else {
        Some(access::origin(configured.as_deref().ok_or(
            "Set WATCH_ORIGIN to your HTTPS origin or run watch-party demo on loopback",
        )?)?)
    };
    let admin = !demo && !args.is_empty();
    // Revocation must work even when a configured media mount is offline.
    let settings = if admin {
        settings::Settings::default()
    } else {
        settings::Settings::load()?
    };
    let library = if admin {
        ingest::Library::default()
    } else {
        ingest::Library::open(
            std::env::var_os("WATCH_LIBRARY")
                .map(Into::into)
                .or_else(|| settings.library.clone()),
            settings.youtube.unwrap_or(true),
        )?
    };
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(".watch-party")?;
    if fs::symlink_metadata(".watch-party")?
        .file_type()
        .is_symlink()
    {
        return Err("State directory cannot be a symlink".into());
    }
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(".watch-party/room.lock")?;
    let private_db = std::path::Path::new(access::DATABASE);
    if !admin || !private_db.try_exists()? {
        lock.try_lock()?;
    }
    if !demo
        && !private_db.try_exists()?
        && std::path::Path::new(".watch-party/room.sqlite").try_exists()?
    {
        return Err("Use a fresh directory for private sharing, not an existing demo room".into());
    }
    if demo && private_db.try_exists()? {
        return Err("Private state cannot run in demo mode. Use a separate directory.".into());
    }
    fs::set_permissions(".watch-party", fs::Permissions::from_mode(0o700))?;
    let database = private_origin.as_deref().map(access::open).transpose()?;
    if admin {
        return access::admin(database.unwrap(), private_origin.as_deref().unwrap(), &args);
    }
    enum Listener {
        Local(tokio::net::TcpListener),
        Private(tokio::net::UnixListener),
    }
    let (origin, listener) = if let Some(origin) = private_origin {
        let path = std::path::PathBuf::from(
            std::env::var_os("WATCH_SOCKET").unwrap_or_else(|| ".watch-party/http.sock".into()),
        );
        if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_socket()) {
            match tokio::net::UnixStream::connect(&path).await {
                Ok(_) => return Err("Private socket already in use".into()),
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                    fs::remove_file(&path)?
                }
                Err(e) => return Err(e.into()),
            }
        }
        let socket = tokio::net::UnixListener::bind(&path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o660))?;
        (origin, Listener::Private(socket))
    } else {
        let port = std::env::var("WATCH_PORT")
            .unwrap_or_else(|_| "3781".into())
            .parse::<u16>()?;
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
        let origin = format!("http://{}", listener.local_addr()?);
        (origin, Listener::Local(listener))
    };
    ingest::configure_workers(!demo, !library.files.is_empty() || library.downloads)?;
    ingest::init(settings.reserve_mb)?;
    let mut store = Store::open(rusqlite::Connection::open(".watch-party/room.sqlite")?)?;
    store.room.catalog.library = library;
    let sessions = media::Sessions::default();
    let (states, state) = watch::channel(snapshot(&store, &sessions));
    let (samples, stats) = watch::channel(Stats::new());
    let (events, rx) = mpsc::sync_channel(256);
    let start = Instant::now();
    let media = sessions.clone();
    let ink = Arc::new(ink::Ink::default());
    ink.sync(store.room.state.entry, store.room.active());
    let board = ink.clone();
    let writer = tokio::task::spawn_blocking(move || {
        coordinate(store, start, rx, states, samples, media, board)
    });
    let service = Service {
        access: access::Access::new(database),
        origin: origin.clone(),
        uploads: ingest::upload::Transfers::new(),
        sessions,
        start,
        events,
        ink,
        state,
        stats,
        clients: Arc::new(tokio::sync::Semaphore::new(
            settings.max_clients.map_or(32, |n| usize::from(n.get())),
        )),
        transfers: Arc::new(tokio::sync::Semaphore::new(
            settings.max_transfers.map_or(24, |n| usize::from(n.get())),
        )),
    };
    let mut app = Router::new()
        .route("/", get(ui::page))
        .route(
            "/scripts/{name}",
            get(
                |axum::extract::Path(name): axum::extract::Path<String>| async move {
                    static SCRIPTS: include_dir::Dir<'_> =
                        include_dir::include_dir!("$OUT_DIR/scripts");
                    let file = SCRIPTS.get_file(name).ok_or(StatusCode::NOT_FOUND)?;
                    Ok::<_, StatusCode>(([("content-type", "text/javascript")], file.contents()))
                },
            ),
        )
        .route(
            "/style.css",
            get(|| async {
                (
                    [("content-type", "text/css")],
                    format!(
                        "{}\n{}",
                        bluth_ui::STYLESHEET,
                        include_str!("../web/style.css")
                    ),
                )
            }),
        )
        .route("/browse/{collection}", get(browse))
        .route(
            "/metadata",
            post(metadata).layer(axum::extract::DefaultBodyLimit::max(2048)),
        )
        .route("/upload", post(ingest::upload::receive))
        .route("/room", get(upgrade))
        .route("/thumbnail/{id}", get(thumbnail))
        .route(
            "/fixture.jpg",
            get(|| async {
                (
                    [("content-type", "image/jpeg")],
                    include_bytes!(concat!(env!("OUT_DIR"), "/fixture.jpg")).as_slice(),
                )
            }),
        )
        .route("/hls/{viewer}/{version}/{*path}", get(media::serve))
        .route("/session", get(|| async { StatusCode::NO_CONTENT }));
    if service.access.private() {
        app = app
            .route("/invite", get(ui::page))
            .route(
                "/invite.css",
                get(|| async {
                    (
                        [("content-type", "text/css")],
                        include_str!("../web/invite.css"),
                    )
                }),
            )
            .route(
                "/invite.js",
                get(|| async {
                    (
                        [("content-type", "text/javascript")],
                        include_str!(concat!(env!("OUT_DIR"), "/invite.js")),
                    )
                }),
            )
            .route(
                "/session",
                post(access::exchange).layer(axum::extract::DefaultBodyLimit::max(512)),
            )
            .route("/logout", post(access::logout));
    }
    let app = app
        .layer(axum::middleware::from_fn_with_state(
            service.clone(),
            access::guard,
        ))
        .with_state(service);
    println!("Watch Party: {origin}");
    let serve = async move {
        match listener {
            Listener::Local(tcp) => axum::serve(tcp, app).await,
            Listener::Private(unix) => axum::serve(unix, app).await,
        }
    };
    tokio::select! {
        result = serve => result?,
        result = writer => result??,
    }
    Ok(())
}
