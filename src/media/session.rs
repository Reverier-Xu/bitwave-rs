use std::{path::PathBuf, sync::Arc};

use woocraft::{
  Player, PlayerEvent, PlayerOptions, PlayerView,
  gpui::{App, AppContext as _, Context, Entity, IntoElement, RenderImage, Subscription, div},
};

use super::{MusicTrack, analyze_with_progress};

/// A request to load media.
///
/// Every trigger — the file picker, a future drop target, a recent-files row,
/// or a command-line argument — goes through this type and
/// [`MediaSession::load`], so analysis starts wherever playback does.
#[derive(Clone, Debug)]
pub struct MediaSource {
  path: PathBuf,
}

impl MediaSource {
  /// Creates a local file source.
  pub fn local(path: impl Into<PathBuf>) -> Self {
    Self { path: path.into() }
  }

  fn playback_target(&self) -> String {
    self.path.display().to_string()
  }
}

/// Owns the application's mpv player and the media state it exposes to the UI.
///
/// All media loading and waveform analysis run through [`Self::load`]; player
/// controls and state reads are the only other public surface. Views consume
/// this entity and never reach into mpv directly.
pub struct MediaSession {
  player: Entity<Player>,
  source_path: Option<PathBuf>,
  music_track: Option<Arc<MusicTrack>>,
  track_generation: u64,
  _player_events: Subscription,
}

impl MediaSession {
  pub fn new(cx: &mut App) -> Entity<Self> {
    cx.new(|cx| {
      // The composition surface has no paint of its own when mpv is idle or
      // letterboxing: keep it transparent so the window background (and its
      // rounded corners) shows through.
      let options = PlayerOptions::default()
        .option("background-color", "#00000000")
        // Album art is a video track to mpv. Keep it from opening a video
        // output, so audio-only media stays on the transparent idle surface
        // and only real video tracks play.
        .option("audio-display", "no")
        .option("cover-art-auto", "no");
      let player = cx.new(|cx| Player::new(cx, options));
      let player_events = cx.subscribe(&player, |_, _, _: &PlayerEvent, cx| cx.notify());
      Self {
        player,
        source_path: None,
        music_track: None,
        track_generation: 0,
        _player_events: player_events,
      }
    })
  }

  /// The current waveform envelope, or `None` while analysis is pending.
  pub fn music_track(&self) -> Option<Arc<MusicTrack>> {
    self.music_track.clone()
  }

  /// Identifies the current loaded source so a stale analysis can be ignored.
  pub fn track_generation(&self) -> u64 {
    self.track_generation
  }

  /// Builds the stage-only view for the root window.
  ///
  /// The view has no built-in transport bar; playback controls are composed by
  /// the UI layer as chrome above the video surface.
  pub fn create_view(&self, cx: &mut App) -> Entity<PlayerView> {
    let player = self.player.clone();
    cx.new(|cx| {
      PlayerView::new(&player, cx)
        .transport(|_, _, _| div().into_any_element())
        .transparent_stage()
    })
  }

  /// Loads a source and, for local files, starts waveform analysis.
  ///
  /// This is the single load entry point: do not call `Player::load` from a UI
  /// trigger, or the waveform will not be produced.
  pub fn load(&mut self, source: MediaSource, cx: &mut Context<Self>) {
    let generation = self.track_generation.wrapping_add(1);
    self.track_generation = generation;
    self.music_track = None;

    let target = source.playback_target();
    self.source_path = Some(source.path.clone());
    let loaded = self.player.update(cx, |player, _| player.load(&target));
    if let Err(error) = loaded {
      tracing::warn!(%error, source = %target, "failed to load media");
    } else {
      self.analyze(source.path, generation, cx);
    }
    cx.notify();
  }

  /// Streams partial envelopes and installs the final analyzed track.
  fn analyze(&mut self, path: PathBuf, generation: u64, cx: &mut Context<Self>) {
    let (track_tx, track_rx) = async_channel::unbounded();
    let analyzer = cx.background_executor().spawn(async move {
      let result = analyze_with_progress(&path, |partial| {
        let _ = track_tx.send_blocking(partial);
      });
      track_tx.close();
      result
    });

    cx.spawn(async move |this, cx| {
      // Render each partial envelope as it arrives; the final result below
      // replaces the last partial with the normalized, complete track.
      while let Ok(partial) = track_rx.recv().await {
        if this
          .update(cx, |this, cx| {
            if this.track_generation != generation {
              return;
            }
            this.music_track = Some(Arc::new(partial));
            cx.notify();
          })
          .is_err()
        {
          tracing::debug!("media session closed before analysis finished");
          return;
        }
      }

      match analyzer.await {
        Ok(track) => {
          if this
            .update(cx, |this, cx| {
              if this.track_generation != generation {
                return;
              }
              this.music_track = Some(Arc::new(track));
              cx.notify();
            })
            .is_err()
          {
            tracing::debug!("media session closed before analysis finished");
          }
        }
        Err(error) => tracing::warn!(%error, "music track analysis failed"),
      }
    })
    .detach();
  }

  /// Whether the player is actively playing an entry.
  pub fn is_playing(&self, cx: &App) -> bool {
    let state = self.player.read(cx).state();
    !state.idle && !state.paused && !state.eof && state.duration > 0.0
  }

  /// Toggles play / pause.
  pub fn toggle_playback(&self, cx: &mut App) {
    self.player.update(cx, |player, cx| {
      if let Err(error) = player.toggle_pause(cx) {
        tracing::warn!(%error, "failed to toggle playback");
      }
    });
  }

  /// Moves to the previous playlist entry.
  pub fn previous(&self, cx: &mut App) {
    self.player.update(cx, |player, _| {
      if let Err(error) = player.playlist_prev() {
        tracing::warn!(%error, "failed to go to the previous entry");
      }
    });
  }

  /// Moves to the next playlist entry.
  pub fn next(&self, cx: &mut App) {
    self.player.update(cx, |player, _| {
      if let Err(error) = player.playlist_next() {
        tracing::warn!(%error, "failed to go to the next entry");
      }
    });
  }

  /// Current playback position in seconds.
  pub fn position(&self, cx: &App) -> f64 {
    self.player.read(cx).state().position
  }

  /// Current media duration in seconds; zero while unknown.
  pub fn duration(&self, cx: &App) -> f64 {
    self.player.read(cx).state().duration
  }

  /// Seeks to `seconds`, clamped by mpv to the media duration.
  pub fn seek_to(&self, seconds: f64, cx: &mut App) {
    self.player.update(cx, |player, _| {
      if let Err(error) = player.seek_to(seconds) {
        tracing::warn!(%error, seconds, "failed to seek");
      }
    });
  }

  /// The local path of the current entry, when it was opened from disk.
  pub fn source_path(&self) -> Option<&PathBuf> {
    self.source_path.as_ref()
  }

  /// The current entry's title, as mpv resolves it from tags and filenames.
  pub fn title(&self, cx: &App) -> Option<String> {
    self.player.read(cx).state().title.clone()
  }

  /// The current entry's artist tag.
  pub fn artist(&self, cx: &App) -> Option<String> {
    self.player.read(cx).state().artist.clone()
  }

  /// The current entry's album tag.
  pub fn album(&self, cx: &App) -> Option<String> {
    self.player.read(cx).state().album.clone()
  }

  /// Artwork for the now-playing row: the live video frame when a video is
  /// showing, otherwise the embedded cover extracted during analysis.
  pub fn cover(&self, cx: &App) -> Option<Arc<RenderImage>> {
    self.player.read(cx).video_image().or_else(|| {
      self
        .music_track
        .as_ref()
        .and_then(|track| track.cover.clone())
    })
  }

  /// Whether the current entry has a video track, even while paused or ended.
  pub fn has_video(&self, cx: &App) -> bool {
    self.player.read(cx).state().has_video
  }

  /// Whether a video surface should be shown: a video track is loaded and the
  /// core is not idle.
  pub fn is_video_active(&self, cx: &App) -> bool {
    let state = self.player.read(cx).state();
    state.has_video && !state.idle
  }
}
