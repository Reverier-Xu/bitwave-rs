//! Async orchestration between the player and the provider registry.

use std::sync::Arc;

use woocraft::gpui::{App, AppContext as _, Context, Entity};

use super::{Lyrics, LyricsRegistry, LyricsRequest};

/// The UI-facing state of the lyric fetch.
#[derive(Clone, Default)]
pub enum LyricsState {
  #[default]
  Idle,
  Loading,
  Ready(Arc<Lyrics>),
  /// Providers were tried and none produced lyrics.
  Empty,
  /// At least one provider could not be consulted; the message is what the UI
  /// shows under the failure heading.
  Failed(String),
}

impl LyricsState {
  pub fn lyrics(&self) -> Option<&Lyrics> {
    match self {
      Self::Ready(lyrics) => Some(lyrics),
      _ => None,
    }
  }
}

/// Owns the current request, its async task, and the displayed state.
pub struct LyricsSession {
  registry: Arc<LyricsRegistry>,
  state: LyricsState,
  key: Option<String>,
  generation: u64,
}

impl LyricsSession {
  pub fn new(registry: Arc<LyricsRegistry>, cx: &mut App) -> Entity<Self> {
    cx.new(|_| Self {
      registry,
      state: LyricsState::Idle,
      key: None,
      generation: 0,
    })
  }

  pub fn state(&self) -> &LyricsState {
    &self.state
  }

  /// Requests lyrics for the current track, or clears them when there is no
  /// audio source. Identical metadata does not start a second fetch.
  pub fn request(&mut self, request: Option<LyricsRequest>, cx: &mut Context<Self>) {
    let key = request.as_ref().map(LyricsRequest::identity);
    if key == self.key {
      return;
    }
    self.key = key;
    self.generation = self.generation.wrapping_add(1);
    let generation = self.generation;

    let Some(request) = request else {
      self.state = LyricsState::Idle;
      cx.notify();
      return;
    };

    self.state = LyricsState::Loading;
    cx.notify();

    let registry = self.registry.clone();
    cx.spawn(async move |this, cx| {
      let found = registry.resolve(&request).await;
      this
        .update(cx, |this, cx| {
          if this.generation != generation {
            return;
          }
          this.state = match found {
            Ok(Some(lyrics)) => LyricsState::Ready(Arc::new(lyrics)),
            Ok(None) => LyricsState::Empty,
            Err(error) => {
              tracing::warn!(%error, "lyrics lookup failed");
              LyricsState::Failed(error.to_string())
            }
          };
          cx.notify();
        })
        .ok();
    })
    .detach();
  }
}
