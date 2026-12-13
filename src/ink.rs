//! Transient collaboration, separate from the durable playback revision stream.
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{collections::VecDeque, sync::Mutex};
use tokio::sync::broadcast;

const CAPACITY: usize = 4096;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mark {
    Cursor([u16; 2]),
    Fade([u16; 4]),
    Keep([u16; 4]),
    Clear,
}

#[derive(Clone, Serialize)]
struct Stroke {
    viewer: u64,
    mark: Mark,
}

#[derive(Default)]
struct Board {
    entry: Option<u64>,
    viewers: Vec<u64>,
    lines: VecDeque<Stroke>,
}

pub struct Ink {
    board: Mutex<Board>,
    updates: broadcast::Sender<String>,
}

impl Default for Ink {
    fn default() -> Self {
        Self {
            board: Mutex::default(),
            updates: broadcast::channel(256).0,
        }
    }
}

impl Ink {
    pub fn sync(&self, entry: Option<u64>, viewers: Vec<u64>) {
        let mut board = self.board.lock().unwrap();
        board.viewers = viewers;
        if board.entry != entry {
            board.entry = entry;
            board.lines.clear();
            let _ = self
                .updates
                .send(json!({"type":"board","entry":entry,"lines":[]}).to_string());
        }
    }

    pub fn active(&self, viewer: u64) -> bool {
        self.board.lock().unwrap().viewers.contains(&viewer)
    }

    pub fn subscribe(&self) -> (String, broadcast::Receiver<String>) {
        // Subscribe under the same lock as publish so no marks fall between
        // the retained drawing and live updates, including on lag recovery.
        let board = self.board.lock().unwrap();
        (
            json!({"type":"board","entry":board.entry,"lines":board.lines,"capacity":CAPACITY})
                .to_string(),
            self.updates.subscribe(),
        )
    }

    pub fn publish(&self, viewer: u64, entry: u64, mark: Mark) {
        let mut board = self.board.lock().unwrap();
        if board.entry != Some(entry) || !board.viewers.contains(&viewer) {
            return;
        }
        match mark {
            Mark::Clear => board.lines.clear(),
            Mark::Keep(_) => {
                if board.lines.len() == CAPACITY {
                    board.lines.pop_front();
                }
                board.lines.push_back(Stroke { viewer, mark });
            }
            _ => {}
        }
        let _ = self
            .updates
            .send(json!({"type":"ink","entry":entry,"viewer":viewer,"mark":mark}).to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_kept_lines_survive_reconnect_and_only_on_the_same_clip() {
        let ink = Ink::default();
        let keep = Mark::Keep([0, 0, 400, 500]);
        ink.sync(Some(1), vec![2]);
        ink.publish(1, 1, keep);
        ink.publish(2, 2, keep);
        ink.publish(2, 1, Mark::Fade([0; 4]));
        ink.publish(2, 1, Mark::Cursor([0; 2]));
        ink.publish(2, 1, keep);
        ink.sync(Some(1), vec![3]);
        let snapshot: serde_json::Value = serde_json::from_str(&ink.subscribe().0).unwrap();
        assert_eq!(
            snapshot["lines"],
            json!([{"viewer":2,"mark":{"keep":[0,0,400,500]}}])
        );
        ink.publish(3, 1, Mark::Clear);
        assert!(ink.board.lock().unwrap().lines.is_empty());
        ink.publish(3, 1, keep);
        ink.sync(Some(2), vec![3]);
        assert!(ink.board.lock().unwrap().lines.is_empty());
    }
}
