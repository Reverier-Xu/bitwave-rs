//! Media domain.
//!
//! `session` owns the mpv player, `envelope` turns a decoded file into the
//! waveform, and `artwork` decodes embedded covers. Nothing here renders: views
//! consume [`MediaSession::snapshot`] and its commands, and never reach into
//! mpv directly. Every load trigger goes through [`MediaSession::load`], which
//! owns both playback and waveform analysis, so a new trigger cannot
//! accidentally skip the envelope.

mod artwork;
mod envelope;
mod mode;
mod queue;
mod session;
mod subtitles;

/// Decodes encoded artwork bytes into a gpui image, for UI caches that read a
/// cover without starting playback.
pub use artwork::{decode as decode_artwork, decode_scaled as decode_artwork_scaled};
pub use envelope::{MusicTrack, analyze};
pub use mode::PlaybackMode;
pub use queue::{PlaybackQueue, QueueRemoval};
pub use session::{MediaSession, MediaTrackInfo};

/// A tag value with surrounding whitespace removed; `None` when it is blank.
pub fn non_empty(value: Option<&str>) -> Option<String> {
  value
    .map(str::trim)
    .filter(|value| !value.is_empty())
    .map(str::to_owned)
}

/// Artist and album joined for a secondary line.
pub fn subtitle(artist: Option<&str>, album: Option<&str>) -> Option<String> {
  let parts: Vec<String> = [artist, album].into_iter().filter_map(non_empty).collect();
  if parts.is_empty() {
    None
  } else {
    Some(parts.join(" - "))
  }
}
