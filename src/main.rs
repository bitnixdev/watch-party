mod ingest;
mod ladder;
mod media;
mod room;
mod store;
mod ui;

use axum::{
    Router,
    extract::{
        State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
};
use room::{Command, Report};
use serde::Deserialize;
use serde_json::json;
use std::{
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

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Input {
    Join,
    Leave,
    Report(Report),
    #[serde(skip)]
    Recheck(String),
    Command(Command),
    Ping {
        sent: f64,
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
    sessions: media::Sessions,
    events: mpsc::SyncSender<Event>,
    state: watch::Receiver<String>,
}

fn millis(start: Instant) -> u64 {
    start.elapsed().as_millis() as u64
}

fn snapshot(store: &Store, sessions: &media::Sessions) -> String {
    let r = &store.room;
    let s = &r.state;
    let recent = s.history.iter().rev().take(12).copied().collect::<Vec<_>>();
    let entries = s
        .queue
        .iter()
        .chain(&recent)
        .filter_map(|id| {
            let key = s.sources.get(id)?;
            Some((id.to_string(), r.catalog.assets.get(key)?.summary()))
        })
        .collect::<serde_json::Map<_, _>>();
    let policies = sessions.publish(s.entry, r.current());
    let lib = &r.catalog.library;
    let library = lib
        .files
        .iter()
        .map(|(id, path)| json!({"id":id,"title":ingest::title(path)}))
        .collect::<Vec<_>>();
    json!({"type":"state","room":{"queue":s.queue,"generation":s.generation,"entry":s.entry,"position":s.position,
        "revision":s.revision,"playing":s.playing,"entries":entries,"recent":recent},
        "library":library,"youtube":lib.proxy.is_some(),"duration":r.duration(),"policies":policies,
        "anchor":r.anchor,"barrier":r.barrier,
           "active":r.active(),"waiting":if r.anchor.is_none() { r.waiting() } else { vec![] }})
    .to_string()
}

fn coordinate(
    mut store: Store,
    start: Instant,
    events: mpsc::Receiver<Event>,
    states: watch::Sender<String>,
    sessions: media::Sessions,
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
        let waiting = store.room.waiting();
        let mut viewer = 0;
        let mut reply = None;
        let mut command = None;
        if let Some(event) = event {
            viewer = event.viewer;
            reply = event.reply;
            match event.input {
                Input::Join => store.room.join(viewer, now),
                Input::Leave => store.room.leave(viewer),
                Input::Report(r) => store.room.report(viewer, r, now),
                Input::Recheck(digest) => {
                    let catalog = &mut store.room.catalog;
                    for (key, asset) in &catalog.assets {
                        if asset.digest.as_ref() == Some(&digest) {
                            catalog.checks.insert(key.clone());
                        }
                    }
                }
                Input::Command(cmd) => command = Some(cmd),
                Input::Ping { .. } | Input::Policy { .. } => unreachable!(),
            }
        }
        worker.poll(&mut store.room.catalog, &store.room.state);
        let ok = store.update(now, viewer, command)?;
        // An idle clock tick or heartbeat shouldn't serialize the whole queue.
        if revision != store.room.state.revision
            || active != store.room.active()
            || (store.room.anchor.is_none() && waiting != store.room.waiting())
        {
            states.send_replace(snapshot(&store, &sessions));
        }
        if let Some(reply) = reply {
            let _ = reply.send(ok);
        }
    }
}

async fn upgrade(
    headers: HeaderMap,
    ws: WebSocketUpgrade,
    State(service): State<Service>,
) -> Response {
    if headers.get("origin").and_then(|v| v.to_str().ok()) != Some(service.origin.as_str()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    ws.max_message_size(4096)
        .on_upgrade(move |socket| session(socket, service))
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

async fn session(mut socket: WebSocket, mut service: Service) {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let viewer = NEXT.fetch_add(1, Ordering::Relaxed);
    let bytes = Arc::new(AtomicU64::new(0));
    let hello = json!({"type":"hello","viewer":viewer});
    if !send(&mut socket, hello.to_string()).await {
        return;
    }
    service.state.mark_changed();
    loop {
        tokio::select! {
            changed = service.state.changed() => {
                if changed.is_err() { break; }
                let state = service.state.borrow_and_update().clone();
                if !send(&mut socket,state).await { break; }
            }
            message = socket.recv() => {
                let Some(Ok(message)) = message else { break };
                let Message::Text(data) = message else {
                    if matches!(message,Message::Close(_)) { break; }
                    continue;
                };
                let Ok(input) = serde_json::from_str::<Input>(&data) else { continue };
                if let Input::Policy{id,request,entry} = input {
                    let url=service.sessions.select(viewer,entry,&id,bytes.clone());
                    let policy=json!({"type":"policy","request":request,"id":id,"url":url});
                    if !send(&mut socket,policy.to_string()).await {break;}
                    continue;
                }
                if let Input::Ping{sent} = input {
                    let pong = json!({"type":"pong","sent":sent,"now":millis(service.start),"bytes":bytes.load(Ordering::Relaxed)});
                    if !send(&mut socket,pong.to_string()).await { break; }
                    continue;
                }
                let op = match &input { Input::Command(cmd) => Some(cmd.op.clone()), _=>None };
                let (tx,rx) = oneshot::channel();
                if service.events.try_send(Event{viewer,input,reply:Some(tx)}).is_err() { break; }
                let Ok(ok) = rx.await else { break };
                if op.is_some() || !ok {
                    // Publish the authoritative result before unlocking this action.
                    let state = service.state.borrow_and_update().clone();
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
    let port = std::env::var("WATCH_PORT")
        .unwrap_or_else(|_| "3781".into())
        .parse::<u16>()?;
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let library = ingest::Library::open(
        std::env::var_os("WATCH_LIBRARY").map(Into::into),
        std::env::var("WATCH_YOUTUBE_PROXY").ok(),
    )?;
    fs::create_dir_all(".watch-party")?;
    let lock = fs::File::create(".watch-party/room.lock")?;
    lock.try_lock()?;
    ingest::init()?;
    let mut store = Store::open(rusqlite::Connection::open(".watch-party/room.sqlite")?)?;
    store.room.catalog.library = library;
    let sessions = media::Sessions::default();
    let (states, state) = watch::channel(snapshot(&store, &sessions));
    let (events, rx) = mpsc::sync_channel(256);
    let start = Instant::now();
    let media = sessions.clone();
    let writer = tokio::task::spawn_blocking(move || coordinate(store, start, rx, states, media));
    let app = Router::new()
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
        .route("/room", get(upgrade))
        .route("/hls/{viewer}/{version}/{*path}", get(media::serve))
        .with_state(Service {
            origin: origin.clone(),
            sessions,
            start,
            events,
            state,
        });
    println!("Watch Party: {origin}");
    tokio::select! {
        result = axum::serve(listener,app).into_future() => result?,
        result = writer => result??,
    }
    Ok(())
}
