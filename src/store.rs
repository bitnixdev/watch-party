use crate::room::{Command, Playback, Room};
use rusqlite::{Connection, OptionalExtension, params};
use std::error::Error;

pub type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

pub struct Store {
    db: Connection,
    pub room: Room,
    checkpoint: u64,
}

impl Store {
    #[cfg(test)]
    pub fn into_connection(self) -> Connection {
        self.db
    }

    pub fn open(db: Connection) -> Result<Self> {
        db.execute_batch("PRAGMA journal_mode=WAL;
            CREATE TABLE IF NOT EXISTS room (id INTEGER PRIMARY KEY CHECK(id=1), state TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS operations (op TEXT PRIMARY KEY NOT NULL);")?;
        let data: Option<String> = db
            .query_row("SELECT state FROM room WHERE id=1", [], |row| row.get(0))
            .optional()?;
        let mut state: Playback = match data {
            Some(json) => serde_json::from_str(&json)?,
            None => Playback::default(),
        };
        state.playing = false;
        state.revision += 1;
        db.execute(
            "INSERT OR REPLACE INTO room VALUES (1,?1)",
            [serde_json::to_string(&state)?],
        )?;
        let mut room = Room::default();
        room.state = state;
        Ok(Self {
            db,
            room,
            checkpoint: 0,
        })
    }

    // Called only by the coordinator. Never publish a change until its transaction commits.
    pub fn update(&mut self, now: u64, viewer: u64, command: Option<Command>) -> Result<bool> {
        let anchor = self.room.anchor;
        let barrier = self.room.barrier;
        let mut accepted = true;
        let mut record = None;
        if let Some(cmd) = command
            && !self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM operations WHERE op=?1)",
                [&cmd.op],
                |r| r.get::<_, bool>(0),
            )?
        {
            record = Some(cmd.op.clone());
            accepted = self.room.apply(viewer, cmd, now).is_some();
            if !accepted {
                record = None;
            }
        }
        self.room.tick(now);
        // Every automatic transport transition changes the anchor or barrier.
        let changed =
            record.is_some() || anchor != self.room.anchor || barrier != self.room.barrier;
        if changed || (self.room.anchor.is_some() && now - self.checkpoint >= 2000) {
            if changed {
                self.room.state.revision += 1;
            }
            let mut saved = self.room.state.clone();
            saved.position = self.room.position(now);
            let tx = self.db.transaction()?;
            tx.execute(
                "UPDATE room SET state=?1 WHERE id=1",
                [serde_json::to_string(&saved)?],
            )?;
            if let Some(op) = record {
                tx.execute("INSERT INTO operations VALUES (?1)", params![op])?;
            }
            tx.commit()?;
            self.checkpoint = now;
        }
        Ok(accepted)
    }
}
