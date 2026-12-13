use std::{
  path::{Path, PathBuf},
  sync::Arc,
  time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Result, anyhow};
use woocraft::{
  Player, PlayerEvent, PlayerOptions, PlayerView, PropertyValue, Track as PlayerTrack, TrackKind,
  gpui::{
    App, AppContext as _, Context, Entity, IntoElement, RenderImage, Subscription, Task, div,
  },
};

use super::{
  MusicTrack, PlaybackMode, PlaybackQueue, QueueRemoval, analyze, artwork, mode, subtitles,
};
use crate::probe::Container;

/// What a running analysis reports back to the session.
enum AnalysisEvent {
  /// Artwork read from the container, available long before the decode ends.
  Cover(Option<Arc<RenderImage>>),
  /// A growing envelope, sent roughly every 150 ms while decoding.
  Partial(MusicTrack),
}

/// One selectable audio or subtitle track, cached from the player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaTrackInfo {
  pub id: i64,
  pub title: Option<String>,
  pub language: Option<String>,
  pub codec: Option<String>,
  pub selected: bool,
}

impl MediaTrackInfo {
  fn from_player(track: &PlayerTrack) -> Self {
    Self {
      id: track.id,
      title: track.title.clone(),
      language: track.lang.clone(),
      codec: track.codec.clone(),
      selected: track.selected,
    }
  }
}

/// Everything a view needs to draw the current playback state.
///
/// One read per frame: every player field comes from a single report, so a
/// view cannot render a title from one report next to a position from another.
pub struct PlaybackSnapshot {
  pub title: Option<String>,
  pub artist: Option<String>,
  pub album: Option<String>,
  /// Current playback position in seconds.
  pub position: f64,
  /// Current media duration in seconds; zero while unknown.
  pub duration: f64,
  pub playing: bool,
  /// Whether the current entry has a video track, even while paused or ended.
  pub has_video: bool,
  /// Whether a video surface should be shown: a video track is loaded and the
  /// core is not idle.
  pub video_active: bool,
  /// The live video frame when a video is showing, otherwise the embedded
  /// artwork decoded during analysis.
  pub cover: Option<Arc<RenderImage>>,
  /// The local path of the current entry.
  pub source_path: Option<PathBuf>,
  /// Playback volume, 0..=100.
  pub volume: f64,
  /// Playback order for end of file and the manual next / previous controls.
  pub mode: PlaybackMode,
  /// Playback speed multiplier.
  pub speed: f64,
  /// Stereo balance, -1 (left) ..= 1 (right).
  pub balance: f64,
  /// Audio delay in seconds.
  pub audio_delay: f64,
  /// Video brightness adjustment, -100..=100.
  pub brightness: f64,
  /// Video contrast adjustment, -100..=100.
  pub contrast: f64,
  /// Video saturation adjustment, -100..=100.
  pub saturation: f64,
  /// Video gamma adjustment, -100..=100.
  pub gamma: f64,
  /// Video hue adjustment, -100..=100.
  pub hue: f64,
  /// Video zoom, in mpv's log2 steps.
  pub video_zoom: f64,
  /// Source video size once a video track is configured.
  pub video_size: Option<(u32, u32)>,
  pub video_codec: Option<String>,
  pub video_fps: Option<f64>,
  pub audio_codec: Option<String>,
  pub audio_sample_rate: Option<i64>,
  pub audio_channels: Option<i64>,
  /// Selectable audio tracks, with the selected one flagged.
  pub audio_tracks: Vec<MediaTrackInfo>,
  /// Selectable subtitle tracks, with the selected one flagged.
  pub subtitle_tracks: Vec<MediaTrackInfo>,
  pub selected_audio: Option<i64>,
  pub selected_subtitle: Option<i64>,
  /// Subtitle delay in seconds.
  pub subtitle_delay: f64,
  /// Subtitle text scale, 1.0 being the style's own size.
  pub subtitle_scale: f64,
  /// Vertical subtitle position, 0 (top) ..= 150.
  pub subtitle_position: f64,
  /// Changes whenever the queue's entries change.
  pub queue_generation: u64,
  /// The current waveform envelope, or `None` while analysis is pending.
  pub music_track: Option<Arc<MusicTrack>>,
  /// Identifies the current loaded source so a stale analysis can be ignored.
  pub track_generation: u64,
}

/// The mpv options Bit Wave runs with.
fn player_options() -> PlayerOptions {
  // The composition surface has no paint of its own when mpv is idle or
  // letterboxing: keep it transparent so the window background (and its
  // rounded corners) shows through.
  PlayerOptions::default()
    .option("background-color", "#00000000")
    // Album art is a video track to mpv. Keep it from opening a video
    // output, so audio-only media stays on the transparent idle surface
    // and only real video tracks play.
    .option("audio-display", "no")
    .option("cover-art-auto", "no")
}

/// The container's artwork: the front cover when the file tags one, otherwise
/// its first visual, decoded on the calling background task.
fn cover_image(container: &mut Container) -> Option<Arc<RenderImage>> {
  container.cover().and_then(|bytes| artwork::decode(&bytes))
}

/// Owns the application's mpv player and the media state it exposes to the UI.
///
/// All media loading and waveform analysis run through [`Self::load`];
/// [`Self::snapshot`] and the playback commands are the only other public
/// surface. Views consume this entity and never reach into mpv directly.
pub struct MediaSession {
  player: Entity<Player>,
  source_path: Option<PathBuf>,
  music_track: Option<Arc<MusicTrack>>,
  /// Artwork read from the container metadata — the front cover when the file
  /// tags one, otherwise its first visual — decoded off the UI thread.
  cover: Option<Arc<RenderImage>>,
  /// The queue the current entry belongs to. A direct [`Self::load`] installs
  /// a one-entry queue; [`Self::play_queue`] installs the full list and drives
  /// next / previous / end of file through it, so every transition reloads and
  /// analyses the file.
  queue: PlaybackQueue,
  track_generation: u64,
  /// The running analysis. Loading another file overwrites it; dropping the
  /// task drops the report receiver, which stops the decode on its next report.
  analysis: Option<Task<()>>,
  /// The volume the UI asked for. Kept here so a slider move is visible on the
  /// next frame instead of waiting for mpv's property report.
  volume: f64,
  mode: PlaybackMode,
  speed: f64,
  balance: f64,
  audio_delay: f64,
  brightness: f64,
  contrast: f64,
  saturation: f64,
  gamma: f64,
  hue: f64,
  video_zoom: f64,
  subtitle_delay: f64,
  subtitle_scale: f64,
  subtitle_position: f64,
  video_codec: Option<String>,
  video_fps: Option<f64>,
  audio_codec: Option<String>,
  audio_sample_rate: Option<i64>,
  audio_channels: Option<i64>,
  audio_tracks: Vec<MediaTrackInfo>,
  subtitle_tracks: Vec<MediaTrackInfo>,
  selected_audio: Option<i64>,
  selected_subtitle: Option<i64>,
  /// Whether the current EOF has already been acted on, so an EndFile event
  /// and the `eof-reached` property for the same end cannot both advance.
  eof_advanced: bool,
  /// Bumped whenever the queue's entries change, so surfaces that materialize
  /// queue metadata can cache it across animation frames.
  queue_generation: u64,
  _player_events: Subscription,
}

impl MediaSession {
  pub fn new(cx: &mut App) -> Entity<Self> {
    cx.new(|cx| {
      let player = cx.new(|cx| Player::new(cx, player_options()));
      let player_events = cx.subscribe(&player, |this: &mut Self, _, event: &PlayerEvent, cx| {
        this.on_player_event(event, cx);
      });
      Self {
        player,
        source_path: None,
        music_track: None,
        cover: None,
        queue: PlaybackQueue::default(),
        track_generation: 0,
        analysis: None,
        volume: 100.0,
        mode: PlaybackMode::default(),
        speed: 1.0,
        balance: 0.0,
        audio_delay: 0.0,
        brightness: 0.0,
        contrast: 0.0,
        saturation: 0.0,
        gamma: 0.0,
        hue: 0.0,
        video_zoom: 0.0,
        subtitle_delay: 0.0,
        subtitle_scale: 1.0,
        subtitle_position: 100.0,
        video_codec: None,
        video_fps: None,
        audio_codec: None,
        audio_sample_rate: None,
        audio_channels: None,
        audio_tracks: Vec::new(),
        subtitle_tracks: Vec::new(),
        selected_audio: None,
        selected_subtitle: None,
        eof_advanced: false,
        queue_generation: 0,
        _player_events: player_events,
      }
    })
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

  /// Reads the player once and returns the state a view renders from.
  pub fn snapshot(&self, cx: &App) -> PlaybackSnapshot {
    let player = self.player.read(cx);
    let state = player.state();
    let playing = !state.idle && !state.paused && !state.eof && state.duration > 0.0;
    PlaybackSnapshot {
      title: state.title.clone(),
      artist: state.artist.clone(),
      album: state.album.clone(),
      position: state.position,
      duration: state.duration,
      playing,
      has_video: state.has_video,
      video_active: state.has_video && !state.idle,
      cover: player.video_image().or_else(|| self.cover.clone()),
      source_path: self.source_path.clone(),
      volume: self.volume,
      mode: self.mode,
      speed: self.speed,
      balance: self.balance,
      audio_delay: self.audio_delay,
      brightness: self.brightness,
      contrast: self.contrast,
      saturation: self.saturation,
      gamma: self.gamma,
      hue: self.hue,
      video_zoom: self.video_zoom,
      video_size: state.video_size,
      video_codec: self.video_codec.clone(),
      video_fps: self.video_fps,
      audio_codec: self.audio_codec.clone(),
      audio_sample_rate: self.audio_sample_rate,
      audio_channels: self.audio_channels,
      audio_tracks: self.audio_tracks.clone(),
      subtitle_tracks: self.subtitle_tracks.clone(),
      selected_audio: self.selected_audio,
      selected_subtitle: self.selected_subtitle,
      subtitle_delay: self.subtitle_delay,
      subtitle_scale: self.subtitle_scale,
      subtitle_position: self.subtitle_position,
      queue_generation: self.queue_generation,
      music_track: self.music_track.clone(),
      track_generation: self.track_generation,
    }
  }

  /// Loads `path` as a standalone entry and starts waveform analysis.
  ///
  /// This is the single load entry point: do not call `Player::load` from a UI
  /// trigger, or the waveform will not be produced. A file the player rejects
  /// leaves the previous entry's envelope, artwork, and path untouched; the
  /// error is returned for the caller to surface, and already logged here.
  pub fn load(&mut self, path: PathBuf, cx: &mut Context<Self>) -> Result<()> {
    let queue = PlaybackQueue::new(vec![path.clone()], 0).expect("one path is a valid queue");
    self.load_path(path, cx)?;
    // A single file still belongs in the queue: the queue page shows what is
    // playing, and "play next" extends it instead of replacing it.
    self.queue = queue;
    self.queue_generation = self.queue_generation.wrapping_add(1);
    cx.notify();
    Ok(())
  }

  /// Replaces the queue with `paths` and starts at `start` (clamped to the
  /// last entry). Returns an error for an empty list.
  pub fn play_queue(
    &mut self, paths: Vec<PathBuf>, start: usize, cx: &mut Context<Self>,
  ) -> Result<()> {
    let queue =
      PlaybackQueue::new(paths, start).ok_or_else(|| anyhow!("a queue needs one entry"))?;
    let path = queue
      .current()
      .expect("a non-empty queue always has a current entry")
      .to_path_buf();
    self.queue = queue;
    self.queue_generation = self.queue_generation.wrapping_add(1);
    if let Err(error) = self.load_path(path, cx) {
      self.queue.clear();
      self.queue_generation = self.queue_generation.wrapping_add(1);
      return Err(error);
    }
    Ok(())
  }

  /// The queue and cursor exposed to views. A directly loaded file is a
  /// one-entry queue; an empty queue means nothing has been loaded yet.
  pub fn queue(&self) -> &PlaybackQueue {
    &self.queue
  }

  /// Queues `paths` to play right after the current entry, without leaving the
  /// current one. Nothing playing yet starts the first queued path instead.
  pub fn play_next(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) -> Result<()> {
    if paths.is_empty() {
      return Ok(());
    }
    self.seed_queue_from_source();
    if self.queue.current().is_none() {
      return self.play_queue(paths, 0, cx);
    }
    self.queue.insert_after_current(paths);
    self.queue_generation = self.queue_generation.wrapping_add(1);
    cx.notify();
    Ok(())
  }

  /// Appends `paths` to the end of the queue. Nothing playing yet starts the
  /// first queued path instead.
  pub fn enqueue(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) -> Result<()> {
    if paths.is_empty() {
      return Ok(());
    }
    self.seed_queue_from_source();
    if self.queue.current().is_none() {
      return self.play_queue(paths, 0, cx);
    }
    self.queue.append(paths);
    self.queue_generation = self.queue_generation.wrapping_add(1);
    cx.notify();
    Ok(())
  }

  /// Makes a standalone source the first entry of the queue, so "play next"
  /// and "add to queue" extend the playing file instead of replacing it.
  fn seed_queue_from_source(&mut self) {
    if !self.queue.is_empty() {
      return;
    }
    let Some(path) = self.source_path.clone() else {
      return;
    };
    self.queue = PlaybackQueue::new(vec![path], 0).expect("one path is a valid queue");
    self.queue_generation = self.queue_generation.wrapping_add(1);
  }

  fn load_path(&mut self, path: PathBuf, cx: &mut Context<Self>) -> Result<()> {
    let target = path.display().to_string();
    self.eof_advanced = false;
    if let Err(error) = self.player.update(cx, |player, cx| {
      player.load(&target)?;
      player.play(cx)
    }) {
      tracing::warn!(%error, source = %target, "failed to load media");
      cx.notify();
      return Err(error);
    }

    let generation = self.track_generation.wrapping_add(1);
    self.track_generation = generation;
    self.music_track = None;
    self.cover = None;
    // Dropping the handle cancels the previous analysis: it owns the report
    // receiver, so its next report fails and the decode loop aborts within one
    // report interval instead of decoding the replaced file to the end.
    self.analysis = None;
    self.source_path = Some(path.clone());
    self.analyze(path, generation, cx);
    cx.notify();
    Ok(())
  }

  /// Advances the queue after the current entry ends. Delayed through the
  /// executor because this runs inside the player's own update: loading from
  /// there would re-enter the entity while it is still borrowed.
  fn on_player_event(&mut self, event: &PlayerEvent, cx: &mut Context<Self>) {
    // `EndFile` is not a reliable natural-end signal here: replacing the file
    // while advancing reports STOP, and the wrapper does not always forward
    // EOF. The observed `eof-reached` property is the one signal that is true
    // exactly when an entry finished playing.
    let natural_end = matches!(
      event,
      PlayerEvent::PropertyChanged { name, value }
        if name == "eof-reached" && matches!(value, PropertyValue::Flag(true))
    );
    if natural_end && !self.eof_advanced {
      self.eof_advanced = true;
      cx.spawn(async move |this, cx| {
        if this
          .update(cx, |this, cx| this.advance_after_end(cx))
          .is_err()
        {
          tracing::debug!("media session closed before the queue advanced");
        }
      })
      .detach();
    }
    let file_loaded = matches!(event, PlayerEvent::FileLoaded);
    if file_loaded
      || matches!(
        event,
        PlayerEvent::AudioReconfig | PlayerEvent::VideoReconfig | PlayerEvent::EndFile { .. }
      )
    {
      // Deferred because the player is still inside its own update while this
      // subscription runs; reading its track list here would re-enter it.
      cx.spawn(async move |this, cx| {
        let _ = this.update(cx, |this, cx| {
          // mpv auto-loads some neighbouring subtitles, but not every
          // suffixed name. Add the ones it missed before publishing the track
          // list, so the settings page sees one complete set of choices.
          if file_loaded {
            this.attach_external_subtitles(cx);
          }
          this.refresh_media_info(cx);
        });
      })
      .detach();
    }
    cx.notify();
  }

  /// Adds subtitles next to the video whose name starts with the video stem
  /// followed by a dot, such as `video.sc.ass` or `video.JPSC.ass`.
  ///
  /// mpv may already have loaded some of these through its own auto-detection;
  /// the external filenames already in its track list are skipped so a file is
  /// never offered twice. When the video has no embedded subtitle track and
  /// mpv has not selected one, the first discovered subtitle is selected;
  /// otherwise the additions stay off and only extend the track list.
  fn attach_external_subtitles(&mut self, cx: &mut Context<Self>) {
    let Some(video) = self.source_path.clone() else {
      return;
    };
    let inventory = {
      let player = self.player.read(cx);
      subtitle_inventory(player)
    };
    // A directory of music can be huge; do not scan it when the entry is
    // audio-only. External subtitles only make sense next to a video.
    if !inventory.has_video {
      return;
    }
    let candidates = subtitles::find_matching(&video);
    if candidates.is_empty() {
      return;
    }

    // An embedded subtitle track means the video already carries subtitles: do
    // not replace its selection. A selected track means mpv is already
    // displaying one, either embedded or auto-loaded, so leave it alone too.
    let mut select_next = !inventory.has_embedded && !inventory.has_selected;
    for candidate in candidates {
      if inventory
        .external_subtitles
        .iter()
        .any(|existing| same_file(existing, &candidate))
      {
        continue;
      }
      let path = candidate.to_string_lossy();
      let title = candidate
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
      let flag = if select_next { "select" } else { "auto" };
      if let Err(error) = self.player.update(cx, |player, _| {
        player.command("sub-add", &[path.as_ref(), flag, title.as_ref()])
      }) {
        tracing::warn!(%error, subtitle = %path, "failed to add external subtitle");
      } else {
        select_next = false;
      }
    }
  }

  /// Re-reads the current media's tracks and codecs for the settings page.
  /// Track lists are small; this runs on load and track changes, not per frame.
  pub fn refresh_media_info(&mut self, cx: &mut Context<Self>) {
    let (audio_tracks, subtitle_tracks, video_codec, audio_codec, sample_rate, channels, fps) = {
      let player = self.player.read(cx);
      let tracks = player.tracks();
      let audio_tracks = tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Audio)
        .map(MediaTrackInfo::from_player)
        .collect::<Vec<_>>();
      let subtitle_tracks = tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Subtitle)
        .map(MediaTrackInfo::from_player)
        .collect::<Vec<_>>();
      let pick_codec = |kind: TrackKind| {
        tracks
          .iter()
          .find(|track| track.kind == kind && track.selected)
          .or_else(|| tracks.iter().find(|track| track.kind == kind))
          .and_then(|track| track.codec.clone())
      };
      let fps = player
        .get_property::<f64>("container-fps")
        .ok()
        .filter(|fps| *fps > 0.0);
      (
        audio_tracks,
        subtitle_tracks,
        pick_codec(TrackKind::Video),
        pick_codec(TrackKind::Audio),
        player
          .get_property::<i64>("audio-params/samplerate")
          .ok()
          .filter(|rate| *rate > 0),
        player
          .get_property::<i64>("audio-params/channel-count")
          .ok()
          .filter(|channels| *channels > 0),
        fps,
      )
    };
    self.selected_audio = audio_tracks
      .iter()
      .find(|track| track.selected)
      .map(|track| track.id);
    self.selected_subtitle = subtitle_tracks
      .iter()
      .find(|track| track.selected)
      .map(|track| track.id);
    self.audio_tracks = audio_tracks;
    self.subtitle_tracks = subtitle_tracks;
    self.video_codec = video_codec;
    self.audio_codec = audio_codec;
    self.audio_sample_rate = sample_rate;
    self.audio_channels = channels;
    self.video_fps = fps;
    cx.notify();
  }

  /// Selects an audio track, or disables audio with `None`.
  pub fn set_audio_track(&mut self, id: Option<i64>, cx: &mut Context<Self>) -> Result<()> {
    self
      .player
      .update(cx, |player, _| player.set_audio_track(id))?;
    self.refresh_media_info(cx);
    Ok(())
  }

  /// Selects a subtitle track, or hides subtitles with `None`.
  pub fn set_subtitle_track(&mut self, id: Option<i64>, cx: &mut Context<Self>) -> Result<()> {
    self
      .player
      .update(cx, |player, _| player.set_subtitle_track(id))?;
    self.refresh_media_info(cx);
    Ok(())
  }

  pub fn set_subtitle_delay(&mut self, delay: f64, cx: &mut Context<Self>) {
    let delay = delay.clamp(-10.0, 10.0);
    self.subtitle_delay = delay;
    self.player.update(cx, |player, _| {
      if let Err(error) = player.set_subtitle_delay(delay) {
        tracing::warn!(%error, delay, "failed to set subtitle delay");
      }
    });
    cx.notify();
  }

  pub fn set_subtitle_scale(&mut self, scale: f64, cx: &mut Context<Self>) {
    let scale = scale.clamp(0.5, 2.0);
    self.subtitle_scale = scale;
    self.player.update(cx, |player, _| {
      if let Err(error) = player.set_subtitle_scale(scale) {
        tracing::warn!(%error, scale, "failed to set subtitle scale");
      }
    });
    cx.notify();
  }

  pub fn set_subtitle_position(&mut self, position: f64, cx: &mut Context<Self>) {
    let position = position.clamp(0.0, 150.0);
    self.subtitle_position = position;
    self.player.update(cx, |player, _| {
      if let Err(error) = player.set_subtitle_position(position) {
        tracing::warn!(%error, position, "failed to set subtitle position");
      }
    });
    cx.notify();
  }

  /// Streams artwork and partial envelopes, then installs the final track.
  fn analyze(&mut self, path: PathBuf, generation: u64, cx: &mut Context<Self>) {
    let (event_tx, event_rx) = async_channel::unbounded();
    let analyzer = cx.background_executor().spawn(async move {
      // One container per load: the same reader that yields the artwork also
      // walks the packets, so its metadata log is complete after the decode.
      let mut container = Container::open(&path)?;
      let cover = cover_image(&mut container);
      let missing_cover = cover.is_none();
      // The artwork is metadata, not audio: report it before the decode starts
      // so it reaches the UI with the first partial envelope. A failed report
      // means nobody is listening, so the decode never starts.
      if event_tx.send_blocking(AnalysisEvent::Cover(cover)).is_err() {
        return Ok(None);
      }
      let envelope = analyze(&mut container, |partial| {
        event_tx
          .send_blocking(AnalysisEvent::Partial(partial))
          .is_ok()
      });
      // A cancelled analysis skips the retry as well: the caller is gone and
      // the result would be discarded.
      if missing_cover && matches!(envelope, Ok(Some(_))) {
        // Some containers only publish their artwork in a tag at the end of the
        // file, which this reader has walked by the time the envelope is done:
        // ask it one more time, never a fresh one.
        let _ = event_tx.send_blocking(AnalysisEvent::Cover(cover_image(&mut container)));
      }
      event_tx.close();
      envelope
    });

    self.analysis = Some(cx.spawn(async move |this, cx| {
      // Install every report as it arrives; the final result below replaces the
      // last partial envelope with the normalized, complete track.
      while let Ok(event) = event_rx.recv().await {
        let updated = this.update(cx, |this, cx| {
          if this.track_generation != generation {
            return;
          }
          match event {
            AnalysisEvent::Cover(cover) => this.cover = cover,
            AnalysisEvent::Partial(track) => this.music_track = Some(Arc::new(track)),
          }
          cx.notify();
        });
        if updated.is_err() {
          tracing::debug!("media session closed before analysis finished");
          return;
        }
      }

      match analyzer.await {
        Ok(Some(track)) => {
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
        // The receiver is gone, so the decode stopped early: there is no final
        // envelope to install, and nothing failed.
        Ok(None) => {}
        Err(error) => tracing::warn!(%error, "music track analysis failed"),
      }
    }));
  }

  /// Toggles play / pause.
  pub fn toggle_playback(&self, cx: &mut App) {
    self.player.update(cx, |player, cx| {
      if let Err(error) = player.toggle_pause(cx) {
        tracing::warn!(%error, "failed to toggle playback");
      }
    });
  }

  /// Jumps to one queue entry, used by the queue page. The current entry is a
  /// no-op instead of a restart.
  pub fn jump_to(&mut self, index: usize, cx: &mut Context<Self>) -> Result<()> {
    let Some(path) = self.queue.select(index).map(Path::to_path_buf) else {
      return Ok(());
    };
    self.load_path(path, cx)
  }

  /// Sets the playback volume, clamped to 0..=100.
  pub fn set_volume(&mut self, volume: f64, cx: &mut Context<Self>) {
    let volume = volume.clamp(0.0, 100.0);
    self.volume = volume;
    self.player.update(cx, |player, _| {
      if let Err(error) = player.set_volume(volume) {
        tracing::warn!(%error, volume, "failed to set the playback volume");
      }
    });
    cx.notify();
  }

  /// The playback order currently in effect.
  pub fn mode(&self) -> PlaybackMode {
    self.mode
  }

  /// Switches the playback order without touching the current media.
  pub fn set_mode(&mut self, mode: PlaybackMode, cx: &mut Context<Self>) {
    if self.mode != mode {
      self.mode = mode;
      cx.notify();
    }
  }

  /// Advances to the next mode in the transport button's cycle.
  pub fn cycle_mode(&mut self, cx: &mut Context<Self>) {
    self.mode = self.mode.cycle();
    cx.notify();
  }

  /// Removes one queue entry. Removing the playing entry loads what follows
  /// (or the previous last entry when the tail was playing); emptying the
  /// queue stops playback.
  pub fn remove_from_queue(&mut self, index: usize, cx: &mut Context<Self>) -> Result<()> {
    match self.queue.remove(index) {
      QueueRemoval::Kept => {
        self.queue_generation = self.queue_generation.wrapping_add(1);
        cx.notify();
        Ok(())
      }
      QueueRemoval::Emptied => {
        self.stop_playback(cx);
        Ok(())
      }
      QueueRemoval::Moved => {
        self.queue_generation = self.queue_generation.wrapping_add(1);
        match self.queue.current().map(Path::to_path_buf) {
          Some(path) => self.load_path(path, cx),
          None => {
            self.stop_playback(cx);
            Ok(())
          }
        }
      }
    }
  }

  fn stop_playback(&mut self, cx: &mut Context<Self>) {
    self.player.update(cx, |player, _| {
      if let Err(error) = player.stop() {
        tracing::warn!(%error, "failed to stop playback");
      }
    });
    self.source_path = None;
    self.music_track = None;
    self.cover = None;
    self.analysis = None;
    self.track_generation = self.track_generation.wrapping_add(1);
    self.queue.clear();
    self.queue_generation = self.queue_generation.wrapping_add(1);
    self.eof_advanced = false;
    self.audio_tracks.clear();
    self.subtitle_tracks.clear();
    self.selected_audio = None;
    self.selected_subtitle = None;
    self.audio_codec = None;
    self.audio_sample_rate = None;
    self.audio_channels = None;
    self.video_codec = None;
    self.video_fps = None;
    cx.notify();
  }

  /// What automatic end-of-file playback should load.
  fn auto_index(&self) -> Option<usize> {
    let current = self.queue.position()?;
    let len = self.queue.paths().len();
    if len == 0 {
      return None;
    }
    Some(match self.mode {
      PlaybackMode::RepeatOne => current,
      PlaybackMode::Sequential => mode::next_index(current, len),
      PlaybackMode::Reverse => mode::previous_index(current, len),
      PlaybackMode::Random => random_other(current, len),
    })
  }

  fn manual_next_index(&self) -> Option<usize> {
    let current = self.queue.position()?;
    let len = self.queue.paths().len();
    if len == 0 {
      return None;
    }
    Some(match self.mode {
      PlaybackMode::Random => random_other(current, len),
      other => other.forward_index(current, len),
    })
  }

  fn manual_previous_index(&self) -> Option<usize> {
    let current = self.queue.position()?;
    let len = self.queue.paths().len();
    if len == 0 {
      return None;
    }
    Some(match self.mode {
      PlaybackMode::Random => random_other(current, len),
      other => other.backward_index(current, len),
    })
  }

  fn load_index(&mut self, index: usize, cx: &mut Context<Self>) -> Result<()> {
    let Some(path) = self.queue.set_position(index).map(Path::to_path_buf) else {
      return Ok(());
    };
    self.load_path(path, cx)
  }

  fn advance_after_end(&mut self, cx: &mut Context<Self>) {
    if let Some(index) = self.auto_index()
      && let Err(error) = self.load_index(index, cx)
    {
      tracing::warn!(%error, "failed to advance the playback queue");
    }
  }

  /// Moves to the previous queue entry according to the current mode. Single
  /// repeat is special only at end of file; its manual previous is sequential.
  pub fn previous(&mut self, cx: &mut Context<Self>) {
    if let Some(index) = self.manual_previous_index()
      && let Err(error) = self.load_index(index, cx)
    {
      tracing::warn!(%error, "failed to play the previous queue entry");
    }
  }

  /// Moves to the next queue entry according to the current mode.
  pub fn next(&mut self, cx: &mut Context<Self>) {
    if let Some(index) = self.manual_next_index()
      && let Err(error) = self.load_index(index, cx)
    {
      tracing::warn!(%error, "failed to play the next queue entry");
    }
  }

  /// Sets playback speed.
  pub fn set_speed(&mut self, speed: f64, cx: &mut Context<Self>) {
    let speed = speed.clamp(0.25, 4.0);
    self.speed = speed;
    self.player.update(cx, |player, _| {
      if let Err(error) = player.set_speed(speed) {
        tracing::warn!(%error, speed, "failed to set playback speed");
      }
    });
    cx.notify();
  }

  /// Sets stereo balance, -1 (left) ..= 1 (right).
  pub fn set_balance(&mut self, balance: f64, cx: &mut Context<Self>) {
    let balance = balance.clamp(-1.0, 1.0);
    self.balance = balance;
    self.player.update(cx, |player, _| {
      if let Err(error) = player.set_balance(balance) {
        tracing::warn!(%error, balance, "failed to set balance");
      }
    });
    cx.notify();
  }

  /// Sets the audio delay in seconds.
  pub fn set_audio_delay(&mut self, delay: f64, cx: &mut Context<Self>) {
    let delay = delay.clamp(-10.0, 10.0);
    self.audio_delay = delay;
    self.player.update(cx, |player, _| {
      if let Err(error) = player.set_audio_delay(delay) {
        tracing::warn!(%error, delay, "failed to set audio delay");
      }
    });
    cx.notify();
  }

  /// Sends one video adjustment to mpv; the caller has already stored it so
  /// the next frame shows the requested value immediately.
  fn apply_video_property(&self, property: &str, value: f64, cx: &mut Context<Self>) {
    self.player.update(cx, |player, _| {
      if let Err(error) = player.set_property(property, value) {
        tracing::warn!(%error, property, value, "failed to set video adjustment");
      }
    });
  }

  pub fn set_brightness(&mut self, value: f64, cx: &mut Context<Self>) {
    self.brightness = value.clamp(-100.0, 100.0);
    self.apply_video_property("brightness", self.brightness, cx);
    cx.notify();
  }

  pub fn set_contrast(&mut self, value: f64, cx: &mut Context<Self>) {
    self.contrast = value.clamp(-100.0, 100.0);
    self.apply_video_property("contrast", self.contrast, cx);
    cx.notify();
  }

  pub fn set_saturation(&mut self, value: f64, cx: &mut Context<Self>) {
    self.saturation = value.clamp(-100.0, 100.0);
    self.apply_video_property("saturation", self.saturation, cx);
    cx.notify();
  }

  pub fn set_gamma(&mut self, value: f64, cx: &mut Context<Self>) {
    self.gamma = value.clamp(-100.0, 100.0);
    self.apply_video_property("gamma", self.gamma, cx);
    cx.notify();
  }

  pub fn set_hue(&mut self, value: f64, cx: &mut Context<Self>) {
    self.hue = value.clamp(-100.0, 100.0);
    self.apply_video_property("hue", self.hue, cx);
    cx.notify();
  }

  /// Sets video zoom in mpv's log2 steps.
  pub fn set_video_zoom(&mut self, zoom: f64, cx: &mut Context<Self>) {
    let zoom = zoom.clamp(-1.5, 1.5);
    self.video_zoom = zoom;
    self.player.update(cx, |player, _| {
      if let Err(error) = player.set_property("video-zoom", zoom) {
        tracing::warn!(%error, zoom, "failed to set video zoom");
      }
    });
    cx.notify();
  }

  /// Seeks to `seconds`, clamped by mpv to the media duration.
  pub fn seek_to(&self, seconds: f64, cx: &mut App) {
    self.player.update(cx, |player, _| {
      if let Err(error) = player.seek_to(seconds) {
        tracing::warn!(%error, seconds, "failed to seek");
      }
    });
  }
}

/// What the current track list says before external subtitle discovery.
#[derive(Default)]
struct SubtitleInventory {
  /// The entry has a video track; audio libraries need no directory scan.
  has_video: bool,
  /// A subtitle track comes from the container, not an external file.
  has_embedded: bool,
  /// mpv already selected a subtitle track, embedded or external.
  has_selected: bool,
  /// The files mpv already knows as external subtitles. `Track` drops the
  /// filename, so read the property directly before adding our own matches.
  external_subtitles: Vec<PathBuf>,
}

fn subtitle_inventory(player: &Player) -> SubtitleInventory {
  let count = player.get_property::<i64>("track-list/count").unwrap_or(0);
  let mut inventory = SubtitleInventory::default();
  for index in 0..count {
    let kind = player
      .get_property::<String>(&format!("track-list/{index}/type"))
      .unwrap_or_default();
    match kind.as_str() {
      "video" => inventory.has_video = true,
      "sub" => {
        let external = player
          .get_property::<bool>(&format!("track-list/{index}/external"))
          .unwrap_or(false);
        if external {
          if let Ok(filename) =
            player.get_property::<String>(&format!("track-list/{index}/external-filename"))
          {
            inventory.external_subtitles.push(PathBuf::from(filename));
          }
        } else {
          inventory.has_embedded = true;
        }
        if player
          .get_property::<bool>(&format!("track-list/{index}/selected"))
          .unwrap_or(false)
        {
          inventory.has_selected = true;
        }
      }
      _ => {}
    }
  }
  inventory
}

/// Whether two paths name the same file. mpv may report an absolute path where
/// discovery produced a path relative to the video directory.
fn same_file(left: &Path, right: &Path) -> bool {
  if left == right {
    return true;
  }
  left
    .canonicalize()
    .ok()
    .zip(right.canonicalize().ok())
    .is_some_and(|(left, right)| left == right)
}

/// A random queue offset that never returns the current index. With one entry
/// the only sensible "other" is the entry itself, so it replays.
fn random_other(current: usize, len: usize) -> usize {
  if len <= 1 {
    return current;
  }
  let nanos = SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .map(|duration| duration.subsec_nanos() as usize)
    .unwrap_or(0);
  let offset = nanos % (len - 1) + 1;
  (current + offset) % len
}
