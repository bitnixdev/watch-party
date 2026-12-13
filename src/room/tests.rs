use super::{Action::*, *};
use crate::store::Store;
use rusqlite::Connection;

fn command(r: &Room, action: Action) -> Command {
    Command {
        op: format!("{action:?}"),
        generation: r.state.generation,
        entry: r.state.entry,
        action,
    }
}

fn act(r: &mut Room, action: Action, now: u64) {
    r.apply(1, command(r, action), now).unwrap();
    r.tick(now);
}

fn playing() -> Room {
    let mut r = Room::default();
    r.join(1, 0);
    r.join(2, 0);
    act(&mut r, Play, 0);
    assert_eq!(r.anchor, Some(0));
    r
}

#[test]
fn pending_media_holds_without_advancing_or_resuming_a_manual_pause() {
    let mut r = playing();
    r.catalog.library.downloads = true;
    act(
        &mut r,
        Enqueue {
            source: "https://youtu.be/abcdefgh-_0".into(),
        },
        500,
    );
    act(&mut r, Add, 550);
    act(&mut r, Skip, 600);
    assert_eq!(r.state.entry, Some(2));
    assert!(r.state.playing && r.anchor.is_none());
    r.tick(4000);
    assert_eq!(r.position(4000), 0);
    act(&mut r, Pause, 4050);
    let key = &r.state.sources[&2];
    let asset = r.catalog.assets.get_mut(key).unwrap();
    asset.duration = 7000;
    for (name, height) in [("audio", 0), ("144", 144)] {
        asset.tracks.push(crate::ingest::Track {
            name: name.into(),
            width: 256,
            height,
            bytes: 1,
            peak: 1,
            codec: String::new(),
        });
    }
    r.tick(4100);
    assert!(!r.state.playing && r.anchor.is_none());
    assert!(
        r.apply(1, command(&r, Seek { position: 7001 }), 4150)
            .is_none()
    );
    act(&mut r, Play, 4200);
    r.heartbeat(1, 9000);
    r.tick(11600);
    assert_eq!(r.state.entry, Some(3));
    assert!(r.state.playing);
    assert_eq!(r.duration(), DURATION);
}

#[test]
fn play_and_seek_run_immediately_without_buffer_reports() {
    let mut r = playing();
    assert_eq!(r.position(100), 100);
    r.tick(3500);
    assert_eq!(r.position(3500), 3500);
    act(&mut r, Seek { position: 59500 }, 3600);
    assert_eq!(r.position(3700), 59600);
    r.tick(4100);
    assert!(!r.state.playing);
    assert_eq!(r.state.position, DURATION);
    act(&mut r, Play, 4500);
    assert_eq!(r.position(4600), 100);
}

#[test]
fn expired_disconnected_and_rejoining_viewers() {
    let mut r = playing();
    r.leave(2);
    r.join(2, 4000);
    r.heartbeat(2, 4100);
    assert_eq!(r.position(4100), 4100);
    r.leave(1);
    r.tick(14099);
    assert!(r.state.playing);
    r.tick(14100);
    assert!(r.active().is_empty());
    assert!(!r.state.playing);
    r.join(3, 15000);
    assert_eq!(r.position(17000), 14100);
}

#[test]
fn edits_resolve_by_id_and_stale_operations_cannot_double_advance() {
    let mut r = playing();
    let pause = command(&r, Pause);
    act(&mut r, Add, 500);
    act(&mut r, Add, 510);
    r.apply(2, pause, 520).unwrap();
    assert_eq!(r.state.position, 520);
    act(
        &mut r,
        Move {
            id: 3,
            before: Some(2),
        },
        550,
    );
    assert_eq!(r.state.queue, [1, 3, 2]);
    let stale = command(&r, Skip);
    act(&mut r, Play, 600);
    act(&mut r, Remove { id: 1 }, 610);
    assert_eq!(r.state.entry, Some(3));
    assert!(r.state.playing);
    assert!(r.apply(2, stale, 620).is_none());
    assert!(
        r.apply(
            2,
            command(
                &r,
                Move {
                    id: 2,
                    before: Some(1)
                }
            ),
            640
        )
        .is_none()
    );
    assert_eq!(r.state.queue, [3, 2]);
}

#[test]
fn only_server_clock_advances_at_end() {
    let mut r = playing();
    act(&mut r, Add, 1000);
    act(&mut r, Add, 1100);
    act(&mut r, Seek { position: 59000 }, 1200);
    r.tick(2200);
    r.tick(2201);
    assert_eq!(r.state.entry, Some(2));
    assert_eq!(r.state.generation, 3);
    assert_eq!(r.position(3000), 799);
}

#[test]
fn rejection_stays_rejected_and_legacy_operations_stay_committed() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE operations(op TEXT PRIMARY KEY NOT NULL);
        INSERT INTO operations VALUES ('Add');",
    )
    .unwrap();
    let mut db = Store::open(conn).unwrap();
    assert!(db.update(0, 1, Some(command(&db.room, Add))).unwrap());
    assert_eq!(db.room.state.queue, [1]);
    // Entry 2 doesn't exist yet. Retrying later must not remove a new entry.
    assert!(
        !db.update(1, 1, Some(command(&db.room, Remove { id: 2 })))
            .unwrap()
    );
    let mut add = command(&db.room, Add);
    add.op = "new".into();
    db.update(2, 1, Some(add)).unwrap();
    let mut db = Store::open(db.into_connection()).unwrap();
    let revision = db.room.state.revision;
    assert!(
        !db.update(0, 2, Some(command(&db.room, Remove { id: 2 })))
            .unwrap()
    );
    assert_eq!(db.room.state.queue, [1, 2]);
    assert_eq!(db.room.state.revision, revision);
}

#[test]
fn durable_dedup_and_paused_checkpoint() {
    let mut db = Store::open(Connection::open_in_memory().unwrap()).unwrap();
    db.room = playing();
    let add = command(&db.room, Add);
    db.update(1000, 1, Some(add)).unwrap();
    let rev = db.room.state.revision;
    db.update(3100, 2, Some(command(&db.room, Add))).unwrap();
    assert_eq!(db.room.state.revision, rev);
    assert_eq!(db.room.state.queue, [1, 2]);
    let mut restored = Store::open(db.into_connection()).unwrap();
    restored
        .update(0, 1, Some(command(&restored.room, Add)))
        .unwrap();
    assert_eq!(restored.room.state.queue, [1, 2]);
    assert_eq!(restored.room.position(8000), 3100);
    assert!(!restored.room.state.playing);
}
