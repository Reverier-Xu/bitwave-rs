//! Lyrics domain.
//!
//! The registry resolves a request through dynamically registered providers.
//! The only centralized provider knowledge lives in [`register_builtin`]; no
//! other module enumerates providers or matches on a provider kind.

mod parser;
mod providers;
mod registry;
mod service;

use std::path::PathBuf;

pub use parser::{LyricLine, Lyrics};
pub use providers::{EmbeddedLyricsProvider, LocalLyricsProvider, NeteaseLyricsProvider};
pub use registry::{LyricsProvider, LyricsRegistry, ProviderFuture};
pub use service::{LyricsSession, LyricsState};
use woocraft::gpui::Entity;

/// Registers the built-in providers. This is the single place that owns the
/// set of shipped providers; the registry only knows the trait.
pub fn register_builtin(registry: &mut LyricsRegistry) {
  registry.register(LocalLyricsProvider);
  registry.register(EmbeddedLyricsProvider);
  registry.register(NeteaseLyricsProvider::new());
}

/// Creates the lyrics session used by the application.
pub fn session(cx: &mut woocraft::gpui::App) -> Entity<LyricsSession> {
  let mut registry = LyricsRegistry::new();
  register_builtin(&mut registry);
  LyricsSession::new(std::sync::Arc::new(registry), cx)
}

/// A request for lyrics for one track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LyricsRequest {
  pub path: PathBuf,
  pub title: Option<String>,
  pub artist: Option<String>,
  pub album: Option<String>,
}

impl LyricsRequest {
  /// Identity used to avoid refetching the same metadata on every player
  /// notification.
  pub(crate) fn identity(&self) -> String {
    format!(
      "{}\u{1f}{}\u{1f}{}\u{1f}{}",
      self.path.display(),
      self.title.as_deref().unwrap_or_default(),
      self.artist.as_deref().unwrap_or_default(),
      self.album.as_deref().unwrap_or_default()
    )
  }
}
