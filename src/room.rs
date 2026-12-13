#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const DURATION: u64 = 60_000;
type Id = u64;

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Playback {
    pub queue: Vec<Id>,
    next: Id,
    pub entry: Option<Id>,
    pub generation: u64,
    pub revision: u64,
    pub playing: bool,
    pub position: u64,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            queue: vec![1],
            next: 2,
            entry: Some(1),
            generation: 1,
            revision: 0,
            playing: false,
            position: 0,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    Add,
    Remove { id: Id },
    Move { id: Id, before: Option<Id> },
    Play,
    Pause,
    Seek { position: u64 },
    Skip,
    Continue { barrier: u64 },
}

#[derive(Debug, Deserialize)]
pub struct Command {
    pub op: String,
    pub entry: Option<Id>,
    pub generation: u64,
    #[serde(flatten)]
    pub action: Action,
}

#[derive(Debug, Deserialize)]
pub struct Report {
    entry: Option<Id>,
    generation: u64,
    barrier: u64,
    position: u64,
    ahead: u64,
    ready: bool,
    stalled: bool,
}

#[derive(Clone, Default)]
struct Viewer {
    seen: u64,
    stalled: Option<u64>,
    ready: bool,
}

#[derive(Clone, Default)]
pub struct Room {
    pub state: Playback,
    // Only running clocks have an anchor. A future anchor schedules resume.
    pub anchor: Option<u64>,
    pub barrier: u64,
    viewers: BTreeMap<Id, Viewer>,
}

impl Room {
    pub fn position(&self, now: u64) -> u64 {
        (self.state.position + self.anchor.map_or(0, |at| now.saturating_sub(at))).min(DURATION)
    }

    pub fn active(&self) -> Vec<Id> {
        self.viewers.keys().copied().collect()
    }

    pub fn waiting(&self) -> Vec<Id> {
        self.viewers
            .iter()
            .filter_map(|(&id, v)| (!v.ready).then_some(id))
            .collect()
    }

    pub fn join(&mut self, id: Id, now: u64) {
        self.viewers.entry(id).or_insert(Viewer {
            seen: now,
            stalled: Some(now),
            ready: false,
        });
    }

    pub fn leave(&mut self, id: Id) {
        self.viewers.remove(&id);
    }

    pub fn report(&mut self, id: Id, r: Report, now: u64) {
        if (r.entry, r.generation, r.barrier)
            != (self.state.entry, self.state.generation, self.barrier)
        {
            return;
        }
        let Some(v) = self.viewers.get_mut(&id) else {
            return;
        };
        v.seen = now;
        v.ready = r.ready
            && !r.stalled
            && r.position.abs_diff(self.state.position) <= 250
            && r.ahead.saturating_add(50) >= 3000.min(DURATION.saturating_sub(r.position));
        if r.stalled {
            v.stalled.get_or_insert(now);
        } else {
            v.stalled = None;
        }
    }

    fn hold(&mut self, position: u64) {
        self.anchor = None;
        self.state.position = position;
        self.barrier += 1;
        for v in self.viewers.values_mut() {
            v.ready = false;
            v.stalled = None;
        }
    }

    fn select(&mut self, entry: Option<Id>, position: u64) {
        self.state.generation += 1;
        self.state.entry = entry;
        self.state.playing &= entry.is_some() && position < DURATION;
        self.hold(position);
    }

    fn successor(&self, id: Id) -> Option<Id> {
        let index = self.state.queue.iter().position(|&i| i == id)?;
        self.state.queue.get(index + 1).copied()
    }

    fn advance(&mut self, id: Id) {
        if let Some(next) = self.successor(id) {
            self.select(Some(next), 0);
        } else {
            self.select(Some(id), DURATION);
        }
    }

    pub fn apply(&mut self, viewer: Id, cmd: Command, now: u64) -> Option<()> {
        use Action::*;
        match cmd.action {
            Add => {
                let id = self.state.next;
                self.state.next += 1;
                self.state.queue.push(id);
                if self.state.entry.is_none() {
                    self.select(Some(id), 0);
                }
            }
            Remove { id } => {
                let i = self.state.queue.iter().position(|&x| x == id)?;
                let next = self.successor(id);
                self.state.queue.remove(i);
                if self.state.entry == Some(id) {
                    self.select(next.or_else(|| self.state.queue.first().copied()), 0);
                    if next.is_none() {
                        self.state.playing = false;
                    }
                }
            }
            Move { id, before } => {
                let queue = &mut self.state.queue;
                let from = queue.iter().position(|&x| x == id)?;
                if before == Some(id) {
                    return None;
                }
                let to = match before {
                    Some(b) => queue.iter().position(|&x| x == b)?,
                    None => queue.len(),
                };
                queue.remove(from);
                queue.insert(to - usize::from(from < to), id);
            }
            action => {
                let entry = self.state.entry?;
                if cmd.entry != Some(entry) || cmd.generation != self.state.generation {
                    return None;
                }
                match action {
                    Play if self.viewers.contains_key(&viewer) => {
                        if self.state.position == DURATION {
                            self.select(Some(entry), 0);
                        }
                        self.state.playing = true;
                    }
                    Pause if !self.state.playing => (),
                    Pause => {
                        self.state.playing = false;
                        self.hold(self.position(now));
                    }
                    Seek { position } if position <= DURATION => self.select(Some(entry), position),
                    Skip => self.advance(entry),
                    Continue { barrier }
                        if barrier == self.barrier
                            && self.anchor.is_none()
                            && self.state.playing
                            && self.viewers.get(&viewer).is_some_and(|v| v.ready) =>
                    {
                        self.viewers.retain(|_, v| v.ready);
                    }
                    _ => return None,
                }
            }
        }
        Some(())
    }

    pub fn tick(&mut self, now: u64) {
        self.viewers.retain(|_, v| now - v.seen < 10_000);
        if !self.state.playing {
            return;
        }
        let position = self.position(now);
        if self.viewers.is_empty() {
            self.state.playing = false;
            self.hold(position);
        } else if position >= DURATION {
            // The server clock alone advances the queue; ended is never a command.
            self.advance(self.state.entry.unwrap());
        } else if self.anchor.is_some() {
            if self
                .viewers
                .values()
                .any(|v| v.stalled.is_some_and(|t| now - t >= 2000))
            {
                self.hold(position);
            }
        } else if self.viewers.values().all(|v| v.ready) {
            self.anchor = Some(now + 400);
        }
    }
}
