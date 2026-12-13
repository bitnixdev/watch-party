//! Private-mode admission. Raw capabilities only leave here in the administrator's
//! invite output or a Secure cookie. The coordinator never sees either secret.
use crate::{Service, store::Result};
use axum::{
    Extension, Json,
    extract::{Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    middleware::Next,
    response::{Html, IntoResponse, Response},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::Semaphore;

const COOKIE: &str = "__Host-watch";
const DAY: i64 = 86_400;
const SESSION_SECONDS: i64 = 30 * DAY;
pub const DATABASE: &str = ".watch-party/access.sqlite";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Session(pub i64);

#[derive(Clone)]
pub struct Access {
    db: Option<Arc<Mutex<Connection>>>,
    slots: Arc<Semaphore>,
}

pub(crate) fn token() -> Result<String> {
    let mut random = [0u8; 32];
    getrandom::fill(&mut random).map_err(|_| "OS entropy unavailable")?;
    Ok(hex::encode(random))
}

fn digest(value: &str) -> [u8; 32] {
    Sha256::digest(value.as_bytes()).into()
}

pub fn origin(value: &str) -> Result<String> {
    let url = url::Url::parse(value)?;
    let canonical = url.origin().ascii_serialization();
    if url.scheme() != "https" || value.strip_suffix('/').unwrap_or(value) != canonical {
        return Err("WATCH_ORIGIN must be a canonical HTTPS origin without a path".into());
    }
    Ok(canonical)
}

pub fn open(origin: &str) -> Result<Connection> {
    let conn = Connection::open(DATABASE)?;
    conn.busy_timeout(Duration::from_secs(2))?;
    conn.execute_batch(
        "PRAGMA journal_mode=WAL;
        PRAGMA foreign_keys=ON;
        CREATE TABLE IF NOT EXISTS site(id INTEGER PRIMARY KEY CHECK(id=1), origin TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS invites(
            id INTEGER PRIMARY KEY AUTOINCREMENT, digest BLOB NOT NULL UNIQUE,
            issued INTEGER NOT NULL, expires INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS sessions(
            id INTEGER PRIMARY KEY AUTOINCREMENT, digest BLOB NOT NULL UNIQUE,
            invite INTEGER NOT NULL REFERENCES invites(id) ON DELETE CASCADE,
            issued INTEGER NOT NULL, expires INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS sessions_invite ON sessions(invite);",
    )?;
    conn.execute("INSERT OR IGNORE INTO site VALUES(1,?1)", [origin])?;
    if !conn.query_row("SELECT origin=?1 FROM site", [origin], |r| {
        r.get::<_, bool>(0)
    })? {
        return Err("WATCH_ORIGIN differs from the origin bound to this state directory".into());
    }
    Ok(conn)
}

fn issue(conn: &mut Connection, rotate: bool) -> Result<(i64, String)> {
    let secret = token()?;
    let tx = conn.transaction()?;
    if rotate {
        tx.execute("DELETE FROM invites", [])?;
    }
    // Zero means revocation only. Preserve the NOT NULL schema and honor
    // deadlines on grants already shared under the old seven-day policy.
    tx.execute(
        "INSERT INTO invites(digest,issued,expires) VALUES(?1,unixepoch(),0)",
        [digest(&secret)],
    )?;
    let id = tx.last_insert_rowid();
    tx.commit()?;
    Ok((id, secret))
}

pub fn admin(mut conn: Connection, origin: &str, args: &[String]) -> Result<()> {
    match args {
        [cmd] if cmd=="invite" || cmd=="rotate"=>{
            let (id,secret)=issue(&mut conn,cmd=="rotate")?;
            eprintln!("Invitation {id} · valid until revoked or rotated. Share the following private link securely:");
            println!("{origin}/invite#{secret}");
        }
        [cmd] if cmd=="access"=>{
            let mut q=conn.prepare("SELECT i.id,CASE WHEN i.expires=0 THEN 'never expires'
                ELSE 'expires ' || datetime(i.expires,'unixepoch') || ' UTC' END,s.id,datetime(s.expires,'unixepoch')
                FROM invites i LEFT JOIN sessions s ON s.invite=i.id AND s.expires>unixepoch()
                ORDER BY i.id,s.id")?;
            let mut rows=q.query([])?;
            while let Some(row)=rows.next()?{
                let id:i64=row.get(0)?;
                let until:String=row.get(1)?;
                print!("Invite {id} {until}");
                if let Some(s)=row.get::<_,Option<i64>>(2)? {
                    let end:String=row.get(3)?;
                    print!(" · session {s} expires {end} UTC");
                }
                println!();
            }
        }
        [cmd,id] if cmd=="keep-invite"=>{
            let updated = conn.execute(
                "UPDATE invites SET expires=0 WHERE id=?1 AND (expires=0 OR expires>unixepoch())",
                [id.parse::<i64>()?],
            )?;
            if updated == 0 { return Err("Invitation expired or not found".into()); }
        }
        [cmd,id] if cmd=="revoke-invite" || cmd=="revoke-session"=>{
            let sql=if cmd=="revoke-invite" {"DELETE FROM invites WHERE id=?1"} else {"DELETE FROM sessions WHERE id=?1"};
            if conn.execute(sql,[id.parse::<i64>()?])?==0{return Err("ID not found".into());}
        }
        _=>return Err("Usage: watch-party [demo | invite | access | rotate | keep-invite ID | revoke-invite ID | revoke-session ID]".into())
    }
    Ok(())
}

fn redeem(db: &mut Connection, secret: &str) -> Result<Option<String>> {
    let cookie = token()?;
    let tx = db.transaction()?;
    // Selection and issuance are one write: rotation cannot slip between them.
    let created=tx.execute("INSERT INTO sessions(digest,invite,issued,expires)
        SELECT ?1,id,unixepoch(),unixepoch()+?2 FROM invites WHERE digest=?3 AND (expires=0 OR expires>unixepoch())",
        params![digest(&cookie),SESSION_SECONDS,digest(secret)])?;
    if created == 0 {
        return Ok(None);
    }
    tx.execute("DELETE FROM sessions WHERE expires<=unixepoch()", [])?;
    tx.commit()?;
    Ok(Some(cookie))
}

fn credential(headers: &HeaderMap) -> Option<[u8; 32]> {
    let mut values = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(';'))
        .filter_map(|s| s.trim().split_once('='))
        .filter(|(key, _)| *key == COOKIE);
    let (_, v) = values.next()?;
    (values.next().is_none() && v.len() == 64).then(|| digest(v))
}

impl Access {
    pub fn new(db: Option<Connection>) -> Self {
        Self {
            db: db.map(|c| Arc::new(Mutex::new(c))),
            slots: Arc::new(Semaphore::new(32)),
        }
    }
    pub fn private(&self) -> bool {
        self.db.is_some()
    }

    async fn query<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> std::result::Result<T, StatusCode> {
        let db = self.db.clone().ok_or(StatusCode::NOT_FOUND)?;
        let busy = StatusCode::SERVICE_UNAVAILABLE;
        let permit = self.slots.clone().try_acquire_owned().map_err(|_| busy)?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut db = db.lock().map_err(|_| busy)?;
            f(&mut db).map_err(|_| busy)
        })
        .await
        .map_err(|_| busy)?
    }

    pub async fn active(&self, session: Session) -> bool {
        if !self.private() {
            return true;
        }
        self.query(move |db| {
            Ok(db.query_row(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?1 AND expires>unixepoch())",
                [session.0],
                |r| r.get(0),
            )?)
        })
        .await
        .unwrap_or(false)
    }
}

#[derive(Deserialize)]
pub struct Claim {
    invite: String,
}

pub async fn exchange(State(service): State<Service>, Json(claim): Json<Claim>) -> Response {
    if claim.invite.len() != 64 {
        return StatusCode::FORBIDDEN.into_response();
    }
    match service.access.query(move|db|redeem(db,&claim.invite)).await {
        Ok(Some(cookie))=>(StatusCode::NO_CONTENT,[(header::SET_COOKIE,
            format!("{COOKIE}={cookie}; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age={SESSION_SECONDS}"))]).into_response(),
        Ok(None)=>StatusCode::FORBIDDEN.into_response(),
        Err(status)=>status.into_response(),
    }
}

pub async fn logout(
    State(service): State<Service>,
    Extension(session): Extension<Session>,
) -> Response {
    match service
        .access
        .query(move |db| Ok(db.execute("DELETE FROM sessions WHERE id=?1", [session.0])?))
        .await
    {
        Ok(_) => (
            StatusCode::NO_CONTENT,
            [(
                header::SET_COOKIE,
                format!("{COOKIE}=; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=0"),
            )],
        )
            .into_response(),
        Err(status) => status.into_response(),
    }
}

fn matches_one(headers: &HeaderMap, key: header::HeaderName, value: &str) -> bool {
    let mut fields = headers.get_all(key).iter();
    fields.next().is_some_and(|v| v == value) && fields.next().is_none()
}

async fn authorize(service: &Service, req: &mut Request) -> std::result::Result<(), StatusCode> {
    let headers = req.headers();
    let host = service.origin.split_once("://").unwrap().1;
    if !matches_one(headers, header::HOST, host) {
        return Err(StatusCode::FORBIDDEN);
    }
    if (req.method() == Method::POST
        || req.uri().path() == "/room"
        || headers.contains_key(header::ORIGIN))
        && !matches_one(headers, header::ORIGIN, &service.origin)
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let session = if service.access.private() {
        let public = matches!(
            (req.method(), req.uri().path()),
            (&Method::GET, "/invite.js" | "/invite.css") | (&Method::POST, "/session")
        );
        if public {
            return Ok(());
        }
        let key = credential(headers).ok_or(StatusCode::UNAUTHORIZED)?;
        service
            .access
            .query(move |db| {
                Ok(db
                    .query_row(
                        "SELECT id FROM sessions WHERE digest=?1 AND expires>unixepoch()",
                        [key],
                        |row| Ok(Session(row.get(0)?)),
                    )
                    .optional()?)
            })
            .await?
            .ok_or(StatusCode::UNAUTHORIZED)?
    } else {
        Session(0)
    };
    req.extensions_mut().insert(session);
    Ok(())
}

pub async fn guard(State(service): State<Service>, mut req: Request, next: Next) -> Response {
    let mut response=match authorize(&service,&mut req).await {
        Ok(())=>next.run(req).await,
        Err(StatusCode::UNAUTHORIZED) if req.method()==Method::GET && req.uri().path()=="/invite"=>crate::ui::invite().await.into_response(),
        Err(StatusCode::UNAUTHORIZED) if req.uri().path()=="/"=>(StatusCode::UNAUTHORIZED,Html(
            "<!doctype html><html lang=en><meta charset=utf-8><meta name=viewport content='width=device-width, initial-scale=1'><title>Watch Party</title><link rel=stylesheet href=/invite.css><main><h1>Watch Party</h1><p>Open a valid invitation link to join this private room.</p></main></html>"
        )).into_response(),
        Err(status)=>status.into_response(),
    };
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, "private, no-store".parse().unwrap());
    h.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    h.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    h.insert(header::CONTENT_SECURITY_POLICY,format!(
        "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; media-src 'self' blob:; connect-src 'self' {}; base-uri 'none'; frame-ancestors 'none'; form-action 'self'",
        service.origin.replacen("http","ws",1)).parse().unwrap());
    response
}
