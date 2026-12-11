use std::{
  path::PathBuf,
  rc::Rc,
  time::{Duration, Instant},
};

use woocraft::{
  ActiveTheme, Button, ButtonVariants as _, Dialog, DialogMode, Easing, Input, InputState,
  PlayerView, Sizable, Size, StyleSized as _, Transition,
  gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement as _, Render,
    ScrollHandle, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px, rems,
  },
  h_flex, transition, v_flex, window_border,
};

use crate::{
  actions::{OpenMedia, ToggleSidebar},
  i18n,
  library::Library,
  lyrics::{self, LyricsRequest, LyricsSession},
  media::{MediaSession, MediaSource},
  theme,
  ui::{self, BOTTOM_CHROME_HEIGHT_REM, TITLEBAR_HEIGHT_REM},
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

/// How long video chrome stays visible after the last pointer or playback
/// activity.
const AUTO_HIDE_DELAY: Duration = Duration::from_secs(5);
/// How often the idle loop checks the deadline. 250 ms keeps the hide within
/// a fifth of a second of the five-second mark without waking per frame.
const IDLE_TICK: Duration = Duration::from_millis(250);
const BOTTOM_GRADIENT_HEIGHT_REM: f32 = BOTTOM_CHROME_HEIGHT_REM + 2.0;
const TITLEBAR_GRADIENT_HEIGHT_REM: f32 = TITLEBAR_HEIGHT_REM + 2.0;

/// The application's root view.
pub struct BitWaveWindow {
  media: Entity<MediaSession>,
  player_view: Entity<PlayerView>,
  sidebar_visible: bool,
  library: Entity<Library>,
  lyrics: Entity<LyricsSession>,
  lyrics_scroll: ScrollHandle,
  lyrics_active: Option<usize>,
  lyrics_scroll_target: f32,
  page: ui::Page,
  active_playlist: Option<u64>,
  playlist_dialog: Option<PlaylistDialog>,
  controls_visible: bool,
  titlebar_visible: bool,
  pointer_in_bottom: bool,
  pointer_in_titlebar: bool,
  pointer_in_titlebar_gradient: bool,
  last_activity: Instant,
  was_idle_eligible: bool,
  _media_events: Subscription,
  _library_events: Subscription,
  _lyrics_events: Subscription,
  _appearance: Subscription,
}

/// The small form used for naming a new playlist.
struct PlaylistDialog {
  input: Entity<InputState>,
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
        self
          .library
          .update(cx, |library, cx| library.select_playlist(id, cx));
      }
      ui::SidebarAction::CreatePlaylist => {
        self.open_playlist_dialog(window, cx);
      }
    }
    self.note_activity(cx);
    cx.notify();
  }

  fn open_playlist_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let input =
      cx.new(|cx| InputState::text_field(cx).placeholder(i18n::t("playlist.name_placeholder")));
    input.update(cx, |input, cx| input.focus(window, cx));
    self.playlist_dialog = Some(PlaylistDialog { input });
    cx.notify();
  }

  fn finish_playlist_dialog(&mut self, name: String, cx: &mut Context<Self>) {
    self.playlist_dialog = None;
    if let Some(id) = self
      .library
      .update(cx, |library, cx| library.create_playlist(&name, cx))
    {
      self.page = ui::Page::Playlist;
      self.active_playlist = Some(id);
      self
        .library
        .update(cx, |library, cx| library.select_playlist(id, cx));
    }
    cx.notify();
  }

  /// Shows the video chrome and restarts the auto-hide deadline.
  fn note_activity(&mut self, cx: &mut Context<Self>) {
    self.last_activity = Instant::now();
    let changed = !self.controls_visible || !self.titlebar_visible;
    self.controls_visible = true;
    self.titlebar_visible = true;
    if changed {
      cx.notify();
    }
  }

  /// Shows the chrome without scheduling another render.
  fn show_controls(&mut self) {
    self.last_activity = Instant::now();
    self.controls_visible = true;
    self.titlebar_visible = true;
  }

  fn pointer_in_controls(&self) -> bool {
    self.pointer_in_bottom || self.pointer_in_titlebar || self.pointer_in_titlebar_gradient
  }

  fn on_pointer_moved(&mut self, _: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
    self.note_activity(cx);
  }

  fn on_pointer_down(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
    self.note_activity(cx);
  }

  fn on_bottom_hover(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
    self.pointer_in_bottom = *hovered;
    self.on_hover_changed(*hovered, cx);
  }

  fn on_titlebar_hover(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
    self.pointer_in_titlebar = *hovered;
    self.on_hover_changed(*hovered, cx);
  }

  fn on_titlebar_gradient_hover(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
    self.pointer_in_titlebar_gradient = *hovered;
    self.on_hover_changed(*hovered, cx);
  }

  fn on_hover_changed(&mut self, hovered: bool, cx: &mut Context<Self>) {
    if hovered {
      self.note_activity(cx);
    } else {
      // Leaving a control starts a fresh five-second countdown.
      self.last_activity = Instant::now();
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

  fn tick_idle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let (has_video, playing) = {
      let media = self.media.read(cx);
      (media.has_video(cx), media.is_playing(cx))
    };
    let eligible = has_video && playing;
    let mut changed = false;

    if !eligible {
      self.was_idle_eligible = false;
      self.last_activity = Instant::now();
      if !self.controls_visible || !self.titlebar_visible {
        self.controls_visible = true;
        self.titlebar_visible = true;
        changed = true;
      }
    } else if !self.was_idle_eligible {
      // Start the countdown when playback starts, not from whenever the
      // pointer last moved before the video appeared.
      self.was_idle_eligible = true;
      changed = !self.controls_visible || !self.titlebar_visible;
      self.show_controls();
    } else {
      if self.sidebar_visible && !self.titlebar_visible {
        self.titlebar_visible = true;
        changed = true;
      }

      if self.pointer_in_controls() {
        self.last_activity = Instant::now();
      } else if self.last_activity.elapsed() >= AUTO_HIDE_DELAY {
        if self.controls_visible {
          self.controls_visible = false;
          changed = true;
        }
        if !self.sidebar_visible && self.titlebar_visible {
          self.titlebar_visible = false;
          changed = true;
        }
        if changed {
          Self::hide_cursor(window, cx);
        }
      }
    }

    if changed {
      cx.notify();
    }
  }

  /// Hides the platform cursor through gpui's supported auto-hide path.
  ///
  /// gpui 0.1.22 has no public show/hide cursor method. A synthetic key-down
  /// with a character is the path its own input pipeline uses; F35 has no
  /// binding and the private-use character cannot reach the app's text input
  /// (there is none today). Replace this once gpui exposes a direct call.
  fn hide_cursor(window: &mut Window, cx: &mut Context<Self>) {
    // Dispatch after the current entity update has returned: the synthetic
    // key event must not re-enter this view while its state is still locked.
    cx.spawn_in(window, async move |this, cx| {
      cx.background_executor()
        .timer(Duration::from_millis(1))
        .await;
      let should_hide = this
        .update(cx, |this, _| !this.controls_visible)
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
            .add_filter(
              "Media",
              &[
                "mp4", "mkv", "webm", "mov", "avi", "mp3", "flac", "wav", "ogg", "opus", "m4a",
              ],
            )
            .pick_file()
        })
        .await;
      let Some(path) = picked else {
        return;
      };
      if this
        .update(cx, |this, cx| {
          this
            .media
            .update(cx, |media, cx| media.load(MediaSource::local(path), cx));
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
    let dialog = self.playlist_dialog.as_ref()?;
    let input = dialog.input.clone();
    let title = i18n::t("playlist.create");
    let confirm = i18n::t("common.create");
    let view = cx.entity();
    let close_view = view.clone();
    let cancel_view = view.clone();
    let confirm_view = view.clone();
    Some(
      Dialog::new("playlist-name-dialog")
        .mode(DialogMode::Modal)
        .width(rems(22.0).to_pixels(window.rem_size()))
        .title(title)
        .open(true)
        .on_close(move |_, cx| {
          close_view.update(cx, |this, cx| {
            this.playlist_dialog = None;
            cx.notify();
          });
        })
        .content(move |_, _, _| {
          let input = input.clone();
          let cancel_view = cancel_view.clone();
          let confirm_view = confirm_view.clone();
          v_flex()
            .container_gap(Size::Medium)
            .child(Input::new(&input).medium().w_full())
            .child(
              h_flex()
                .justify_end()
                .gap_2()
                .child(
                  Button::new("playlist-dialog-cancel")
                    .flat()
                    .medium()
                    .label(i18n::t("common.cancel"))
                    .on_click(move |_, _, cx| {
                      cancel_view.update(cx, |this, cx| {
                        this.playlist_dialog = None;
                        cx.notify();
                      });
                    }),
                )
                .child(
                  Button::new("playlist-dialog-confirm")
                    .medium()
                    .label(confirm.clone())
                    .on_click(move |_, _, cx| {
                      let name = confirm_view.update(cx, |this, cx| {
                        this
                          .playlist_dialog
                          .as_ref()
                          .map(|dialog| dialog.input.read(cx).value().to_string())
                          .unwrap_or_default()
                      });
                      confirm_view.update(cx, |this, cx| {
                        this.finish_playlist_dialog(name, cx);
                      });
                    }),
                ),
            )
            .into_any_element()
        })
        .into_any_element(),
    )
  }

  pub fn new(window: &mut Window, cx: &mut App, options: StartupOptions) -> Entity<Self> {
    cx.new(|cx| {
      let media = MediaSession::new(cx);
      let player_view = media.update(cx, |media, cx| media.create_view(cx));
      let library = Library::new(cx);
      let lyrics = lyrics::session(cx);

      // The session notifies for player reports, loads, and analysis updates.
      let media_events = cx.observe(&media, |this: &mut Self, media, cx| {
        // Pausing, ending, or unloading shows the chrome immediately; the
        // periodic idle loop handles the slower spatial checks.
        if !media.read(cx).is_playing(cx) {
          this.show_controls();
        }
        let request = {
          let media = media.read(cx);
          let title = media.title(cx);
          if media.has_video(cx) || title.is_none() {
            None
          } else {
            media.source_path().cloned().map(|path| LyricsRequest {
              path,
              title,
              artist: media.artist(cx),
              album: media.album(cx),
            })
          }
        };
        this
          .lyrics
          .update(cx, |lyrics, cx| lyrics.request(request, cx));
        cx.notify();
      });
      let library_events = cx.observe(&library, |_, _, cx| cx.notify());
      let lyrics_events = cx.observe(&lyrics, |this: &mut Self, _, cx| {
        this.lyrics_active = None;
        this.lyrics_scroll_target = 0.0;
        cx.notify();
      });

      // Follow the system light/dark appearance for the whole application.
      let appearance = cx.observe_window_appearance(window, |_, window, cx| {
        theme::apply_window_appearance(window, cx);
      });

      let this = Self {
        media,
        player_view,
        library,
        lyrics,
        lyrics_scroll: ScrollHandle::new(),
        lyrics_active: None,
        lyrics_scroll_target: 0.0,
        sidebar_visible: options.sidebar_visible,
        page: ui::Page::Player,
        active_playlist: None,
        playlist_dialog: None,
        controls_visible: true,
        titlebar_visible: true,
        pointer_in_bottom: false,
        pointer_in_titlebar: false,
        pointer_in_titlebar_gradient: false,
        last_activity: Instant::now(),
        was_idle_eligible: false,
        _media_events: media_events,
        _library_events: library_events,
        _lyrics_events: lyrics_events,
        _appearance: appearance,
      };
      this.start_idle_loop(window, cx);
      if let Some(path) = options.media {
        this.media.update(cx, |media, cx| {
          media.load(MediaSource::local(path), cx);
        });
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
    ) = {
      let media = self.media.read(cx);
      (
        media.has_video(cx),
        media.is_video_active(cx),
        media.position(cx),
        media.duration(cx),
        media.music_track(),
        media.track_generation(),
        media.is_playing(cx),
        media.title(cx),
        media.artist(cx),
        media.album(cx),
        media.cover(cx),
      )
    };
    let view = cx.entity();
    let previous_view = view.clone();
    let play_view = view.clone();
    let next_view = view.clone();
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

    // The title-bar wash is a separate deferred layer, constrained to the
    // player column so it never covers an expanded sidebar. It sits below the
    // title bar's priority-1 overlay.
    let titlebar_gradient = (has_video && self.titlebar_visible).then(|| {
      ui::chrome(
        div()
          .id("titlebar-gradient-hover")
          .absolute()
          .top_0()
          .left(rems(sidebar_width))
          .right_0()
          .h(rems(TITLEBAR_GRADIENT_HEIGHT_REM))
          .on_hover(cx.listener(Self::on_titlebar_gradient_hover))
          .child(ui::gradient(ui::GradientEdge::Top, cx.theme().background)),
      )
    });

    let has_track = now_title.is_some();
    let subtitle = if !has_track {
      i18n::t("sidebar.listen_hint")
    } else {
      let artist = now_artist
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
      let album = now_album
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
      match (artist, album) {
        (None, None) => i18n::t("sidebar.unknown_subtitle"),
        (artist, album) => [artist, album]
          .into_iter()
          .flatten()
          .collect::<Vec<_>>()
          .join(" - "),
      }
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
    let active_line = lyrics_state
      .lyrics()
      .and_then(|lyrics| lyrics.active_index(position));
    if active_line != self.lyrics_active {
      self.lyrics_active = active_line;
      self.lyrics_scroll_target = active_line
        .map(|index| ui::lyric_scroll_target(&self.lyrics_scroll, index))
        .unwrap_or(0.0);
    }

    // Library and playlist pages are intentionally empty for now; their
    // layouts will be designed separately. Video playback keeps the player
    // page fully transparent so the native surface stays untouched. Audio
    // playback gets the now-playing composition.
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
          scroll_target: self.lyrics_scroll_target,
        },
      ),
      ui::Page::Player => div().size_full().into_any_element(),
      ui::Page::Library | ui::Page::Playlist | ui::Page::Settings => div()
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
    let sidebar = ui::sidebar(
      cx,
      ui::SidebarProps {
        active_page: self.page,
        active_playlist: self.active_playlist,
        playlists: sidebar_playlists,
        now_playing,
        on_action: sidebar_action,
      },
    );

    // The bottom chrome grows by 2rem while video is present so its gradient
    // can fade out above the controls. Without video the control bar keeps its
    // original height and paints no gradient.
    let controls_layer: AnyElement = if self.controls_visible {
      let height = if has_video {
        BOTTOM_GRADIENT_HEIGHT_REM
      } else {
        BOTTOM_CHROME_HEIGHT_REM
      };
      let mut layer = div()
        .id("video-bottom-chrome")
        .absolute()
        .bottom_0()
        .left_0()
        .right_0()
        .h(rems(height))
        .on_hover(cx.listener(Self::on_bottom_hover));
      if has_video {
        layer = layer.child(
          div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(ui::gradient(
              ui::GradientEdge::Bottom,
              cx.theme().background,
            )),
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
      // Auto-hidden video chrome leaves only the 2px rail.
      div()
        .absolute()
        .bottom_0()
        .left_0()
        .right_0()
        .h(px(2.0))
        .child(ui::progress_rail(cx, position, duration))
        .into_any_element()
    };

    // Stage area. Layer order, bottom to top:
    //   1. base: PlayerView
    //   2. native: mpv composition surface
    //   3. overlay: the transport, deferred above the video
    //
    // The mpv surface stays attached for the player's lifetime; its transparent
    // background lets the base backdrop show while idle.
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
      .child(ui::video_overlay(
        ui::Stack::new()
          // The native video surface sits above the base layer, so the root's
          // mouse handlers do not see motion over the picture. This full-buffer
          // deferred layer wakes the chrome; it stays below the page so an
          // interactive library/playlist page receives its own clicks.
          .child(
            div()
              .id("video-activity-catcher")
              .size_full()
              .on_mouse_move(cx.listener(Self::on_pointer_moved))
              .on_mouse_down(MouseButton::Left, cx.listener(Self::on_pointer_down)),
          )
          .child(page_layer)
          .child(controls_layer),
      ));

    window_border().child(
      div()
        .id("bitwave-root")
        .relative()
        .size_full()
        .min_h_0()
        .bg(cx.theme().background)
        .text_color(cx.theme().foreground)
        .on_action(cx.listener(Self::open_media))
        .on_action(cx.listener(Self::toggle_sidebar))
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
        .when_some(titlebar_gradient, |this, gradient| this.child(gradient))
        // The title bar spans the whole window, including the sidebar, and is
        // mounted last so the deferred overlay is always painted above the
        // stage and its transport.
        .when(self.titlebar_visible, |this| {
          this.child(ui::title_bar(
            window,
            sidebar_width,
            self.sidebar_visible,
            cx.listener(Self::on_titlebar_hover),
          ))
        })
        .when_some(self.playlist_dialog_element(window, cx), |this, dialog| {
          this.child(dialog)
        }),
    )
  }
}
