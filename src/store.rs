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
            CREATE TABLE IF NOT EXISTS assets (key TEXT PRIMARY KEY NOT NULL, data TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS room (id INTEGER PRIMARY KEY CHECK(id=1), state TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS operations (op TEXT PRIMARY KEY NOT NULL);")?;
        // Milestone 1 stored only successful operations. Retries of rejected
        // commands must also keep their outcome if the room subsequently changes.
        if !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('operations') WHERE name='accepted')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            db.execute(
                "ALTER TABLE operations ADD COLUMN accepted INTEGER NOT NULL DEFAULT 1",
                [],
            )?;
        }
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
        {
            let mut query = db.prepare("SELECT key,data FROM assets")?;
            let mut rows = query.query([])?;
            while let Some(row) = rows.next()? {
                room.catalog.assets.insert(
                    row.get(0)?,
                    serde_json::from_str(&row.get::<_, String>(1)?)?,
                );
            }
        }
        room.catalog.reconcile();
        Ok(Self {
            db,
            room,
            checkpoint: 0,
        })
    }

    // Called only by the coordinator. Never publish a change until its transaction commits.
    pub fn update(&mut self, now: u64, viewer: u64, command: Option<Command>) -> Result<bool> {
        let anchor = self.room.anchor;
        let playing = self.room.state.playing;
        let generation = self.room.state.generation;
        let mut accepted = true;
        let mut record = None;
        if let Some(cmd) = command {
            if cmd.op.is_empty() || cmd.op.len() > 128 {
                accepted = false;
            } else if let Some(previous) = self
                .db
                .query_row(
                    "SELECT accepted FROM operations WHERE op=?1",
                    [&cmd.op],
                    |r| r.get(0),
                )
                .optional()?
            {
                accepted = previous;
            } else {
                record = Some(cmd.op.clone());
                accepted = self.room.apply(viewer, cmd, now).is_some();
            }
        }
        self.room.tick(now);
        let changed = !self.room.catalog.dirty.is_empty()
            || (accepted && record.is_some())
            || anchor != self.room.anchor
            || playing != self.room.state.playing
            || generation != self.room.state.generation;
        if changed
            || record.is_some()
            || (self.room.anchor.is_some() && now - self.checkpoint >= 2000)
        {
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
                tx.execute(
                    "INSERT INTO operations(op,accepted) VALUES (?1,?2)",
                    params![op, accepted],
                )?;
            }
            for key in &self.room.catalog.dirty {
                if self.room.catalog.assets[key].partial() {
                    continue;
                }
                tx.execute(
                    "INSERT OR REPLACE INTO assets VALUES (?1,?2)",
                    params![key, serde_json::to_string(&self.room.catalog.assets[key])?],
                )?;
            }
            tx.commit()?;
            self.room.catalog.dirty.clear();
            self.checkpoint = now;
        }
        Ok(accepted)
    }
}
