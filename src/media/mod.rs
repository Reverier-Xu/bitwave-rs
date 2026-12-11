//! Media domain.
//!
//! `session` owns the mpv player. The following submodules will build on it:
//!
//! - `controls`: playback commands (transport, volume, tracks, subtitles).
//! - `library`: media discovery and metadata management.
//! - `queue`: the playback queue and its navigation.
//!
//! None of them may be implemented as view code; views consume `MediaSession`
//! and the state it exposes. Every load trigger goes through
//! [`MediaSession::load`], which owns both playback and waveform analysis, so a
//! new trigger cannot accidentally skip the envelope.

mod music_track;
mod session;

pub use music_track::{MusicTrack, analyze_with_progress};
pub use session::{MediaSession, MediaSource};
