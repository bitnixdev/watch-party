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
use room::{Command, DURATION, Report};
use serde::Deserialize;
use serde_json::json;
use std::{
    fs,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use store::{Result, Store};
use tokio::sync::{oneshot, watch};
use tower_http::services::ServeFile;

const ADDRESS: &str = "127.0.0.1:3781";
const FIXTURE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fixture.mp4"));

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Input {
    Join,
    Leave,
    Report(Report),
    Command(Command),
    Ping { sent: f64 },
}

struct Event {
    viewer: u64,
    input: Input,
    reply: Option<oneshot::Sender<bool>>,
}

#[derive(Clone)]
struct Service {
    start: Instant,
    events: mpsc::SyncSender<Event>,
    state: watch::Receiver<String>,
}

fn millis(start: Instant) -> u64 {
    start.elapsed().as_millis() as u64
}

fn snapshot(store: &Store) -> String {
    let r = &store.room;
    json!({"type":"state","room":r.state,"anchor":r.anchor,"barrier":r.barrier,
           "active":r.active(),"waiting":if r.anchor.is_none() { r.waiting() } else { vec![] }})
    .to_string()
}

fn coordinate(
    mut store: Store,
    start: Instant,
    events: mpsc::Receiver<Event>,
    states: watch::Sender<String>,
) -> Result<()> {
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
                Input::Command(cmd) => command = Some(cmd),
                Input::Ping { .. } => unreachable!(),
            }
        }
        let ok = store.update(now, viewer, command)?;
        // An idle clock tick or heartbeat shouldn't serialize the whole queue.
        if revision != store.room.state.revision
            || active != store.room.active()
            || (store.room.anchor.is_none() && waiting != store.room.waiting())
        {
            states.send_replace(snapshot(&store));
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
    if headers.get("origin").and_then(|v| v.to_str().ok()) != Some(&format!("http://{ADDRESS}")) {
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
    let hello = json!({"type":"hello","viewer":viewer,"duration":DURATION,"bytes":FIXTURE.len()});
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
                if let Input::Ping{sent} = input {
                    let pong = json!({"type":"pong","sent":sent,"now":millis(service.start)});
                    if !send(&mut socket,pong.to_string()).await { break; }
                    continue;
                }
                let op = match &input { Input::Command(cmd) => Some(cmd.op.clone()), _=>None };
                let (tx,rx) = oneshot::channel();
                if service.events.try_send(Event{viewer,input,reply:Some(tx)}).is_err() { break; }
                let Ok(ok) = rx.await else { break };
                if op.is_some() || !ok {
                    let ack = json!({"type":"ack","op":op,"ok":ok});
                    if !send(&mut socket,ack.to_string()).await { break; }
                    service.state.mark_changed();
                }
            }
        }
    }
    let _ = service.events.try_send(Event {
        viewer,
        input: Input::Leave,
        reply: None,
    });
}

#[tokio::main]
async fn main() -> Result<()> {
    let listener = tokio::net::TcpListener::bind(ADDRESS).await?;
    fs::create_dir_all(".watch-party")?;
    let path = ".watch-party/fixture.mp4";
    fs::write(path, FIXTURE)?;
    let store = Store::open(rusqlite::Connection::open(".watch-party/room.sqlite")?)?;
    let (states, state) = watch::channel(snapshot(&store));
    let (events, rx) = mpsc::sync_channel(256);
    let start = Instant::now();
    let writer = tokio::task::spawn_blocking(move || coordinate(store, start, rx, states));
    let app = Router::new()
        .route("/", get(ui::page))
        .route(
            "/client.js",
            get(|| async {
                (
                    [("content-type", "text/javascript")],
                    include_str!(concat!(env!("OUT_DIR"), "/client.js")),
                )
            }),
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
        .route_service("/fixture.mp4", ServeFile::new(path))
        .with_state(Service {
            start,
            events,
            state,
        });
    println!("Watch Party: http://{ADDRESS}");
    tokio::select! {
        result = axum::serve(listener,app).into_future() => result?,
        result = writer => result??,
    }
    Ok(())
}
