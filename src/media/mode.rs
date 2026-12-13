//! How playback moves between queue entries.
//!
//! The mode belongs to the session, not to the queue: switching it never
//! reloads or reorders anything. End of file and the transport's next /
//! previous commands ask the mode for the entry to load.

/// The order playback follows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaybackMode {
  /// Forward through the queue, wrapping at the end.
  #[default]
  Sequential,
  /// A random other entry.
  Random,
  /// Replay the current entry.
  RepeatOne,
  /// Backward through the queue, wrapping at the start.
  Reverse,
}

impl PlaybackMode {
  /// The next mode in the button's click cycle.
  pub fn cycle(self) -> Self {
    match self {
      Self::Sequential => Self::Random,
      Self::Random => Self::RepeatOne,
      Self::RepeatOne => Self::Reverse,
      Self::Reverse => Self::Sequential,
    }
  }

  /// Every entry index moves forward. Repeat-one only differs at the end of a
  /// file; its manual next / previous behaviour is sequential.
  pub fn forward_index(self, current: usize, len: usize) -> usize {
    match self {
      Self::Reverse => previous_index(current, len),
      _ => next_index(current, len),
    }
  }

  /// The inverse direction: manual previous follows the queue backwards, and
  /// reverse mode turns it forward again.
  pub fn backward_index(self, current: usize, len: usize) -> usize {
    match self {
      Self::Reverse => next_index(current, len),
      _ => previous_index(current, len),
    }
  }
}

pub fn next_index(current: usize, len: usize) -> usize {
  if len == 0 { 0 } else { (current + 1) % len }
}

pub fn previous_index(current: usize, len: usize) -> usize {
  if len == 0 {
    0
  } else {
    (current + len - 1) % len
  }
}

#[cfg(test)]
mod tests {
  use super::{PlaybackMode, next_index, previous_index};

  #[test]
  fn modes_cycle_through_every_variant() {
    let mut mode = PlaybackMode::Sequential;
    let mut seen = vec![mode];
    for _ in 0..3 {
      mode = mode.cycle();
      seen.push(mode);
    }
    assert_eq!(mode.cycle(), PlaybackMode::Sequential);
    assert_eq!(seen.len(), 4);
  }

  #[test]
  fn loop_indices_wrap_both_ways() {
    assert_eq!(next_index(2, 3), 0);
    assert_eq!(previous_index(0, 3), 2);
    assert_eq!(next_index(0, 0), 0);
    assert_eq!(previous_index(0, 0), 0);
  }

  #[test]
  fn reverse_swaps_the_manual_directions() {
    assert_eq!(PlaybackMode::Reverse.forward_index(0, 3), 2);
    assert_eq!(PlaybackMode::Reverse.backward_index(2, 3), 0);
    assert_eq!(PlaybackMode::RepeatOne.forward_index(0, 3), 1);
    assert_eq!(PlaybackMode::RepeatOne.backward_index(0, 3), 2);
  }
}
