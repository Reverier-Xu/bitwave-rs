//! Player settings drawer page.
//!
//! The page is split into an audio card and a video card. Each card has an
//! information band (what is playing / what video is loaded) and a control
//! area with one aligned slider row per setting, so the two sections read the
//! same instead of a pile of differently sized widgets.

use woocraft::{
  ActiveTheme, Button, ButtonVariants as _, Icon, IconName, PopupMenuItem, Scroll, ScrollbarShow,
  Sizable, Size, Slider, SliderEvent, SliderOrigin, SliderState, StyledExt as _,
  gpui::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, EventEmitter, IntoElement,
    ParentElement as _, Styled as _, Subscription, div, rems,
  },
  h_flex, v_flex,
};

use crate::{
  i18n,
  media::MediaTrackInfo,
  ui::{TrackSelectAction, drawer_header},
};

/// One player control exposed by the settings page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerSetting {
  Volume,
  Speed,
  Balance,
  AudioDelay,
  Brightness,
  Contrast,
  Saturation,
  Gamma,
  Hue,
  Zoom,
  SubtitleDelay,
  SubtitleScale,
  SubtitlePosition,
}

impl PlayerSetting {
  pub const AUDIO: [Self; 4] = [Self::Volume, Self::Speed, Self::Balance, Self::AudioDelay];
  pub const VIDEO: [Self; 9] = [
    Self::Brightness,
    Self::Contrast,
    Self::Saturation,
    Self::Gamma,
    Self::Hue,
    Self::Zoom,
    Self::SubtitleDelay,
    Self::SubtitleScale,
    Self::SubtitlePosition,
  ];

  /// `(minimum, maximum, step)` for the slider.
  fn spec(self) -> (f32, f32, f32) {
    match self {
      Self::Volume => (0.0, 100.0, 1.0),
      Self::Speed => (0.5, 2.0, 0.05),
      Self::Balance => (-1.0, 1.0, 0.05),
      Self::AudioDelay => (-5.0, 5.0, 0.05),
      Self::Brightness | Self::Contrast | Self::Saturation | Self::Gamma | Self::Hue => {
        (-100.0, 100.0, 1.0)
      }
      Self::Zoom => (-1.5, 1.5, 0.05),
      Self::SubtitleDelay => (-5.0, 5.0, 0.05),
      Self::SubtitleScale => (0.5, 2.0, 0.05),
      Self::SubtitlePosition => (0.0, 150.0, 1.0),
    }
  }

  /// Audio controls draw a tick per step; video controls would be dense.
  fn ticks(self) -> bool {
    matches!(
      self,
      Self::Volume | Self::Speed | Self::Balance | Self::AudioDelay
    )
  }

  fn major_tick_ratio(self) -> u32 {
    match self {
      Self::Volume => 10,
      Self::Speed | Self::Balance => 5,
      Self::AudioDelay => 10,
      _ => 1,
    }
  }

  /// Signed controls fill out from the middle; one-sided controls from the
  /// start.
  fn origin(self) -> SliderOrigin {
    match self {
      Self::Volume | Self::Speed | Self::SubtitleScale | Self::SubtitlePosition => {
        SliderOrigin::Start
      }
      _ => SliderOrigin::Middle,
    }
  }

  fn label_key(self) -> &'static str {
    match self {
      Self::Volume => "settings.volume",
      Self::Speed => "settings.speed",
      Self::Balance => "settings.balance",
      Self::AudioDelay => "settings.audio_delay",
      Self::Brightness => "settings.brightness",
      Self::Contrast => "settings.contrast",
      Self::Saturation => "settings.saturation",
      Self::Gamma => "settings.gamma",
      Self::Hue => "settings.hue",
      Self::Zoom => "settings.zoom",
      Self::SubtitleDelay => "settings.subtitle_delay",
      Self::SubtitleScale => "settings.subtitle_scale",
      Self::SubtitlePosition => "settings.subtitle_position",
    }
  }

  fn id(self) -> &'static str {
    match self {
      Self::Volume => "volume",
      Self::Speed => "speed",
      Self::Balance => "balance",
      Self::AudioDelay => "audio-delay",
      Self::Brightness => "brightness",
      Self::Contrast => "contrast",
      Self::Saturation => "saturation",
      Self::Gamma => "gamma",
      Self::Hue => "hue",
      Self::Zoom => "zoom",
      Self::SubtitleDelay => "subtitle-delay",
      Self::SubtitleScale => "subtitle-scale",
      Self::SubtitlePosition => "subtitle-position",
    }
  }

  fn format(self, value: f64) -> String {
    match self {
      Self::Volume => format!("{value:.0}%"),
      Self::Speed => format!("{value:.2}×"),
      Self::Balance => {
        if value.abs() < 0.005 {
          "0.00".to_owned()
        } else {
          format!("{value:+.2}")
        }
      }
      Self::AudioDelay => format!("{value:+.2} s"),
      Self::Brightness | Self::Contrast | Self::Saturation | Self::Gamma | Self::Hue => {
        format!("{value:+.0}")
      }
      Self::Zoom => format!("{value:+.2}×"),
      Self::SubtitleDelay => format!("{value:+.2} s"),
      Self::SubtitleScale => format!("{value:.2}×"),
      Self::SubtitlePosition => format!("{value:.0}"),
    }
  }
}

/// The values the settings page draws. Mirrors the session snapshot so the
/// sliders and their labels agree on every frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayerSettingsValues {
  pub volume: f64,
  pub speed: f64,
  pub balance: f64,
  pub audio_delay: f64,
  pub brightness: f64,
  pub contrast: f64,
  pub saturation: f64,
  pub gamma: f64,
  pub hue: f64,
  pub zoom: f64,
  pub subtitle_delay: f64,
  pub subtitle_scale: f64,
  pub subtitle_position: f64,
}

impl PlayerSettingsValues {
  fn get(&self, setting: PlayerSetting) -> f64 {
    match setting {
      PlayerSetting::Volume => self.volume,
      PlayerSetting::Speed => self.speed,
      PlayerSetting::Balance => self.balance,
      PlayerSetting::AudioDelay => self.audio_delay,
      PlayerSetting::Brightness => self.brightness,
      PlayerSetting::Contrast => self.contrast,
      PlayerSetting::Saturation => self.saturation,
      PlayerSetting::Gamma => self.gamma,
      PlayerSetting::Hue => self.hue,
      PlayerSetting::Zoom => self.zoom,
      PlayerSetting::SubtitleDelay => self.subtitle_delay,
      PlayerSetting::SubtitleScale => self.subtitle_scale,
      PlayerSetting::SubtitlePosition => self.subtitle_position,
    }
  }
}

/// One slider moved by the user.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PlayerSettingsEvent {
  Changed(PlayerSetting, f64),
}

/// Owns the slider entities and their change subscriptions.
///
/// A `sync` from the session writes values programmatically; the `syncing`
/// flag keeps those writes from being reported back as user changes.
pub struct PlayerSettingsState {
  sliders: Vec<(PlayerSetting, Entity<SliderState>)>,
  syncing: bool,
  _subscriptions: Vec<Subscription>,
}

impl PlayerSettingsState {
  pub fn new(cx: &mut Context<Self>) -> Self {
    let mut sliders = Vec::new();
    let mut subscriptions = Vec::new();
    for setting in PlayerSetting::AUDIO.into_iter().chain(PlayerSetting::VIDEO) {
      let (min, max, step) = setting.spec();
      let slider = cx.new(|_| {
        SliderState::new()
          .min(min)
          .max(max)
          .step(step)
          .with_immediate(true)
          .with_ticks(setting.ticks())
          .with_major_tick_ratio(setting.major_tick_ratio())
          .with_origin(setting.origin())
      });
      let subscription = cx.subscribe(&slider, move |state: &mut Self, _, event, cx| {
        if state.syncing {
          return;
        }
        if let SliderEvent::Change(value) = event {
          cx.emit(PlayerSettingsEvent::Changed(
            setting,
            f64::from(value.start()),
          ));
        }
      });
      sliders.push((setting, slider));
      subscriptions.push(subscription);
    }
    Self {
      sliders,
      syncing: false,
      _subscriptions: subscriptions,
    }
  }

  fn slider(&self, setting: PlayerSetting) -> Entity<SliderState> {
    self
      .sliders
      .iter()
      .find(|(candidate, _)| *candidate == setting)
      .map(|(_, slider)| slider.clone())
      .expect("every setting has a slider")
  }
}

impl EventEmitter<PlayerSettingsEvent> for PlayerSettingsState {}

/// Writes the session's current values into the sliders without emitting
/// change events. Called before the page renders.
pub fn sync_player_settings(
  state: &Entity<PlayerSettingsState>, values: &PlayerSettingsValues, cx: &mut App,
) {
  state.update(cx, |state, _| state.syncing = true);
  let sliders = state.read(cx).sliders.clone();
  for (setting, slider) in sliders {
    let target = values.get(setting) as f32;
    let current = slider.read(cx).value().start();
    if (current - target).abs() > 0.0001 {
      slider.update(cx, |slider, cx| slider.set_value(target, cx));
    }
  }
  state.update(cx, |state, _| state.syncing = false);
}

/// Everything the settings page renders from.
pub struct PlayerSettingsProps {
  pub state: Entity<PlayerSettingsState>,
  pub values: PlayerSettingsValues,
  /// Current audio line: title and artist, or a "nothing loaded" message.
  pub audio_info: String,
  /// Current video line: resolution, codec, and frame rate.
  pub video_info: String,
  pub audio_tracks: Vec<MediaTrackInfo>,
  pub subtitle_tracks: Vec<MediaTrackInfo>,
  pub selected_audio: Option<i64>,
  pub selected_subtitle: Option<i64>,
  pub on_audio_track: TrackSelectAction,
  pub on_subtitle_track: TrackSelectAction,
}

/// Builds the player settings page.
pub fn settings_page(cx: &mut App, props: PlayerSettingsProps) -> AnyElement {
  let theme = cx.theme().clone();
  let state = props.state.read(cx);
  let mut audio_rows = vec![track_selector_row(
    cx,
    "settings.audio_track",
    &props.audio_tracks,
    props.selected_audio,
    props.on_audio_track.clone(),
  )];
  audio_rows.extend(
    PlayerSetting::AUDIO
      .into_iter()
      .map(|setting| slider_row(cx, state, setting, props.values.get(setting))),
  );
  let mut video_rows = vec![track_selector_row(
    cx,
    "settings.subtitle_track",
    &props.subtitle_tracks,
    props.selected_subtitle,
    props.on_subtitle_track.clone(),
  )];
  video_rows.extend(
    PlayerSetting::VIDEO
      .into_iter()
      .map(|setting| slider_row(cx, state, setting, props.values.get(setting))),
  );

  let audio = section(
    cx,
    IconName::Speaker2,
    "settings.audio",
    props.audio_info,
    audio_rows,
  );
  let video = section(
    cx,
    IconName::Video,
    "settings.video",
    props.video_info,
    video_rows,
  );

  v_flex()
    .size_full()
    .bg(theme.background)
    .text_color(theme.foreground)
    .overflow_hidden()
    .gap(rems(0.6))
    .pt(rems(1.0))
    .child(div().px(rems(2.0)).child(drawer_header(
      cx,
      i18n::t("settings.title"),
      i18n::t("settings.subtitle"),
    )))
    .child(
      Scroll::vertical()
        .id("player-settings-scroll")
        .scrollbar_show(ScrollbarShow::Always)
        .flex_1()
        .min_h_0()
        .w_full()
        .child(
          v_flex()
            .w_full()
            .px(rems(2.0))
            .gap(rems(1.4))
            .pb(rems(1.4))
            .child(audio)
            .child(video),
        ),
    )
    .into_any_element()
}

/// A track picker row using the same three-column rhythm as a slider row.
fn track_selector_row(
  cx: &App, label_key: &'static str, tracks: &[MediaTrackInfo], selected: Option<i64>,
  on_select: TrackSelectAction,
) -> AnyElement {
  let theme = cx.theme();
  let current = tracks.iter().find(|track| Some(track.id) == selected);
  let label = current
    .map(|track| track_name(track, tracks))
    .unwrap_or_else(|| i18n::t("settings.off"));
  let detail = current.map(track_detail).unwrap_or_default();
  let tracks = tracks.to_vec();
  let menu_select = on_select.clone();
  let button_id = format!("player-setting-track-{label_key}");
  let button = Button::new(ElementId::Name(button_id.into()))
    .flat()
    .medium()
    .expand(true)
    .label(label)
    .menu(move |menu, _, _| {
      let off = menu_select.clone();
      let mut menu = menu.item(
        PopupMenuItem::new(i18n::t("settings.off"))
          .checked(selected.is_none())
          .on_click(move |_, window, cx| off(None, window, cx)),
      );
      for track in tracks.iter() {
        let select = menu_select.clone();
        let id = track.id;
        let checked = selected == Some(id);
        menu = menu.item(
          PopupMenuItem::new(track_name(track, &tracks).to_owned())
            .checked(checked)
            .on_click(move |_, window, cx| select(Some(id), window, cx)),
        );
      }
      menu
    });

  h_flex()
    .w_full()
    .h(rems(2.75))
    .items_center()
    .gap(rems(0.8))
    .border_b_1()
    .border_color(theme.border.opacity(0.25))
    .child(
      div()
        .w(rems(7.5))
        .flex_shrink_0()
        .truncate()
        .text_size(Size::Medium.text_size())
        .child(i18n::t(label_key)),
    )
    .child(div().flex_1().min_w_0().child(button))
    .child(
      div()
        .w(rems(5.0))
        .flex_shrink_0()
        .truncate()
        .text_right()
        .text_size(Size::Small.text_size())
        .text_color(theme.muted_foreground)
        .child(detail),
    )
    .into_any_element()
}

fn track_name(track: &MediaTrackInfo, tracks: &[MediaTrackInfo]) -> String {
  if let Some(title) = track.title.as_deref().filter(|title| !title.is_empty()) {
    return title.to_owned();
  }
  if let Some(language) = track
    .language
    .as_deref()
    .filter(|language| !language.is_empty())
  {
    return language.to_owned();
  }
  let index = tracks
    .iter()
    .position(|item| item.id == track.id)
    .unwrap_or(0);
  format!("{} {}", i18n::t("settings.track"), index + 1)
}

fn track_detail(track: &MediaTrackInfo) -> String {
  [track.language.as_deref(), track.codec.as_deref()]
    .into_iter()
    .flatten()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" · ")
}

/// One section: an information row over a row-aligned control area. Sections
/// are not cards: the page is a single surface with hairline dividers.
fn section(
  cx: &App, icon: IconName, title_key: &'static str, info: String, rows: Vec<AnyElement>,
) -> AnyElement {
  let theme = cx.theme();
  v_flex()
    .w_full()
    .gap(rems(0.1))
    .child(
      h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(rems(0.8))
        .pb(rems(0.5))
        .border_b_1()
        .border_color(theme.border.opacity(0.4))
        .child(
          h_flex()
            .flex_shrink_0()
            .items_center()
            .gap(rems(0.5))
            .child(
              Icon::new(icon)
                .size(Size::Medium.text_size())
                .text_color(theme.foreground),
            )
            .child(
              div()
                .text_size(Size::Medium.text_size())
                .font_semibold()
                .child(i18n::t(title_key)),
            ),
        )
        .child(
          div()
            .min_w_0()
            .truncate()
            .text_size(Size::Medium.text_size())
            .text_color(theme.muted_foreground)
            .child(info),
        ),
    )
    .child(v_flex().w_full().children(rows))
    .into_any_element()
}

/// One label / slider / value row, identical in both sections.
fn slider_row(
  cx: &App, state: &PlayerSettingsState, setting: PlayerSetting, value: f64,
) -> AnyElement {
  let theme = cx.theme();
  let slider = state.slider(setting);
  h_flex()
    .w_full()
    .h(rems(2.75))
    .items_center()
    .gap(rems(0.8))
    .border_b_1()
    .border_color(theme.border.opacity(0.25))
    .child(
      div()
        .w(rems(7.5))
        .flex_shrink_0()
        .truncate()
        .text_size(Size::Medium.text_size())
        .child(i18n::t(setting.label_key())),
    )
    .child(
      div().flex_1().min_w_0().child(
        Slider::new(format!("player-setting-{}", setting.id()), &slider)
          .medium()
          .w_full(),
      ),
    )
    .child(
      div()
        .w(rems(5.0))
        .flex_shrink_0()
        .text_right()
        .text_size(Size::Small.text_size())
        .text_color(theme.muted_foreground)
        .child(setting.format(value)),
    )
    .into_any_element()
}
