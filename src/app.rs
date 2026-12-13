use std::{
  collections::HashSet,
  path::PathBuf,
  rc::Rc,
  time::{Duration, Instant},
};

use woocraft::{
  ActiveTheme, Easing, InputState, Notification, NotificationCenter, NotificationPlacement,
  NotificationState, PlayerView, Theme, Transition,
  gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    ParentElement as _, Render, ScrollHandle, ScrollStrategy, StatefulInteractiveElement as _,
    Styled as _, Subscription, UniformListScrollHandle, Window, div, prelude::FluentBuilder as _,
    px, rems,
  },
  transition, v_flex, window_border,
};

use crate::{
  actions::{
    NextTrack, OpenMedia, PlayPause, PreviousTrack, TogglePlaybackMode, ToggleQueue,
    ToggleSettings, ToggleSidebar,
  },
  i18n,
  library::Library,
  lyrics::{self, LyricsRequest, LyricsSession},
  media::{self, MediaSession},
  ui::{self, CHROME_FADE_REM, RAIL_PX},
};

/// Startup switches, read from the command line.
pub struct StartupOptions {
  /// Whether the sidebar is expanded on the first frame.
  pub sidebar_visible: bool,
  /// A local file to load as soon as the window exists.
  pub media: Option<PathBuf>,
}

impl Default for StartupOptions {
  fn default() -> Self {
    Self {
      sidebar_visible: true,
      media: None,
    }
  }
}

impl StartupOptions {
  /// Parses `--sidebar`, `--no-sidebar`, `--media <path>`, and one positional
  /// media path. Unknown flags are ignored with a debug log.
  pub fn from_args() -> Self {
    let mut options = Self::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
      match arg.as_str() {
        "--sidebar" => options.sidebar_visible = true,
        "--no-sidebar" => options.sidebar_visible = false,
        "--media" => {
          if let Some(path) = args.next() {
            options.media = Some(PathBuf::from(path));
          }
        }
        _ => {
          if let Some(path) = arg.strip_prefix("--media=") {
            options.media = Some(PathBuf::from(path));
          } else if !arg.starts_with('-') {
            options.media = Some(PathBuf::from(arg));
          } else {
            tracing::debug!(%arg, "ignoring unknown command-line argument");
          }
        }
      }
    }
    options
  }
}

/// How often the idle loop checks the deadline. 250 ms keeps the hide within
/// a quarter of a second of the five-second mark without waking per frame.
const IDLE_TICK: Duration = Duration::from_millis(250);

/// The bottom chrome grows by [`CHROME_FADE_REM`] so its gradient can fade out
/// above the controls. The wash is drawn on every page, not only over video:
/// pages scroll under the transport and need the fade to stay legible.
fn bottom_chrome_height_rem() -> f32 {
  ui::transport_height() + CHROME_FADE_REM
}

/// The title-bar wash is exactly as tall as the title bar. It must not bleed
/// into the page content below.
fn titlebar_gradient_height_rem() -> f32 {
  ui::title_bar_height()
}

/// Shuffles a queue in place with a seeded xorshift: one shuffle per click
/// does not justify a random-number dependency.
fn shuffled(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
  let mut state = std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .map(|duration| duration.as_nanos() as u64)
    .unwrap_or(0x9E37_79B9_7F4A_7C15)
    | 1;
  for index in (1..paths.len()).rev() {
    state ^= state << 13;
    state ^= state >> 7;
    state ^= state << 17;
    let swap = (state % (index as u64 + 1)) as usize;
    paths.swap(index, swap);
  }
  paths
}

/// The application's root view.
pub struct BitWaveWindow {
  root_focus: FocusHandle,
  media: Entity<MediaSession>,
  player_view: Entity<PlayerView>,
  sidebar_visible: bool,
  library: Entity<Library>,
  lyrics: Entity<LyricsSession>,
  lyrics_scroll: ScrollHandle,
  page: ui::Page,
  library_view: ui::LibraryView,
  library_album: Option<String>,
  library_search: Entity<InputState>,
  last_library_query: String,
  library_scroll: UniformListScrollHandle,
  library_grid_scroll: UniformListScrollHandle,
  active_playlist: Option<u64>,
  playlist_scroll: UniformListScrollHandle,
  /// The page under the transport: the queue or player settings.
  drawer: Option<ui::DrawerPage>,
  /// The last page shown in the drawer, kept while it animates closed.
  last_drawer: Option<ui::DrawerPage>,
  queue_scroll: UniformListScrollHandle,
  /// Slider entities for the player settings page.
  settings: Entity<ui::PlayerSettingsState>,
  /// Materialized queue rows, keyed by queue generation and catalog revision
  /// so animation frames do not rebuild thousands of strings.
  queue_cache: Option<(u64, u64, Rc<Vec<crate::library::Track>>)>,
  playlist_dialog: Option<Entity<InputState>>,
  playlist_dialog_mode: PlaylistDialogMode,
  playlist_delete: Option<u64>,
  playlist_picker: Option<PlaylistPicker>,
  /// Increments for every dialog opening, so dialogs get fresh element state.
  dialog_seq: u64,
  notifications: Entity<NotificationState>,
  chrome: ui::ChromeVisibility,
  _media_events: Subscription,
  _library_events: Subscription,
  _search_events: Subscription,
  _lyrics_events: Subscription,
  _settings_events: Subscription,
  _appearance: Subscription,
}

/// What the open playlist-name dialog will do when confirmed.
#[derive(Clone, Debug, PartialEq, Eq)]
enum PlaylistDialogMode {
  Create,
  /// Create a playlist and seed it with these catalog track ids.
  CreateWithTracks(Vec<u64>),
  Rename(u64),
}

/// The open "add tracks from the library" dialog.
struct PlaylistPicker {
  /// Per-opening dialog element id.
  id: String,
  /// The playlist the confirmed selection is appended to.
  playlist: u64,
  search: Entity<InputState>,
  selected: HashSet<u64>,
  scroll: UniformListScrollHandle,
  _search_events: Subscription,
}

impl BitWaveWindow {
  /// Collapses or expands the navigation sidebar.
  fn toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
    self.sidebar_visible = !self.sidebar_visible;
    self.note_activity(cx);
  }

  fn on_sidebar_action(
    &mut self, action: ui::SidebarAction, window: &mut Window, cx: &mut Context<Self>,
  ) {
    match action {
      ui::SidebarAction::Page(page) => {
        self.page = page;
        if page != ui::Page::Playlist {
          self.active_playlist = None;
        }
      }
      ui::SidebarAction::Playlist(id) => {
        self.page = ui::Page::Playlist;
        self.active_playlist = Some(id);
        self.playlist_scroll.scroll_to_item(0, ScrollStrategy::Top);
        self
          .library
          .update(cx, |library, cx| library.select_playlist(id, cx));
      }
      ui::SidebarAction::CreatePlaylist => {
        self.open_playlist_dialog(window, cx);
      }
    }
    // The picker belongs to the playlist that was open when it launched, and
    // a page change should reveal the page instead of leaving the drawer over
    // it.
    self.playlist_picker = None;
    self.drawer = None;
    self.note_activity(cx);
    cx.notify();
  }

  fn open_playlist_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    self.dialog_seq = self.dialog_seq.wrapping_add(1);
    let input =
      cx.new(|cx| InputState::text_field(cx).placeholder(i18n::t("playlist.name_placeholder")));
    input.update(cx, |input, cx| input.focus(window, cx));
    self.playlist_dialog_mode = PlaylistDialogMode::Create;
    self.playlist_dialog = Some(input);
    cx.notify();
  }

  /// Opens the naming dialog over the active playlist, prefilled with its name.
  fn open_playlist_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let Some(id) = self.active_playlist else {
      return;
    };
    let name = self
      .library
      .read(cx)
      .playlists()
      .iter()
      .find(|playlist| playlist.id == id)
      .map(|playlist| playlist.name.clone())
      .unwrap_or_default();
    self.dialog_seq = self.dialog_seq.wrapping_add(1);
    let input =
      cx.new(|cx| InputState::text_field(cx).placeholder(i18n::t("playlist.name_placeholder")));
    input.update(cx, |input, cx| {
      input.set_value(name, window, cx);
      input.focus(window, cx);
    });
    self.playlist_dialog_mode = PlaylistDialogMode::Rename(id);
    self.playlist_dialog = Some(input);
    cx.notify();
  }

  /// Asks for confirmation before deleting the active playlist.
  fn open_playlist_delete(&mut self, cx: &mut Context<Self>) {
    self.dialog_seq = self.dialog_seq.wrapping_add(1);
    self.playlist_delete = self.active_playlist;
    cx.notify();
  }

  fn confirm_playlist_delete(&mut self, cx: &mut Context<Self>) {
    let Some(id) = self.playlist_delete.take() else {
      return;
    };
    self
      .library
      .update(cx, |library, cx| library.delete_playlist(id, cx));
    if self.active_playlist == Some(id) {
      self.active_playlist = None;
      self.playlist_picker = None;
    }
    cx.notify();
  }

  /// Opens the naming dialog and remembers that confirming should also file
  /// `tracks` into the new playlist.
  fn open_new_playlist_with_tracks(
    &mut self, tracks: Vec<u64>, window: &mut Window, cx: &mut Context<Self>,
  ) {
    self.dialog_seq = self.dialog_seq.wrapping_add(1);
    let input =
      cx.new(|cx| InputState::text_field(cx).placeholder(i18n::t("playlist.name_placeholder")));
    input.update(cx, |input, cx| input.focus(window, cx));
    self.playlist_dialog_mode = PlaylistDialogMode::CreateWithTracks(tracks);
    self.playlist_dialog = Some(input);
    cx.notify();
  }

  /// Creates or renames the playlist named in the open dialog.
  fn finish_playlist_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let Some(input) = self.playlist_dialog.take() else {
      return;
    };
    let name = input.read(cx).value().to_string();
    match self.playlist_dialog_mode.clone() {
      PlaylistDialogMode::Create => {
        match self
          .library
          .update(cx, |library, cx| library.create_playlist(&name, cx))
        {
          Some(id) => self.open_created_playlist(id, cx),
          None => self.notify_playlist_create_failed(window, cx),
        }
      }
      PlaylistDialogMode::CreateWithTracks(tracks) => {
        match self.library.update(cx, |library, cx| {
          library.create_playlist_with_tracks(&name, &tracks, cx)
        }) {
          Some(id) => self.open_created_playlist(id, cx),
          None => self.notify_playlist_create_failed(window, cx),
        }
      }
      PlaylistDialogMode::Rename(id) => {
        self
          .library
          .update(cx, |library, cx| library.rename_playlist(id, &name, cx));
      }
    }
    cx.notify();
  }

  /// Switches to a freshly created playlist so the result of the dialog is
  /// visible instead of only showing up in the sidebar.
  fn open_created_playlist(&mut self, id: u64, cx: &mut Context<Self>) {
    self.page = ui::Page::Playlist;
    self.active_playlist = Some(id);
    self.playlist_scroll.scroll_to_item(0, ScrollStrategy::Top);
    self
      .library
      .update(cx, |library, cx| library.select_playlist(id, cx));
  }

  /// Queues the visible rows from `start` without leaving the current page.
  fn play_paths(
    &mut self, paths: Vec<PathBuf>, start: usize, window: &mut Window, cx: &mut Context<Self>,
  ) {
    // The play affordances sit inside clickable cards and rows; the click must
    // play instead of also opening the album or toggling the row.
    cx.stop_propagation();
    if paths.is_empty() {
      return;
    }
    let snapshot = self.media.read(cx).snapshot(cx);
    let same_source = snapshot.source_path.as_deref() == paths.get(start).map(PathBuf::as_path);
    if same_source {
      self.media.update(cx, |media, cx| media.toggle_playback(cx));
      return;
    }
    if self
      .media
      .update(cx, |media, cx| media.play_queue(paths, start, cx))
      .is_err()
    {
      self.notify_media_load_failed(window, cx);
    }
  }

  fn play_shuffled(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
    let paths = shuffled(paths);
    self.play_paths(paths, 0, window, cx);
  }

  /// Queues `paths` right after the playing entry. Nothing playing starts the
  /// first path instead, which is what the menu item promises either way.
  fn play_next_tracks(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
    if self
      .media
      .update(cx, |media, cx| media.play_next(paths, cx))
      .is_err()
    {
      self.notify_media_load_failed(window, cx);
    }
  }

  /// Appends `paths` to the end of the queue.
  fn enqueue_tracks(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
    if self
      .media
      .update(cx, |media, cx| media.enqueue(paths, cx))
      .is_err()
    {
      self.notify_media_load_failed(window, cx);
    }
  }

  /// Opens the queue drawer, or folds it away when it is already showing.
  fn toggle_queue_drawer(&mut self, cx: &mut Context<Self>) {
    self.drawer = if self.drawer == Some(ui::DrawerPage::Queue) {
      None
    } else {
      if let Some(position) = self.media.read(cx).queue().position() {
        self
          .queue_scroll
          .scroll_to_item(position, ScrollStrategy::Center);
      }
      Some(ui::DrawerPage::Queue)
    };
    if let Some(page) = self.drawer {
      self.last_drawer = Some(page);
    }
    self.note_activity(cx);
    cx.notify();
  }

  /// Opens the player settings drawer, or folds it away when it is showing.
  fn toggle_settings_drawer(&mut self, cx: &mut Context<Self>) {
    self.drawer = if self.drawer == Some(ui::DrawerPage::Settings) {
      None
    } else {
      Some(ui::DrawerPage::Settings)
    };
    if let Some(page) = self.drawer {
      self.last_drawer = Some(page);
      self
        .media
        .update(cx, |media, cx| media.refresh_media_info(cx));
    }
    self.note_activity(cx);
    cx.notify();
  }

  /// Applies one slider from the settings page to the session.
  fn apply_player_setting(&mut self, event: ui::PlayerSettingsEvent, cx: &mut Context<Self>) {
    let ui::PlayerSettingsEvent::Changed(setting, value) = event;
    self.media.update(cx, |media, cx| match setting {
      ui::PlayerSetting::Volume => media.set_volume(value, cx),
      ui::PlayerSetting::Speed => media.set_speed(value, cx),
      ui::PlayerSetting::Balance => media.set_balance(value, cx),
      ui::PlayerSetting::AudioDelay => media.set_audio_delay(value, cx),
      ui::PlayerSetting::Brightness => media.set_brightness(value, cx),
      ui::PlayerSetting::Contrast => media.set_contrast(value, cx),
      ui::PlayerSetting::Saturation => media.set_saturation(value, cx),
      ui::PlayerSetting::Gamma => media.set_gamma(value, cx),
      ui::PlayerSetting::Hue => media.set_hue(value, cx),
      ui::PlayerSetting::Zoom => media.set_video_zoom(value, cx),
      ui::PlayerSetting::SubtitleDelay => media.set_subtitle_delay(value, cx),
      ui::PlayerSetting::SubtitleScale => media.set_subtitle_scale(value, cx),
      ui::PlayerSetting::SubtitlePosition => media.set_subtitle_position(value, cx),
    });
  }

  fn select_audio_track(&mut self, id: Option<i64>, window: &mut Window, cx: &mut Context<Self>) {
    if self
      .media
      .update(cx, |media, cx| media.set_audio_track(id, cx))
      .is_err()
    {
      self.notify_track_failed(window, cx);
    }
  }

  fn select_subtitle_track(
    &mut self, id: Option<i64>, window: &mut Window, cx: &mut Context<Self>,
  ) {
    if self
      .media
      .update(cx, |media, cx| media.set_subtitle_track(id, cx))
      .is_err()
    {
      self.notify_track_failed(window, cx);
    }
  }

  fn notify_track_failed(&self, window: &mut Window, cx: &mut App) {
    self.notifications.update(cx, |state, cx| {
      state.push(
        Notification::error(i18n::t("settings.track_failed")),
        window,
        cx,
      );
    });
  }

  /// Builds the player settings page from the current session values.
  fn settings_page_element(&mut self, cx: &mut Context<Self>) -> AnyElement {
    let snap = self.media.read(cx).snapshot(cx);
    let values = ui::PlayerSettingsValues {
      volume: snap.volume,
      speed: snap.speed,
      balance: snap.balance,
      audio_delay: snap.audio_delay,
      brightness: snap.brightness,
      contrast: snap.contrast,
      saturation: snap.saturation,
      gamma: snap.gamma,
      hue: snap.hue,
      zoom: snap.video_zoom,
      subtitle_delay: snap.subtitle_delay,
      subtitle_scale: snap.subtitle_scale,
      subtitle_position: snap.subtitle_position,
    };
    ui::sync_player_settings(&self.settings, &values, cx);

    let audio_info = {
      let mut parts = Vec::new();
      match (snap.title.as_deref(), snap.artist.as_deref()) {
        (Some(title), Some(artist)) => parts.push(format!("{title} · {artist}")),
        (Some(title), None) => parts.push(title.to_owned()),
        _ => {}
      }
      if let Some(codec) = snap.audio_codec.as_deref() {
        parts.push(codec.to_owned());
      }
      if let Some(rate) = snap.audio_sample_rate {
        parts.push(format!("{:.1} kHz", rate as f64 / 1000.0));
      }
      if let Some(channels) = snap.audio_channels {
        parts.push(format!("{channels} ch"));
      }
      if parts.is_empty() {
        i18n::t("settings.no_track")
      } else {
        parts.join(" · ")
      }
    };
    let video_info = {
      let mut parts = Vec::new();
      if let Some((width, height)) = snap.video_size {
        parts.push(format!("{width} × {height}"));
      }
      if let Some(codec) = snap.video_codec.as_deref() {
        parts.push(codec.to_owned());
      }
      if let Some(fps) = snap.video_fps {
        parts.push(format!("{fps:.2} fps"));
      }
      if parts.is_empty() {
        i18n::t("settings.no_video")
      } else {
        parts.join(" · ")
      }
    };
    let audio_view = cx.entity();
    let on_audio_track: ui::TrackSelectAction = Rc::new(move |id, window, cx| {
      audio_view.update(cx, |this, cx| this.select_audio_track(id, window, cx));
    });
    let subtitle_view = cx.entity();
    let on_subtitle_track: ui::TrackSelectAction = Rc::new(move |id, window, cx| {
      subtitle_view.update(cx, |this, cx| this.select_subtitle_track(id, window, cx));
    });

    ui::settings_page(
      cx,
      ui::PlayerSettingsProps {
        state: self.settings.clone(),
        values,
        audio_info,
        video_info,
        audio_tracks: snap.audio_tracks,
        subtitle_tracks: snap.subtitle_tracks,
        selected_audio: snap.selected_audio,
        selected_subtitle: snap.selected_subtitle,
        on_audio_track,
        on_subtitle_track,
      },
    )
  }

  /// Jumps to one queue position from the queue page.
  fn jump_queue(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
    if self
      .media
      .update(cx, |media, cx| media.jump_to(index, cx))
      .is_err()
    {
      self.notify_media_load_failed(window, cx);
    }
  }

  /// Removes one queue entry by position. Removing the playing entry loads the
  /// next one (or stops when the queue empties).
  fn remove_queue_entry(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
    if self
      .media
      .update(cx, |media, cx| media.remove_from_queue(index, cx))
      .is_err()
    {
      self.notify_media_load_failed(window, cx);
    }
  }

  fn set_playback_volume(&mut self, volume: f64, cx: &mut Context<Self>) {
    self
      .media
      .update(cx, |media, cx| media.set_volume(volume, cx));
  }

  /// Builds the queue page from the session queue and catalog metadata.
  ///
  /// The queue page shares the library's track rows: one `Track` per queue
  /// path, resolved from the catalog so titles, artists, durations, covers,
  /// and the right-click menu all match the rest of the application.
  fn queue_page_element(&mut self, cx: &mut Context<Self>) -> AnyElement {
    let (generation, position, playing) = {
      let media = self.media.read(cx);
      let queue = media.queue();
      let snapshot = media.snapshot(cx);
      (
        snapshot.queue_generation,
        queue.position(),
        snapshot.playing,
      )
    };
    let revision = self.library.read(cx).revision();
    let cached = match &self.queue_cache {
      Some((cached_generation, cached_revision, tracks))
        if *cached_generation == generation && *cached_revision == revision =>
      {
        Some(Rc::clone(tracks))
      }
      _ => None,
    };
    let tracks = match cached {
      Some(tracks) => tracks,
      None => {
        let paths = self.media.read(cx).queue().paths().to_vec();
        let built = {
          let library = self.library.read(cx);
          paths
            .iter()
            .map(|path| {
              if let Some(track) = library.track_for_path(path) {
                return track.clone();
              }
              // A file opened outside the catalog still gets a row; its parent
              // folder stands in for the artist so the row has a second line.
              crate::library::Track {
                id: 0,
                path: path.clone(),
                title: path
                  .file_stem()
                  .map(|stem| stem.to_string_lossy().into_owned())
                  .unwrap_or_else(|| path.display().to_string()),
                artist: path
                  .parent()
                  .map(|parent| parent.display().to_string())
                  .filter(|parent| !parent.is_empty()),
                album: None,
                duration_secs: None,
              }
            })
            .collect::<Vec<_>>()
        };
        let tracks = Rc::new(built);
        self.queue_cache = Some((generation, revision, Rc::clone(&tracks)));
        tracks
      }
    };

    let jump_view = cx.entity();
    let on_activate: ui::TrackActivateAction = Rc::new(move |_paths, index, window, cx| {
      jump_view.update(cx, |this, cx| this.jump_queue(index, window, cx));
    });
    let menus = self.track_menu_actions(cx);
    let covers = self.library.read(cx).cover_map();
    let cover_library = self.library.clone();
    let on_covers: ui::CoverRequestAction = Rc::new(move |keys, cx| {
      cover_library.update(cx, |library, cx| library.request_covers(keys, cx));
    });
    let remove_view = cx.entity();
    let on_remove: ui::QueueRemoveAction = Rc::new(move |index, window, cx| {
      remove_view.update(cx, |this, cx| this.remove_queue_entry(index, window, cx));
    });

    ui::queue_page(
      cx,
      ui::QueuePageProps {
        tracks,
        covers,
        current: position,
        playing,
        scroll: self.queue_scroll.clone(),
        menus,
        on_activate,
        on_covers,
        on_remove,
      },
    )
  }

  /// The callbacks every track and album menu shares: the playlist list and
  /// the three ways to move tracks between the queue and the catalog.
  fn track_menu_actions(&self, cx: &mut Context<Self>) -> ui::TrackMenuActions {
    let playlists = self
      .library
      .read(cx)
      .playlists()
      .iter()
      .map(|playlist| ui::PlaylistTarget::new(playlist.id, playlist.name.clone()))
      .collect::<Vec<_>>();

    let next_view = cx.entity();
    let play_next: ui::PlayNextAction = Rc::new(move |paths, window, cx| {
      next_view.update(cx, |this, cx| this.play_next_tracks(paths, window, cx));
    });
    let queue_view = cx.entity();
    let enqueue: ui::EnqueueAction = Rc::new(move |paths, window, cx| {
      queue_view.update(cx, |this, cx| this.enqueue_tracks(paths, window, cx));
    });
    let add_view = cx.entity();
    let add_to_playlist: ui::PlaylistAddAction = Rc::new(move |playlist, ids, window, cx| {
      add_view.update(cx, |this, cx| {
        this.add_tracks_to_playlist(playlist, ids, window, cx)
      });
    });
    let new_view = cx.entity();
    let new_playlist: ui::PlaylistCreateAction = Rc::new(move |ids, window, cx| {
      new_view.update(cx, |this, cx| {
        this.open_new_playlist_with_tracks(ids, window, cx)
      });
    });

    ui::TrackMenuActions {
      playlists: Rc::new(playlists),
      play_next,
      enqueue,
      add_to_playlist,
      new_playlist,
    }
  }

  /// Appends catalog tracks to a playlist and says what happened: the store
  /// skips duplicates, so "nothing was added" is a real outcome, not silence.
  fn add_tracks_to_playlist(
    &mut self, playlist_id: u64, ids: Vec<u64>, window: &mut Window, cx: &mut Context<Self>,
  ) {
    if ids.is_empty() {
      return;
    }
    let added = self.library.update(cx, |library, cx| {
      library.add_tracks_to_playlist(playlist_id, &ids, cx)
    });
    let name = self
      .library
      .read(cx)
      .playlists()
      .iter()
      .find(|playlist| playlist.id == playlist_id)
      .map(|playlist| playlist.name.clone())
      .unwrap_or_default();
    if added == 0 {
      self.notifications.update(cx, |state, cx| {
        state.push(
          Notification::info(i18n::t("playlist.already_added")),
          window,
          cx,
        );
      });
    } else {
      let message = format!("{} — {name}", i18n::t("playlist.added_to"));
      self.notifications.update(cx, |state, cx| {
        state.push(Notification::success(message), window, cx);
      });
    }
    cx.notify();
  }

  /// Opens the library picker over the active playlist.
  fn open_playlist_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let Some(id) = self.active_playlist else {
      return;
    };
    if self
      .library
      .read(cx)
      .playlists()
      .iter()
      .all(|playlist| playlist.id != id)
    {
      return;
    }
    self.dialog_seq = self.dialog_seq.wrapping_add(1);
    let search =
      cx.new(|cx| InputState::text_field(cx).placeholder(i18n::t("picker.search_placeholder")));
    search.update(cx, |input, cx| input.focus(window, cx));
    let search_events = cx.observe(&search, |_, _, cx| cx.notify());
    self.playlist_picker = Some(PlaylistPicker {
      id: format!("playlist-track-picker-{}", self.dialog_seq),
      playlist: id,
      search,
      selected: HashSet::new(),
      scroll: UniformListScrollHandle::new(),
      _search_events: search_events,
    });
    cx.notify();
  }

  fn close_playlist_picker(&mut self, cx: &mut Context<Self>) {
    self.playlist_picker = None;
    cx.notify();
  }

  fn toggle_picker_track(&mut self, id: u64, cx: &mut Context<Self>) {
    if let Some(picker) = self.playlist_picker.as_mut()
      && !picker.selected.remove(&id)
    {
      picker.selected.insert(id);
    }
    cx.notify();
  }

  /// Selects every currently filtered track, or clears the whole selection.
  fn set_picker_selection(&mut self, ids: &[u64], select: bool, cx: &mut Context<Self>) {
    if let Some(picker) = self.playlist_picker.as_mut() {
      if select {
        picker.selected.extend(ids.iter().copied());
      } else {
        picker.selected.clear();
      }
    }
    cx.notify();
  }

  /// Appends the picker's selection, in catalog order, and closes it.
  fn confirm_playlist_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let Some(picker) = self.playlist_picker.take() else {
      return;
    };
    let ids = self
      .library
      .read(cx)
      .tracks()
      .iter()
      .filter(|track| picker.selected.contains(&track.id))
      .map(|track| track.id)
      .collect::<Vec<_>>();
    self.add_tracks_to_playlist(picker.playlist, ids, window, cx);
    cx.notify();
  }

  fn set_library_view(&mut self, view: ui::LibraryView, cx: &mut Context<Self>) {
    self.library_view = view;
    self.library_album = None;
    self.library_scroll.scroll_to_item(0, ScrollStrategy::Top);
    self
      .library_grid_scroll
      .scroll_to_item(0, ScrollStrategy::Top);
    cx.notify();
  }

  /// Clears the search field and returns the visible lists to the top.
  fn clear_library_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    self.last_library_query.clear();
    self.library_search.update(cx, |input, cx| {
      input.set_value("", window, cx);
      input.focus(window, cx);
    });
    self.library_scroll.scroll_to_item(0, ScrollStrategy::Top);
    self
      .library_grid_scroll
      .scroll_to_item(0, ScrollStrategy::Top);
    cx.notify();
  }

  fn open_library_album(&mut self, key: Option<String>, cx: &mut Context<Self>) {
    self.library_album = key;
    self.library_scroll.scroll_to_item(0, ScrollStrategy::Top);
    self
      .library_grid_scroll
      .scroll_to_item(0, ScrollStrategy::Top);
    cx.notify();
  }

  /// Opens a folder picker and scans the chosen root into the catalog.
  fn add_library_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    cx.spawn_in(window, async move |this, cx| {
      let picked = cx
        .background_executor()
        .spawn(async move { rfd::FileDialog::new().pick_folder() })
        .await;
      let Some(root) = picked else {
        return;
      };
      let _ = this.update(cx, |this, cx| {
        this
          .library
          .update(cx, |library, cx| library.scan_folder(root, cx));
        cx.notify();
      });
    })
    .detach();
  }

  fn rescan_library(&mut self, cx: &mut Context<Self>) {
    self
      .library
      .update(cx, |library, cx| library.rescan_all(cx));
    cx.notify();
  }

  /// Opens a multi-file picker and imports the chosen media into the playlist.
  fn add_media_to_playlist(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let Some(playlist) = self.active_playlist else {
      return;
    };
    cx.spawn_in(window, async move |this, cx| {
      let picked = cx
        .background_executor()
        .spawn(async move {
          rfd::FileDialog::new()
            .add_filter("Media", crate::probe::MEDIA_EXTENSIONS)
            .pick_files()
        })
        .await;
      let Some(paths) = picked else {
        return;
      };
      let _ = this.update(cx, |this, cx| {
        this.library.update(cx, |library, cx| {
          library.import_into_playlist(playlist, paths, cx);
        });
        cx.notify();
      });
    })
    .detach();
  }

  fn remove_playlist_track(&mut self, track_id: u64, cx: &mut Context<Self>) {
    let Some(playlist) = self.active_playlist else {
      return;
    };
    self.library.update(cx, |library, cx| {
      library.remove_playlist_track(playlist, track_id, cx);
    });
  }

  /// Shows the load-failure notification. The session has already logged the
  /// error; the notification is what the user sees.
  fn notify_media_load_failed(&self, window: &mut Window, cx: &mut App) {
    self.notifications.update(cx, |state, cx| {
      state.push(
        Notification::error(i18n::t("media.load_failed")),
        window,
        cx,
      );
    });
  }

  fn notify_playlist_create_failed(&self, window: &mut Window, cx: &mut App) {
    self.notifications.update(cx, |state, cx| {
      state.push(
        Notification::error(i18n::t("playlist.create_failed")),
        window,
        cx,
      );
    });
  }

  /// Shows the video chrome and restarts the auto-hide deadline.
  fn note_activity(&mut self, cx: &mut Context<Self>) {
    if self.chrome.note_activity(Instant::now()) {
      cx.notify();
    }
  }

  fn on_pointer_moved(&mut self, _: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
    self.note_activity(cx);
  }

  fn on_pointer_down(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
    self.note_activity(cx);
  }

  fn on_previous_track(&mut self, _: &PreviousTrack, _: &mut Window, cx: &mut Context<Self>) {
    self.media.update(cx, |media, cx| media.previous(cx));
    self.note_activity(cx);
  }

  fn on_play_pause(&mut self, _: &PlayPause, window: &mut Window, cx: &mut Context<Self>) {
    // A focused button also turns Space into a keyboard click on key-up. If
    // one of the transport buttons kept focus after a click, that click would
    // toggle playback a second time and cancel this action.
    window.prevent_default();
    self.media.update(cx, |media, cx| media.toggle_playback(cx));
    self.note_activity(cx);
  }

  fn on_next_track(&mut self, _: &NextTrack, _: &mut Window, cx: &mut Context<Self>) {
    self.media.update(cx, |media, cx| media.next(cx));
    self.note_activity(cx);
  }

  fn on_toggle_queue(&mut self, _: &ToggleQueue, _: &mut Window, cx: &mut Context<Self>) {
    self.toggle_queue_drawer(cx);
  }

  fn on_toggle_playback_mode(
    &mut self, _: &TogglePlaybackMode, _: &mut Window, cx: &mut Context<Self>,
  ) {
    self.media.update(cx, |media, cx| media.cycle_mode(cx));
    self.note_activity(cx);
  }

  fn on_toggle_settings(&mut self, _: &ToggleSettings, _: &mut Window, cx: &mut Context<Self>) {
    self.toggle_settings_drawer(cx);
  }

  fn on_bottom_hover(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
    if self
      .chrome
      .set_hover(ui::HoverSource::Transport, *hovered, Instant::now())
    {
      cx.notify();
    }
  }

  fn on_titlebar_hover(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
    if self
      .chrome
      .set_hover(ui::HoverSource::TitleBar, *hovered, Instant::now())
    {
      cx.notify();
    }
  }

  /// Tracks whether the pointer is over the player page, without touching the
  /// auto-hide deadline.
  fn on_player_hover(&mut self, hovered: &bool, _: &mut Window, _: &mut Context<Self>) {
    self.chrome.set_player_hover(*hovered);
  }

  fn on_titlebar_gradient_hover(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
    if self
      .chrome
      .set_hover(ui::HoverSource::TitleBarWash, *hovered, Instant::now())
    {
      cx.notify();
    }
  }

  fn start_idle_loop(&self, window: &mut Window, cx: &mut Context<Self>) {
    cx.spawn_in(window, async move |this, cx| {
      loop {
        cx.background_executor().timer(IDLE_TICK).await;
        if this
          .update_in(cx, |this, window, cx| this.tick_idle(window, cx))
          .is_err()
        {
          break;
        }
      }
    })
    .detach();
  }

  /// Drives the chrome auto-hide state machine once per idle tick.
  fn tick_idle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    // The queue drawer is an interactive surface: video chrome must not slide
    // the transport it hangs from out from under the pointer.
    if self.drawer.is_some() {
      self.chrome.show(Instant::now());
    }
    let snap = self.media.read(cx).snapshot(cx);
    let changed = self.chrome.tick(
      Instant::now(),
      snap.has_video,
      snap.playing,
      self.sidebar_visible,
    );
    if changed {
      cx.notify();
      if self.should_hide_pointer() {
        self.hide_pointer(window, cx);
      }
    }
  }

  /// Whether the pointer belongs to a hidden runtime: the player page is the
  /// foreground surface, the pointer is over it, and it is not over any chrome
  /// control. That combination has no text input by construction.
  fn should_hide_pointer(&self) -> bool {
    self.drawer.is_none()
      && !self.chrome.controls_visible
      && self.page == ui::Page::Player
      && self.chrome.pointer_over_player_alone()
  }

  /// Hides the system pointer until the mouse moves again.
  ///
  /// gpui 0.1.22 offers no direct call:
  /// `Platform::hide_cursor_until_mouse_moves` is crate-private and
  /// [`CursorStyle`] has no hidden variant, so the only public route is a
  /// character-producing key event while the cursor-hide mode hides on typing.
  /// Dispatch a keystroke no binding can claim and no view consumes — F35
  /// carrying a private-use character — once [`Self::should_hide_pointer`]
  /// holds. Drop this the moment gpui exposes a direct call.
  fn hide_pointer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    // Dispatch after this update returns: a synthetic key event must not
    // re-enter the view while its state is still locked.
    cx.spawn_in(window, async move |this, cx| {
      cx.background_executor()
        .timer(Duration::from_millis(1))
        .await;
      let should_hide = this
        .update(cx, |this, _| this.should_hide_pointer())
        .unwrap_or(false);
      if !should_hide {
        return;
      }
      _ = cx.update(|window, cx| {
        window.dispatch_keystroke(
          Keystroke {
            modifiers: Modifiers::default(),
            key: "F35".to_owned(),
            key_char: Some("\u{E000}".to_owned()),
          },
          cx,
        );
      });
    })
    .detach();
  }

  /// Opens the platform file picker and loads the chosen media.
  fn open_media(&mut self, _: &OpenMedia, window: &mut Window, cx: &mut Context<Self>) {
    cx.spawn_in(window, async move |this, cx| {
      let picked = cx
        .background_executor()
        .spawn(async move {
          rfd::FileDialog::new()
            .add_filter("Media", crate::probe::MEDIA_EXTENSIONS)
            .pick_file()
        })
        .await;
      let Some(path) = picked else {
        return;
      };
      if this
        .update_in(cx, |this, window, cx| {
          if this
            .media
            .update(cx, |media, cx| media.load(path, cx))
            .is_err()
          {
            this.notify_media_load_failed(window, cx);
          }
        })
        .is_err()
      {
        tracing::debug!("window closed before the media picker returned");
      }
    })
    .detach();
  }

  fn playlist_dialog_element(
    &self, window: &mut Window, cx: &mut Context<Self>,
  ) -> Option<AnyElement> {
    let input = self.playlist_dialog.as_ref()?;
    let close_view = cx.entity();
    let confirm_view = close_view.clone();
    let id = format!("playlist-name-dialog-{}", self.dialog_seq);
    let (title, confirm_label) = match &self.playlist_dialog_mode {
      PlaylistDialogMode::Create => (i18n::t("playlist.create"), i18n::t("common.create")),
      PlaylistDialogMode::CreateWithTracks(_) => {
        (i18n::t("playlist.create"), i18n::t("common.create"))
      }
      PlaylistDialogMode::Rename(_) => (i18n::t("playlist.rename"), i18n::t("common.rename")),
    };
    Some(ui::playlist_dialog(
      id,
      input,
      window,
      title,
      confirm_label,
      move |_, cx| {
        close_view.update(cx, |this, cx| {
          this.playlist_dialog = None;
          cx.notify();
        });
      },
      move |window, cx| {
        confirm_view.update(cx, |this, cx| this.finish_playlist_dialog(window, cx));
      },
    ))
  }

  fn playlist_confirm_element(
    &self, window: &mut Window, cx: &mut Context<Self>,
  ) -> Option<AnyElement> {
    self.playlist_delete?;
    let close_view = cx.entity();
    let confirm_view = close_view.clone();
    Some(ui::confirm_dialog(
      format!("playlist-delete-dialog-{}", self.dialog_seq),
      window,
      i18n::t("playlist.delete"),
      i18n::t("playlist.delete_confirm"),
      i18n::t("common.delete"),
      move |_, cx| {
        close_view.update(cx, |this, cx| {
          this.playlist_delete = None;
          cx.notify();
        });
      },
      move |_, cx| {
        confirm_view.update(cx, |this, cx| this.confirm_playlist_delete(cx));
      },
    ))
  }

  /// Builds the open library picker from the live query and selection.
  fn playlist_picker_element(
    &self, window: &mut Window, cx: &mut Context<Self>,
  ) -> Option<AnyElement> {
    let picker = self.playlist_picker.as_ref()?;
    let query = picker.search.read(cx).value().to_string();
    let tracks = self.library.read(cx).search(&query);
    let filtered: Vec<u64> = tracks.iter().map(|track| track.id).collect();
    let all_selected =
      !filtered.is_empty() && filtered.iter().all(|id| picker.selected.contains(id));

    let toggle_view = cx.entity();
    let on_toggle: ui::PickerToggleAction = Rc::new(move |id, _, cx| {
      toggle_view.update(cx, |this, cx| this.toggle_picker_track(id, cx));
    });
    let filtered = Rc::new(filtered);
    let select_view = cx.entity();
    let on_select_all: ui::PickerSelectAction = Rc::new(move |select, _, cx| {
      let ids = (*filtered).clone();
      select_view.update(cx, |this, cx| this.set_picker_selection(&ids, select, cx));
    });
    let close_view = cx.entity();
    let on_close: ui::WindowAction = Rc::new(move |_, cx| {
      close_view.update(cx, |this, cx| this.close_playlist_picker(cx));
    });
    let confirm_view = cx.entity();
    let on_confirm: ui::WindowAction = Rc::new(move |window, cx| {
      confirm_view.update(cx, |this, cx| this.confirm_playlist_picker(window, cx));
    });

    Some(ui::track_picker(
      window,
      ui::TrackPickerProps {
        id: picker.id.clone(),
        tracks,
        selected: picker.selected.clone(),
        all_selected,
        search: picker.search.clone(),
        scroll: picker.scroll.clone(),
        on_toggle,
        on_select_all,
        on_close,
        on_confirm,
      },
    ))
  }

  /// Assembles the library page from the current catalog and page state.
  fn library_page_element(
    &self, window: &mut Window, cx: &mut Context<Self>, sidebar_width: f32,
  ) -> AnyElement {
    let query = self.library_search.read(cx).value().to_string();
    let (songs, albums, total_tracks, total_albums, total_duration, has_roots, scan, album) = {
      let library = self.library.read(cx);
      let songs = if query.trim().is_empty() {
        library.tracks().to_vec()
      } else {
        library.search(&query)
      };
      let total_duration = library
        .tracks()
        .iter()
        .filter_map(|track| track.duration_secs)
        .sum();
      let album = self
        .library_album
        .as_deref()
        .and_then(|key| library.album(key))
        .cloned();
      (
        songs,
        library.albums().to_vec(),
        library.tracks().len(),
        library.albums().len(),
        total_duration,
        !library.roots().is_empty(),
        library.scan_state().clone(),
        album,
      )
    };
    let snapshot = self.media.read(cx).snapshot(cx);
    let current = snapshot.source_path;
    let playing = snapshot.playing;

    let view = cx.entity();
    let on_view_view = view.clone();
    let on_view: ui::LibraryViewAction = Rc::new(move |kind, _window, cx| {
      on_view_view.update(cx, |this, cx| this.set_library_view(kind, cx));
    });
    let on_album_view = view.clone();
    let on_album: ui::AlbumOpenAction = Rc::new(move |key, _window, cx| {
      on_album_view.update(cx, |this, cx| this.open_library_album(key, cx));
    });
    let play_view = view.clone();
    let on_play: ui::PlayAction = Rc::new(move |paths, start, window, cx| {
      play_view.update(cx, |this, cx| this.play_paths(paths, start, window, cx));
    });
    let shuffle_view = view.clone();
    let on_shuffle: ui::ShuffleAction = Rc::new(move |paths, window, cx| {
      shuffle_view.update(cx, |this, cx| this.play_shuffled(paths, window, cx));
    });
    let add_view = view.clone();
    let on_add_folder: ui::WindowAction = Rc::new(move |window, cx| {
      add_view.update(cx, |this, cx| this.add_library_folder(window, cx));
    });
    let clear_view = view.clone();
    let on_clear_search: ui::WindowAction = Rc::new(move |window, cx| {
      clear_view.update(cx, |this, cx| this.clear_library_search(window, cx));
    });
    let rescan_view = view;
    let on_rescan: ui::WindowAction = Rc::new(move |_window, cx| {
      rescan_view.update(cx, |this, cx| this.rescan_library(cx));
    });

    let covers = self.library.read(cx).cover_map();
    let loading = self.library.read(cx).is_loading();
    let cover_library = self.library.clone();
    let on_covers: ui::CoverRequestAction = Rc::new(move |keys, cx| {
      cover_library.update(cx, |library, cx| library.request_covers(keys, cx));
    });
    let menus = self.track_menu_actions(cx);
    ui::library_page(
      cx,
      window,
      ui::LibraryPageProps {
        albums,
        songs,
        query,
        view: self.library_view,
        album,
        scan,
        loading,
        has_roots,
        total_tracks,
        total_albums,
        total_duration,
        search: self.library_search.clone(),
        covers,
        current,
        playing,
        scroll: self.library_scroll.clone(),
        grid_scroll: self.library_grid_scroll.clone(),
        on_covers,
        sidebar_width,
        on_view,
        on_album,
        on_play,
        on_shuffle,
        on_add_folder,
        on_rescan,
        on_clear_search,
        menus,
      },
    )
  }

  /// Assembles the playlist page from the selected playlist.
  fn playlist_page_element(&self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
    let playlist = self
      .active_playlist
      .and_then(|id| self.library.read(cx).playlist(id))
      .map(|detail| ui::PlaylistPage {
        id: detail.id,
        name: detail.name,
        tracks: detail.tracks,
      });
    let snapshot = self.media.read(cx).snapshot(cx);
    let current = snapshot.source_path;
    let playing = snapshot.playing;

    let view = cx.entity();
    let play_view = view.clone();
    let on_play: ui::PlayAction = Rc::new(move |paths, start, window, cx| {
      play_view.update(cx, |this, cx| this.play_paths(paths, start, window, cx));
    });
    let shuffle_view = view.clone();
    let on_shuffle: ui::ShuffleAction = Rc::new(move |paths, window, cx| {
      shuffle_view.update(cx, |this, cx| this.play_shuffled(paths, window, cx));
    });
    let remove_view = view.clone();
    let on_remove: ui::TrackRemoveAction = Rc::new(move |track_id, _window, cx| {
      remove_view.update(cx, |this, cx| this.remove_playlist_track(track_id, cx));
    });
    let add_view = view.clone();
    let on_add_from_library: ui::WindowAction = Rc::new(move |window, cx| {
      add_view.update(cx, |this, cx| this.open_playlist_picker(window, cx));
    });
    let import_view = view.clone();
    let on_import_files: ui::WindowAction = Rc::new(move |window, cx| {
      import_view.update(cx, |this, cx| this.add_media_to_playlist(window, cx));
    });
    let rename_view = view.clone();
    let on_rename: ui::WindowAction = Rc::new(move |window, cx| {
      rename_view.update(cx, |this, cx| this.open_playlist_rename(window, cx));
    });
    let delete_view = view;
    let on_delete: ui::WindowAction = Rc::new(move |_window, cx| {
      delete_view.update(cx, |this, cx| this.open_playlist_delete(cx));
    });

    let covers = self.library.read(cx).cover_map();
    let scan = self.library.read(cx).scan_state().clone();
    let cover_library = self.library.clone();
    let on_covers: ui::CoverRequestAction = Rc::new(move |keys, cx| {
      cover_library.update(cx, |library, cx| library.request_covers(keys, cx));
    });
    let menus = self.track_menu_actions(cx);
    ui::playlist_page(
      cx,
      ui::PlaylistPageProps {
        playlist,
        covers,
        scan,
        current,
        playing,
        scroll: self.playlist_scroll.clone(),
        on_covers,
        on_play,
        on_shuffle,
        on_remove,
        on_add_from_library,
        on_import_files,
        on_rename,
        on_delete,
        menus,
      },
    )
  }

  pub fn new(window: &mut Window, cx: &mut App, options: StartupOptions) -> Entity<Self> {
    cx.new(|cx| {
      let media = MediaSession::new(cx);
      let player_view = media.update(cx, |media, cx| media.create_view(cx));
      let library = Library::new(cx);
      let lyrics = lyrics::session(cx);
      let settings = cx.new(ui::PlayerSettingsState::new);

      // The session notifies for player reports, loads, and analysis updates.
      let media_events = cx.observe(&media, |this: &mut Self, media, cx| {
        let snap = media.read(cx).snapshot(cx);
        // Pausing, ending, or unloading shows the chrome immediately; the
        // periodic idle loop handles the slower spatial checks.
        if !snap.playing {
          this.chrome.show(Instant::now());
        }
        let request = match (snap.has_video, snap.source_path, snap.title) {
          (false, Some(path), title @ Some(_)) => Some(LyricsRequest {
            path,
            title,
            artist: snap.artist,
            album: snap.album,
          }),
          _ => None,
        };
        this
          .lyrics
          .update(cx, |lyrics, cx| lyrics.request(request, cx));
        cx.notify();
      });
      let library_events = cx.observe(&library, |_, _, cx| cx.notify());
      let library_search =
        cx.new(|cx| InputState::text_field(cx).placeholder(i18n::t("library.search_placeholder")));
      let search_events = cx.observe(&library_search, |this: &mut Self, input, cx| {
        let query = input.read(cx).value().to_string();
        if query != this.last_library_query {
          this.last_library_query = query;
          this.library_scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        cx.notify();
      });
      let lyrics_events = cx.observe(&lyrics, |_, _, cx| cx.notify());
      let settings_events = cx.subscribe(
        &settings,
        |this: &mut Self, _, event: &ui::PlayerSettingsEvent, cx| {
          this.apply_player_setting(*event, cx);
        },
      );

      // Follow the system light/dark appearance for the whole application.
      let appearance = cx.observe_window_appearance(window, |_, window, cx| {
        Theme::set_mode(window.appearance().into(), cx);
      });

      let notifications = cx.new(|_| NotificationState::new());
      let root_focus = cx.focus_handle();
      let this = Self {
        root_focus: root_focus.clone(),
        media,
        player_view,
        library,
        lyrics,
        lyrics_scroll: ScrollHandle::new(),
        sidebar_visible: options.sidebar_visible,
        page: ui::Page::Player,
        library_view: ui::LibraryView::default(),
        library_album: None,
        library_search,
        last_library_query: String::new(),
        library_scroll: UniformListScrollHandle::new(),
        library_grid_scroll: UniformListScrollHandle::new(),
        active_playlist: None,
        playlist_scroll: UniformListScrollHandle::new(),
        drawer: None,
        last_drawer: None,
        queue_scroll: UniformListScrollHandle::new(),
        settings,
        queue_cache: None,
        playlist_dialog: None,
        playlist_dialog_mode: PlaylistDialogMode::Create,
        playlist_delete: None,
        playlist_picker: None,
        dialog_seq: 0,
        notifications,
        chrome: ui::ChromeVisibility::new(Instant::now()),
        _media_events: media_events,
        _library_events: library_events,
        _search_events: search_events,
        _lyrics_events: lyrics_events,
        _settings_events: settings_events,
        _appearance: appearance,
      };
      root_focus.focus(window, cx);
      this.start_idle_loop(window, cx);
      if let Some(path) = options.media
        && this
          .media
          .update(cx, |media, cx| media.load(path, cx))
          .is_err()
      {
        this.notify_media_load_failed(window, cx);
      }
      this
    })
  }
}

impl Render for BitWaveWindow {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let (
      has_video,
      video_active,
      position,
      duration,
      music_track,
      track_generation,
      playing,
      now_title,
      now_artist,
      now_album,
      now_cover,
      volume,
      mode,
    ) = {
      let snap = self.media.read(cx).snapshot(cx);
      (
        snap.has_video,
        snap.video_active,
        snap.position,
        snap.duration,
        snap.music_track,
        snap.track_generation,
        snap.playing,
        snap.title,
        snap.artist,
        snap.album,
        snap.cover,
        snap.volume,
        snap.mode,
      )
    };
    let view = cx.entity();
    let previous_view = view.clone();
    let play_view = view.clone();
    let next_view = view.clone();
    let queue_view = view.clone();
    let volume_view = view.clone();
    let mode_view = view.clone();
    let settings_view = view.clone();
    let progress = ui::MusicProgress::new("music-progress", position, duration)
      .track(music_track)
      .generation(track_generation)
      .playing(playing)
      .on_seek(move |seconds, _, cx| {
        view.update(cx, |this, cx| {
          this
            .media
            .update(cx, |media, cx| media.seek_to(seconds, cx));
        });
      })
      .on_previous(move |_, cx| {
        previous_view.update(cx, |this, cx| {
          this.media.update(cx, |media, cx| media.previous(cx));
        });
      })
      .on_play_pause(move |_, cx| {
        play_view.update(cx, |this, cx| {
          this.media.update(cx, |media, cx| media.toggle_playback(cx));
        });
      })
      .on_next(move |_, cx| {
        next_view.update(cx, |this, cx| {
          this.media.update(cx, |media, cx| media.next(cx));
        });
      })
      .on_toggle_queue(move |_, cx| {
        queue_view.update(cx, |this, cx| this.toggle_queue_drawer(cx));
      })
      .on_volume(move |volume, _, cx| {
        volume_view.update(cx, |this, cx| this.set_playback_volume(volume, cx));
      })
      .volume(volume)
      .mode(mode)
      .queue_open(self.drawer == Some(ui::DrawerPage::Queue))
      .settings_open(self.drawer == Some(ui::DrawerPage::Settings))
      .on_toggle_settings(move |_, cx| {
        settings_view.update(cx, |this, cx| this.toggle_settings_drawer(cx));
      })
      .on_cycle_mode(move |_, cx| {
        mode_view.update(cx, |this, cx| {
          this.media.update(cx, |media, cx| media.cycle_mode(cx));
        });
      });

    let sidebar_width = transition(
      ("bitwave-sidebar", "width"),
      if self.sidebar_visible {
        ui::SIDEBAR_WIDTH_REM
      } else {
        0.0
      },
      Transition::new(Duration::from_millis(180))
        .easing(Easing::Custom(Rc::new(ui::ease_out_expo))),
      window,
      cx,
    );

    // The drawer rises from the bottom and carries the transport with it until
    // the control row meets the title bar. One transition drives the transport
    // offset, the drawer height, and the gradient-to-solid crossfade, so the
    // three cannot drift apart mid-animation.
    let rem_size = f32::from(window.rem_size()).max(1.0);
    // The stage lives inside the client-decorated window's padded content
    // area. Sizing the drawer from the raw viewport would raise the transport
    // past the title bar by the shadow inset and clip its controls away.
    let paddings = woocraft::window_paddings(window);
    let content_height = f32::from(window.viewport_size().height)
      - f32::from(paddings.top)
      - f32::from(paddings.bottom);
    let content_height_rem = content_height / rem_size;
    // Top chrome is exactly three container heights: one for the title bar and
    // two for the transport. The drawer takes everything below it.
    let chrome_top_rem = ui::title_bar_height() + ui::transport_height();
    let drawer_target_rem = (content_height_rem - chrome_top_rem).max(0.0);
    let drawer_progress = transition(
      ("bitwave-drawer", "progress"),
      if self.drawer.is_some() { 1.0 } else { 0.0 },
      Transition::new(Duration::from_millis(260))
        .easing(Easing::Custom(Rc::new(ui::ease_out_expo))),
      window,
      cx,
    );
    let drawer_rem = drawer_target_rem * drawer_progress;
    let drawer_open = self.drawer.is_some();
    let drawer_content =
      (drawer_progress > 0.001).then(|| match self.drawer.or(self.last_drawer) {
        Some(ui::DrawerPage::Queue) => self.queue_page_element(cx),
        Some(ui::DrawerPage::Settings) => self.settings_page_element(cx),
        None => div().into_any_element(),
      });
    // The drawer is its own layer between the page and the transport. Because
    // the layer itself is the occluder, both pointer and wheel hitboxes stop
    // at it for the entire open/close animation; child hitboxes on its own
    // page remain in front and still receive events.
    let drawer_layer: Option<AnyElement> = drawer_content.map(|page| {
      // The drawer itself is the occluder: it covers the page below it and
      // blocks pointer and wheel hitboxes during the whole open/close
      // animation. Its child page still receives events because descendant
      // hitboxes are in front of this one.
      div()
        .absolute()
        .bottom_0()
        .left_0()
        .right_0()
        .h(rems(drawer_rem))
        .overflow_hidden()
        .bg(cx.theme().background)
        .occlude()
        .child(div().absolute().top_0().left_0().size_full().child(page))
        .into_any_element()
    });

    // The title-bar wash is a separate deferred layer, constrained to the
    // player column so it never covers an expanded sidebar. It sits below the
    // title bar's own deferred layer. While the drawer is open the wash turns
    // solid, and since the transport has risen to the title bar the two read
    // as one surface.
    let titlebar_backdrop = self.chrome.titlebar_visible.then(|| {
      let mut layer = div()
        .id("titlebar-gradient-hover")
        .absolute()
        .top_0()
        .left(rems(sidebar_width))
        .right_0()
        .h(rems(titlebar_gradient_height_rem()))
        .on_hover(cx.listener(Self::on_titlebar_gradient_hover));
      layer = layer.child(
        div()
          .absolute()
          .top_0()
          .left_0()
          .size_full()
          .opacity(1.0 - drawer_progress)
          .child(ui::gradient(ui::GradientEdge::Top, cx.theme().background)),
      );
      if drawer_progress > 0.0 {
        layer = layer.child(
          div()
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h(rems(ui::title_bar_height()))
            .bg(cx.theme().background)
            .opacity(drawer_progress),
        );
      }
      ui::chrome(layer).with_priority(ui::LAYER_STAGE)
    });

    let has_track = now_title.is_some();
    let subtitle = if !has_track {
      i18n::t("sidebar.listen_hint")
    } else {
      media::subtitle(now_artist.as_deref(), now_album.as_deref())
        .unwrap_or_else(|| i18n::t("sidebar.unknown_subtitle"))
    };
    let player_title = now_title.clone();
    let player_artist = now_artist.clone();
    let player_album = now_album.clone();
    let player_cover = now_cover.clone();
    let now_playing = ui::NowPlaying {
      title: now_title.unwrap_or_else(|| i18n::t("sidebar.nothing_playing")),
      subtitle,
      cover: now_cover,
    };

    let lyrics_state = self.lyrics.read(cx).state().clone();

    // Library and playlist pages are opaque surfaces over the stage. Video
    // playback keeps the player page fully transparent so the native surface
    // stays untouched; audio playback gets the now-playing composition.
    let page_layer: AnyElement = match self.page {
      ui::Page::Player if !has_video => ui::player_page(
        cx,
        window,
        ui::PlayerPageProps {
          title: player_title,
          artist: player_artist,
          album: player_album,
          cover: player_cover,
          lyrics: lyrics_state,
          position,
          sidebar_width,
          scroll: self.lyrics_scroll.clone(),
        },
      ),
      ui::Page::Player => div().size_full().into_any_element(),
      ui::Page::Library => self.library_page_element(window, cx, sidebar_width),
      ui::Page::Playlist => self.playlist_page_element(window, cx),
      ui::Page::Settings => div()
        .size_full()
        .bg(cx.theme().background)
        .into_any_element(),
    };

    let sidebar_playlists = self
      .library
      .read(cx)
      .playlists()
      .iter()
      .map(|playlist| ui::SidebarPlaylist::new(playlist.id, playlist.name.clone()))
      .collect();
    let sidebar_view = cx.entity();
    let sidebar_action: ui::SidebarActionHandler = Rc::new(
      move |action: ui::SidebarAction, window: &mut Window, cx: &mut App| {
        sidebar_view.update(cx, |this, cx| this.on_sidebar_action(action, window, cx));
      },
    );
    let busy = {
      let library = self.library.read(cx);
      library.is_loading() || library.scan_state().is_busy()
    };
    let sidebar = ui::sidebar(
      cx,
      ui::SidebarProps {
        active_page: self.page,
        active_playlist: self.active_playlist,
        playlists: sidebar_playlists,
        now_playing,
        busy,
        on_action: sidebar_action,
      },
    );

    // The bottom chrome grows by [`CHROME_FADE_REM`] so its gradient can fade
    // out above the controls. It rides at the drawer's top edge, so the
    // transport rises with the queue below it.
    let controls_visible = self.chrome.controls_visible || drawer_open || drawer_progress > 0.001;
    let controls_layer: AnyElement = if controls_visible {
      let mut layer = div()
        .id("video-bottom-chrome")
        .absolute()
        .bottom(rems(drawer_rem))
        .left_0()
        .right_0()
        .h(rems(bottom_chrome_height_rem()))
        .on_hover(cx.listener(Self::on_bottom_hover))
        .occlude();
      layer = layer.child(
        div()
          .absolute()
          .top_0()
          .left_0()
          .size_full()
          .opacity(1.0 - drawer_progress)
          .child(ui::gradient(
            ui::GradientEdge::Bottom,
            cx.theme().background,
          )),
      );
      if drawer_progress > 0.0 {
        layer = layer.child(
          div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(cx.theme().background)
            .opacity(drawer_progress),
        );
      }
      layer
        .child(
          div()
            .absolute()
            .bottom_0()
            .left_0()
            .right_0()
            .child(progress),
        )
        .into_any_element()
    } else {
      // Auto-hidden video chrome leaves only the waveform rail.
      div()
        .absolute()
        .bottom_0()
        .left_0()
        .right_0()
        .h(px(RAIL_PX))
        .child(ui::progress_rail(cx, position, duration))
        .into_any_element()
    };

    // Stage area. Layer order, bottom to top:
    //   1. page: the player / library / playlist surface, plus the native video
    //      activity catcher
    //   2. drawer: the queue or player-settings page
    //   3. transport
    //   4. title-bar wash and title bar
    //
    // The layers share one deferred band and are ordered structurally: page,
    // drawer, transport. They stay below Woocraft's popovers (priority 1), so
    // menus opened from any of them paint above the transport.
    let page_layers = ui::Stack::new()
      // The native video surface sits above the base layer, so the root's
      // mouse handlers do not see motion over the picture. This full-buffer
      // deferred layer wakes the chrome; it stays below the page so an
      // interactive library/playlist page receives its own clicks.
      .child(
        div()
          .id("video-activity-catcher")
          .size_full()
          .on_hover(cx.listener(Self::on_player_hover))
          .on_mouse_move(cx.listener(Self::on_pointer_moved))
          .on_mouse_down(MouseButton::Left, cx.listener(Self::on_pointer_down)),
      )
      .child(page_layer);
    let mut overlay_stack =
      ui::Stack::new().child(ui::chrome(page_layers).with_priority(ui::LAYER_STAGE));
    if let Some(drawer) = drawer_layer {
      overlay_stack = overlay_stack.child(ui::chrome(drawer).with_priority(ui::LAYER_STAGE));
    }
    let overlay_stack =
      overlay_stack.child(ui::chrome(controls_layer).with_priority(ui::LAYER_STAGE));

    let stage = div()
      .relative()
      .flex_1()
      .min_h_0()
      .w_full()
      .child(self.player_view.clone())
      // Base-layer backdrop for the transparent idle mpv surface. The native
      // composition layer sits above it and still hides it while video is
      // opaque; the stage's rounded ancestor clip keeps the corners clean.
      .when(!video_active, |this| {
        this.child(
          div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(cx.theme().background),
        )
      })
      .child(
        div()
          .absolute()
          .top_0()
          .left_0()
          .size_full()
          .child(overlay_stack),
      );

    // Actions live on the outermost content node. With no focused element GPUI
    // dispatches a key to the dispatch-tree root; listeners on an inner div
    // would not be on that path, so global shortcuts would silently do nothing.
    div()
      .size_full()
      .track_focus(&self.root_focus)
      .on_action(cx.listener(Self::open_media))
      .on_action(cx.listener(Self::toggle_sidebar))
      .on_action(cx.listener(Self::on_previous_track))
      .on_action(cx.listener(Self::on_play_pause))
      .on_action(cx.listener(Self::on_next_track))
      .on_action(cx.listener(Self::on_toggle_queue))
      .on_action(cx.listener(Self::on_toggle_playback_mode))
      .on_action(cx.listener(Self::on_toggle_settings))
      .child(
        window_border().child(
          div()
            .id("bitwave-root")
            .relative()
            .size_full()
            .min_h_0()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_mouse_move(cx.listener(Self::on_pointer_moved))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_pointer_down))
            .child(
              div()
                .flex()
                .flex_row()
                .size_full()
                .min_h_0()
                // The wrapper animates its width while the sidebar keeps its
                // expanded width inside it, so collapsing clips the content
                // instead of squeezing it. The offset slides the sidebar out to
                // the left.
                .child(
                  div()
                    .relative()
                    .w(rems(sidebar_width))
                    .h_full()
                    .flex_shrink_0()
                    .overflow_hidden()
                    .child(
                      div()
                        .h_full()
                        .ml(rems(sidebar_width - ui::SIDEBAR_WIDTH_REM))
                        .child(sidebar),
                    )
                    // The divider rides the sidebar's animated right edge and is
                    // clipped away with it; when the sidebar is gone it is not
                    // rendered at all.
                    .when(sidebar_width > 0.0, |this| {
                      this.child(
                        div()
                          .absolute()
                          .top_0()
                          .right_0()
                          .h_full()
                          .w(px(1.0))
                          .bg(cx.theme().border),
                      )
                    }),
                )
                .child(v_flex().flex_1().min_w_0().min_h_0().child(stage)),
            )
            .when_some(titlebar_backdrop, |this, backdrop| this.child(backdrop))
            // The title bar spans the whole window, including the sidebar, and is
            // mounted last so the deferred overlay is always painted above the
            // stage and its transport.
            .when(self.chrome.titlebar_visible, |this| {
              this.child(ui::title_bar(
                window,
                sidebar_width,
                self.sidebar_visible,
                cx.listener(Self::on_titlebar_hover),
              ))
            })
            .when_some(self.playlist_dialog_element(window, cx), |this, dialog| {
              this.child(dialog)
            })
            .when_some(self.playlist_confirm_element(window, cx), |this, dialog| {
              this.child(dialog)
            })
            .when_some(self.playlist_picker_element(window, cx), |this, picker| {
              this.child(picker)
            })
            // Mounted on the deferred overlay layer so the transport, which is a
            // deferred layer itself, cannot paint over the notifications.
            .child(
              ui::chrome(
                div().absolute().top_0().left_0().size_full().child(
                  NotificationCenter::new(&self.notifications)
                    .placement(NotificationPlacement::BottomRight),
                ),
              )
              .with_priority(ui::LAYER_NOTIFICATIONS),
            ),
        ),
      )
  }
}

#[cfg(test)]
mod tests {
  use std::path::PathBuf;

  use super::shuffled;

  #[test]
  fn shuffle_keeps_every_entry() {
    let paths: Vec<PathBuf> = (0..8)
      .map(|index| PathBuf::from(format!("{index}.flac")))
      .collect();
    let mut values: Vec<String> = shuffled(paths.clone())
      .into_iter()
      .map(|path| path.display().to_string())
      .collect();
    let mut expected: Vec<String> = paths
      .into_iter()
      .map(|path| path.display().to_string())
      .collect();
    values.sort();
    expected.sort();
    assert_eq!(values, expected);
  }
}
