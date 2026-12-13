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
    ClearMine,
    Clear,
}

#[derive(Clone, Serialize)]
struct Stroke {
    viewer: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    color: Option<u32>,
    #[serde(skip)]
    owner: crate::access::Session,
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

    pub fn publish(
        &self,
        viewer: u64,
        owner: crate::access::Session,
        entry: u64,
        mark: Mark,
        color: Option<u32>,
    ) {
        let mut board = self.board.lock().unwrap();
        if board.entry != Some(entry) || !board.viewers.contains(&viewer) {
            return;
        }
        let color = color.filter(|v| *v <= 0xffffff);
        let mut removed = std::collections::BTreeSet::new();
        match mark {
            Mark::ClearMine => {
                // Private ownership survives reconnects. Demo sessions share a
                // dummy credential, so distinguish those by connection instead.
                removed.insert(viewer);
                board.lines.retain(|s| {
                    if s.viewer == viewer || (owner.0 != 0 && s.owner == owner) {
                        removed.insert(s.viewer);
                        false
                    } else {
                        true
                    }
                });
            }
            Mark::Clear => board.lines.clear(),
            Mark::Keep(_) => {
                if board.lines.len() == CAPACITY {
                    board.lines.pop_front();
                }
                board.lines.push_back(Stroke {
                    viewer,
                    owner,
                    mark,
                    color,
                });
            }
            _ => {}
        }
        let mut message =
            json!({"type":"ink","entry":entry,"viewer":viewer,"mark":mark,"color":color});
        if !removed.is_empty() {
            message["removed"] = json!(removed);
        }
        let _ = self.updates.send(message.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_kept_lines_survive_reconnect_and_only_on_the_same_clip() {
        let ink = Ink::default();
        let keep = Mark::Keep([0, 0, 400, 500]);
        let paint =
            |viewer, entry, mark| ink.publish(viewer, crate::access::Session(0), entry, mark, None);
        ink.sync(Some(1), vec![2]);
        paint(1, 1, keep);
        paint(2, 2, keep);
        paint(2, 1, Mark::Fade([0; 4]));
        paint(2, 1, Mark::Cursor([0; 2]));
        paint(2, 1, keep);
        ink.sync(Some(1), vec![3]);
        paint(3, 1, keep);
        paint(3, 1, Mark::ClearMine);
        let snapshot: serde_json::Value = serde_json::from_str(&ink.subscribe().0).unwrap();
        assert_eq!(
            snapshot["lines"],
            json!([{"viewer":2,"mark":{"keep":[0,0,400,500]}}])
        );
        paint(3, 1, Mark::Clear);
        assert!(ink.board.lock().unwrap().lines.is_empty());
        paint(3, 1, keep);
        ink.sync(Some(2), vec![3]);
        assert!(ink.board.lock().unwrap().lines.is_empty());
    }
}
