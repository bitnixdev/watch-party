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

fn sample(r: &Room, stalled: bool, now: u64) -> Report {
    Report {
        entry: r.state.entry,
        generation: r.state.generation,
        barrier: r.barrier,
        position: r.position(now),
        ready: !stalled,
        stalled,
        ahead: if stalled { 0 } else { 3300 },
    }
}

fn report(r: &mut Room, id: Id, stalled: bool, now: u64) {
    r.report(id, sample(r, stalled, now), now);
    r.tick(now);
}

fn playing() -> Room {
    let mut r = Room::default();
    for id in 1..=2 {
        r.join(id, 0);
        report(&mut r, id, false, 0);
    }
    act(&mut r, Play, 0);
    assert_eq!(r.anchor, Some(400));
    r
}

fn held() -> Room {
    let mut r = playing();
    report(&mut r, 2, true, 1000);
    r.tick(2999);
    assert_eq!(r.anchor, Some(400));
    r.tick(3000);
    assert_eq!(r.position(4000), 2600);
    assert!(r.state.playing && r.anchor.is_none());
    r
}

#[test]
fn pending_media_holds_without_advancing_or_resuming_a_manual_pause() {
    let mut r = playing();
    r.catalog.library.proxy = Some("http://127.0.0.1:1".into());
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
    report(&mut r, 1, false, 4100);
    report(&mut r, 2, false, 4100);
    assert!(!r.state.playing && r.anchor.is_none());
    assert!(
        r.apply(1, command(&r, Seek { position: 7001 }), 4150)
            .is_none()
    );
    act(&mut r, Play, 4200);
    report(&mut r, 1, false, 9000);
    report(&mut r, 2, false, 9000);
    r.tick(11600);
    assert_eq!(r.state.entry, Some(3));
    assert!(r.state.playing);
    assert_eq!(r.duration(), DURATION);
}

#[test]
fn brief_stall_does_not_stop_time() {
    let mut r = playing();
    report(&mut r, 2, true, 1000);
    report(&mut r, 2, false, 2999);
    r.tick(3000);
    assert_eq!(r.position(3400), 3000);
}

#[test]
fn hold_requires_fresh_buffer_then_common_resume() {
    let mut r = held();
    report(&mut r, 1, false, 3100);
    let mut short = sample(&r, false, 3100);
    short.ahead = 500;
    r.report(2, short, 3100);
    r.tick(3100);
    assert_eq!(r.waiting(), [2]);
    assert!(r.anchor.is_none());
    report(&mut r, 2, false, 3400);
    assert_eq!(r.anchor, Some(3800));
    assert_eq!(r.position(3799), 2600);
    assert_eq!(r.position(3900), 2700);
}

#[test]
fn pause_wins_during_hold() {
    let mut r = held();
    act(&mut r, Pause, 3050);
    report(&mut r, 1, false, 3200);
    report(&mut r, 2, false, 3200);
    assert!(!r.state.playing);
    assert_eq!(r.position(7000), 2600);
}

#[test]
fn seek_invalidates_old_reports_and_allows_tail() {
    let mut r = held();
    let stale = sample(&r, false, 3000);
    act(&mut r, Seek { position: 59500 }, 3100);
    report(&mut r, 1, false, 3200);
    r.report(2, stale, 3300);
    r.tick(3300);
    assert!(r.anchor.is_none());
    let mut tail = sample(&r, false, 3400);
    tail.ahead = 500;
    r.report(2, tail, 3400);
    r.tick(3400);
    assert_eq!(r.anchor, Some(3800));
    r.tick(4300);
    assert!(!r.state.playing);
    assert_eq!(r.state.position, DURATION);
    act(&mut r, Play, 4500);
    assert_eq!(r.state.position, 0);
    assert!(r.state.playing);
}

#[test]
fn expired_disconnected_and_rejoining_viewers() {
    let mut r = held();
    report(&mut r, 1, false, 3100);
    let barrier = r.barrier;
    act(&mut r, Continue { barrier }, 3200);
    assert_eq!(r.active(), [1]);
    r.join(2, 4000);
    report(&mut r, 2, false, 4100);
    assert_eq!(r.position(4100), 3100);
    r.leave(1);
    for now in (5000..14000).step_by(1000) {
        r.tick(now);
    }
    r.tick(14100);
    assert!(r.active().is_empty());
    assert!(!r.state.playing);
    r.join(3, 15000);
    assert_eq!(r.position(17000), 13100);
}

#[test]
fn edits_resolve_by_id_and_stale_operations_cannot_double_advance() {
    let mut r = playing();
    let pause = command(&r, Pause);
    act(&mut r, Add, 500);
    act(&mut r, Add, 510);
    r.apply(2, pause, 520).unwrap();
    assert_eq!(r.state.position, 120);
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
    report(&mut r, 1, false, 1300);
    report(&mut r, 2, false, 1300);
    let stale = sample(&r, false, 2700);
    r.tick(2700);
    r.report(1, stale, 2700);
    r.tick(2701);
    assert_eq!(r.state.entry, Some(2));
    assert_eq!(r.state.generation, 3);
    assert_eq!(r.position(3000), 0);
}

#[test]
fn delayed_continue_cannot_evict_peers_from_a_later_hold() {
    let mut r = held();
    let old = command(&r, Continue { barrier: r.barrier });
    act(&mut r, Pause, 3050);
    act(&mut r, Play, 3100);
    report(&mut r, 1, false, 3150);
    assert!(r.apply(1, old, 3200).is_none());
    assert_eq!(r.active(), [1, 2]);
    assert_eq!(r.waiting(), [2]);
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
    assert_eq!(restored.room.position(8000), 2700);
    assert!(!restored.room.state.playing);
}
