//! The ordered playback queue.
//!
//! The queue is deliberately independent from mpv's own playlist: the session
//! loads one file at a time so every transition runs the waveform analysis and
//! updates the artwork. `PlaybackQueue` only owns the order and the cursor;
//! decoding, playback, and analysis stay in [`super::MediaSession`].

use std::path::{Path, PathBuf};

/// What removing one entry did to the cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueRemoval {
  /// The queue is now empty.
  Emptied,
  /// The current entry is still the same path.
  Kept,
  /// The current entry changed and should be loaded.
  Moved,
}

/// A finite queue of local media paths.
#[derive(Clone, Debug, Default)]
pub struct PlaybackQueue {
  paths: Vec<PathBuf>,
  position: Option<usize>,
}

impl PlaybackQueue {
  /// Builds a queue starting at `start`, clamped to the last entry. Returns
  /// `None` for an empty list.
  pub fn new(paths: Vec<PathBuf>, start: usize) -> Option<Self> {
    if paths.is_empty() {
      return None;
    }
    let position = start.min(paths.len() - 1);
    Some(Self {
      paths,
      position: Some(position),
    })
  }

  /// Drops every entry and the cursor.
  pub fn clear(&mut self) {
    self.paths.clear();
    self.position = None;
  }

  pub fn paths(&self) -> &[PathBuf] {
    &self.paths
  }

  pub fn position(&self) -> Option<usize> {
    self.position
  }

  pub fn is_empty(&self) -> bool {
    self.paths.is_empty()
  }

  pub fn current(&self) -> Option<&Path> {
    let position = self.position?;
    self.paths.get(position).map(PathBuf::as_path)
  }

  /// Whether [`Self::advance`] would move to a new entry.
  pub fn has_next(&self) -> bool {
    self
      .position
      .is_some_and(|position| position + 1 < self.paths.len())
  }

  /// Moves to the next entry and returns it, or keeps the cursor at the end
  /// and returns `None`.
  pub fn advance(&mut self) -> Option<&Path> {
    let position = self.position?;
    if position + 1 >= self.paths.len() {
      return None;
    }
    self.position = Some(position + 1);
    self.current()
  }

  /// Inserts `paths` right after the current entry, keeping the cursor on the
  /// entry that is playing. Returns how many entries were inserted; a queue
  /// without a cursor inserts nothing.
  pub fn insert_after_current(&mut self, paths: Vec<PathBuf>) -> usize {
    let Some(position) = self.position else {
      return 0;
    };
    let count = paths.len();
    self.paths.splice(position + 1..position + 1, paths);
    count
  }

  /// Appends `paths` to the queue. Returns how many entries were appended; a
  /// queue without a cursor appends nothing.
  pub fn append(&mut self, paths: Vec<PathBuf>) -> usize {
    if self.position.is_none() {
      return 0;
    }
    let count = paths.len();
    self.paths.extend(paths);
    count
  }

  /// Moves the cursor to `index`, returning the new entry. Out-of-range and
  /// already-current indices return `None`, so a click on the playing row does
  /// not restart the file.
  pub fn select(&mut self, index: usize) -> Option<&Path> {
    if index >= self.paths.len() || self.position == Some(index) {
      return None;
    }
    self.position = Some(index);
    self.current()
  }

  /// Moves the cursor to `index` even when it is already current. Manual next
  /// and previous use this so a one-entry loop can restart the file.
  pub fn set_position(&mut self, index: usize) -> Option<&Path> {
    if index >= self.paths.len() {
      return None;
    }
    self.position = Some(index);
    self.current()
  }

  /// Removes one entry and repairs the cursor. Removing the current entry
  /// moves to what followed it (or to the previous last entry when the tail
  /// was removed). Removing an earlier entry keeps the played path and shifts
  /// the cursor.
  pub fn remove(&mut self, index: usize) -> QueueRemoval {
    if index >= self.paths.len() {
      return QueueRemoval::Kept;
    }
    let current = self.position;
    let removed_current = current == Some(index);
    self.paths.remove(index);
    if self.paths.is_empty() {
      self.position = None;
      return QueueRemoval::Emptied;
    }
    let Some(current) = current else {
      return QueueRemoval::Kept;
    };
    let next = if index < current {
      current - 1
    } else {
      current
    };
    self.position = Some(next.min(self.paths.len() - 1));
    if removed_current {
      QueueRemoval::Moved
    } else {
      QueueRemoval::Kept
    }
  }

  /// Moves to the previous entry and returns it, or keeps the cursor at the
  /// start and returns `None`.
  pub fn rewind(&mut self) -> Option<&Path> {
    let position = self.position?;
    if position == 0 {
      return None;
    }
    self.position = Some(position - 1);
    self.current()
  }
}

#[cfg(test)]
mod tests {
  use std::path::PathBuf;

  use super::{PlaybackQueue, QueueRemoval};

  fn paths() -> Vec<PathBuf> {
    ["a.flac", "b.flac", "c.flac"]
      .into_iter()
      .map(PathBuf::from)
      .collect()
  }

  #[test]
  fn empty_queue_has_no_current_entry() {
    assert!(PlaybackQueue::new(Vec::new(), 0).is_none());
    let mut queue = PlaybackQueue::default();
    assert!(queue.is_empty());
    assert!(queue.current().is_none());
    assert!(queue.advance().is_none());
    assert!(queue.rewind().is_none());
  }

  #[test]
  fn start_is_clamped_and_advance_stops_at_the_end() {
    let mut queue = PlaybackQueue::new(paths(), 9).unwrap();
    assert_eq!(queue.position(), Some(2));
    assert_eq!(queue.current(), Some(PathBuf::from("c.flac").as_path()));
    assert!(!queue.has_next());
    assert!(queue.advance().is_none());
    assert_eq!(queue.current(), Some(PathBuf::from("c.flac").as_path()));
  }

  #[test]
  fn rewind_stops_at_the_first_entry() {
    let mut queue = PlaybackQueue::new(paths(), 1).unwrap();
    assert_eq!(queue.rewind(), Some(PathBuf::from("a.flac").as_path()));
    assert_eq!(queue.position(), Some(0));
    assert!(queue.rewind().is_none());
    assert_eq!(queue.current(), Some(PathBuf::from("a.flac").as_path()));
    assert_eq!(queue.advance(), Some(PathBuf::from("b.flac").as_path()));
  }

  #[test]
  fn insert_after_current_keeps_the_cursor_on_the_playing_entry() {
    let mut queue = PlaybackQueue::new(paths(), 0).unwrap();
    assert_eq!(queue.insert_after_current(vec![PathBuf::from("x.flac")]), 1);
    assert_eq!(
      queue.paths(),
      [
        PathBuf::from("a.flac"),
        PathBuf::from("x.flac"),
        PathBuf::from("b.flac"),
        PathBuf::from("c.flac"),
      ]
    );
    assert_eq!(queue.current(), Some(PathBuf::from("a.flac").as_path()));
    assert_eq!(queue.advance(), Some(PathBuf::from("x.flac").as_path()));

    // An empty queue has nowhere to insert after.
    let mut empty = PlaybackQueue::default();
    assert_eq!(empty.insert_after_current(paths()), 0);
    assert!(empty.is_empty());
  }

  #[test]
  fn append_extends_the_queue_at_the_end() {
    let mut queue = PlaybackQueue::new(paths(), 1).unwrap();
    assert_eq!(queue.append(vec![PathBuf::from("z.flac")]), 1);
    assert_eq!(
      queue.paths().last().map(PathBuf::as_path),
      Some(PathBuf::from("z.flac").as_path())
    );
    assert_eq!(queue.current(), Some(PathBuf::from("b.flac").as_path()));

    let mut empty = PlaybackQueue::default();
    assert_eq!(empty.append(paths()), 0);
    assert!(empty.is_empty());
  }

  #[test]
  fn select_moves_the_cursor_to_an_entry() {
    let mut queue = PlaybackQueue::new(paths(), 0).unwrap();
    assert_eq!(queue.select(2), Some(PathBuf::from("c.flac").as_path()));
    assert_eq!(queue.position(), Some(2));
    // The current entry and out-of-range indices do not restart playback.
    assert_eq!(queue.select(2), None);
    assert_eq!(queue.select(9), None);
    assert_eq!(queue.current(), Some(PathBuf::from("c.flac").as_path()));
  }

  #[test]
  fn set_position_restarts_the_current_entry() {
    let mut queue = PlaybackQueue::new(paths(), 1).unwrap();
    assert_eq!(
      queue.set_position(1),
      Some(PathBuf::from("b.flac").as_path())
    );
    assert_eq!(queue.set_position(9), None);
  }

  #[test]
  fn removing_entries_repairs_the_cursor() {
    let mut queue = PlaybackQueue::new(paths(), 1).unwrap();
    // Removing after the current entry keeps the current path.
    assert_eq!(queue.remove(2), QueueRemoval::Kept);
    assert_eq!(queue.current(), Some(PathBuf::from("b.flac").as_path()));
    // Removing the current entry moves to the following one.
    assert_eq!(queue.remove(1), QueueRemoval::Moved);
    assert_eq!(queue.current(), Some(PathBuf::from("a.flac").as_path()));
    // Removing an earlier entry shifts the cursor but keeps the path.
    let mut queue = PlaybackQueue::new(paths(), 2).unwrap();
    assert_eq!(queue.remove(0), QueueRemoval::Kept);
    assert_eq!(queue.current(), Some(PathBuf::from("c.flac").as_path()));
    assert_eq!(queue.position(), Some(1));
    // Removing the current entry falls back to the previous one.
    assert_eq!(queue.remove(1), QueueRemoval::Moved);
    assert_eq!(queue.current(), Some(PathBuf::from("b.flac").as_path()));
    // Removing the last entry empties the queue.
    assert_eq!(queue.remove(0), QueueRemoval::Emptied);
    assert!(queue.is_empty());
    assert_eq!(queue.position(), None);
  }

  #[test]
  fn removing_the_current_tail_falls_back_to_the_previous_entry() {
    let mut queue = PlaybackQueue::new(paths(), 2).unwrap();
    assert_eq!(queue.remove(2), QueueRemoval::Moved);
    assert_eq!(queue.current(), Some(PathBuf::from("b.flac").as_path()));
  }

  #[test]
  fn clear_drops_paths_and_cursor() {
    let mut queue = PlaybackQueue::new(paths(), 0).unwrap();
    queue.clear();
    assert!(queue.is_empty());
    assert_eq!(queue.position(), None);
    assert!(queue.current().is_none());
  }
}
