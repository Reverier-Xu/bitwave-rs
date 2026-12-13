//! Compact, seekable waveform progress bar.
//!
//! The component follows the slider's non-immediate drag contract without
//! reusing the widget: while the pointer is down it shows a warning segment
//! between the committed position and the pending one, and only the release
//! reports the new position through `on_seek`. The rail itself is the same
//! primary / warning / track language as the slider; the waveform bars follow
//! the same spans.

use std::{
  rc::Rc,
  sync::Arc,
  time::{Duration, Instant},
};

use woocraft::{
  ActiveTheme, Button, ButtonVariants as _, Divider, Icon, IconName, Interpolate, Selectable as _,
  Sizable, Size, format_time, gpui,
  gpui::{
    App, AppContext as _, BorderStyle, Bounds, Context, Corners, DragMoveEvent, Edges, ElementId,
    Empty, Entity, Hsla, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PaintQuad, ParentElement as _, Pixels, Point, Render, RenderOnce,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, canvas, div, point, px,
    rems, size, transparent_black,
  },
  h_flex,
};

use crate::{
  media::{MusicTrack, PlaybackMode},
  ui::{RAIL_PX, VolumeControlProps, volume_control},
};

const BAR_WIDTH_PX: f32 = 2.0;
const BAR_GAP_PX: f32 = 2.0;
const BAR_TOP_GAP_PX: f32 = 4.0;
const BAR_BOTTOM_GAP_PX: f32 = 4.0;
const SAMPLE_RADIUS_PX: f32 = 2.0;
/// Half-life of the per-bar exponential ease-out. This matches the previous
/// `exp(-dt / 160ms)` response while expressing it in the same base-2 form as
/// the other motion curves.
const WAVEFORM_HALF_LIFE: f32 = 0.111;

type SeekHandler = Rc<dyn Fn(f64, &mut Window, &mut App)>;
type ControlHandler = Rc<dyn Fn(&mut Window, &mut App)>;
type VolumeHandler = Rc<dyn Fn(f64, &mut Window, &mut App)>;

#[derive(Default)]
struct ProgressState {
  bounds: Bounds<Pixels>,
  dragging: bool,
  pending: Option<f64>,
}

struct WaveformState {
  generation: u64,
  levels: Vec<f32>,
  colors: Vec<Hsla>,
  last_frame: Instant,
}

impl Default for WaveformState {
  fn default() -> Self {
    Self {
      generation: u64::MAX,
      levels: Vec::new(),
      colors: Vec::new(),
      last_frame: Instant::now(),
    }
  }
}

#[derive(Clone)]
struct ProgressDrag {
  id: SharedString,
}

impl Render for ProgressDrag {
  fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    Empty
  }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RailKind {
  Track,
  Primary,
  Warning,
}

#[derive(Clone, Copy)]
struct RailColors {
  primary: Hsla,
  warning: Hsla,
  track: Hsla,
}

#[derive(Clone, Copy)]
struct WaveformTarget<'a> {
  width: f32,
  track: Option<&'a MusicTrack>,
  total_duration: f64,
  spans: &'a [(f32, f32, RailKind)],
  colors: RailColors,
}

/// A 2.5rem waveform rail with a 2px primary progress line at the bottom.
#[derive(IntoElement)]
pub struct MusicProgress {
  id: SharedString,
  position: f64,
  duration: f64,
  track: Option<Arc<MusicTrack>>,
  generation: u64,
  playing: bool,
  volume: f64,
  queue_open: bool,
  settings_open: bool,
  mode: PlaybackMode,
  on_seek: Option<SeekHandler>,
  on_previous: Option<ControlHandler>,
  on_play_pause: Option<ControlHandler>,
  on_next: Option<ControlHandler>,
  on_queue: Option<ControlHandler>,
  on_volume: Option<VolumeHandler>,
  on_cycle_mode: Option<ControlHandler>,
  on_toggle_settings: Option<ControlHandler>,
}

impl MusicProgress {
  pub fn new(id: impl Into<SharedString>, position: f64, duration: f64) -> Self {
    Self {
      id: id.into(),
      position,
      duration: duration.max(0.0),
      track: None,
      generation: 0,
      playing: false,
      volume: 100.0,
      queue_open: false,
      settings_open: false,
      mode: PlaybackMode::default(),
      on_seek: None,
      on_previous: None,
      on_play_pause: None,
      on_next: None,
      on_queue: None,
      on_volume: None,
      on_cycle_mode: None,
      on_toggle_settings: None,
    }
  }

  pub fn track(mut self, track: Option<Arc<MusicTrack>>) -> Self {
    self.track = track;
    self
  }

  /// Selects the entrance animation generation. Bumping it replays the
  /// stretch animation from the full-height placeholder.
  pub fn generation(mut self, generation: u64) -> Self {
    self.generation = generation;
    self
  }

  pub fn playing(mut self, playing: bool) -> Self {
    self.playing = playing;
    self
  }

  /// Current volume, 0..=100, shown by the volume control.
  pub fn volume(mut self, volume: f64) -> Self {
    self.volume = volume;
    self
  }

  /// Whether the queue drawer is open, so the queue button reads as selected.
  pub fn queue_open(mut self, open: bool) -> Self {
    self.queue_open = open;
    self
  }

  /// Playback order shown by the mode button.
  pub fn mode(mut self, mode: PlaybackMode) -> Self {
    self.mode = mode;
    self
  }

  /// Whether the settings drawer is open, so its button reads as selected.
  pub fn settings_open(mut self, open: bool) -> Self {
    self.settings_open = open;
    self
  }

  pub fn on_seek(mut self, handler: impl Fn(f64, &mut Window, &mut App) + 'static) -> Self {
    self.on_seek = Some(Rc::new(handler));
    self
  }

  pub fn on_previous(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
    self.on_previous = Some(Rc::new(handler));
    self
  }

  pub fn on_play_pause(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
    self.on_play_pause = Some(Rc::new(handler));
    self
  }

  pub fn on_next(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
    self.on_next = Some(Rc::new(handler));
    self
  }

  pub fn on_toggle_queue(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
    self.on_queue = Some(Rc::new(handler));
    self
  }

  pub fn on_volume(mut self, handler: impl Fn(f64, &mut Window, &mut App) + 'static) -> Self {
    self.on_volume = Some(Rc::new(handler));
    self
  }

  pub fn on_cycle_mode(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
    self.on_cycle_mode = Some(Rc::new(handler));
    self
  }

  pub fn on_toggle_settings(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
    self.on_toggle_settings = Some(Rc::new(handler));
    self
  }
}

impl RenderOnce for MusicProgress {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let state = window.use_keyed_state(
      ElementId::Name(format!("music-progress-state-{}", self.id).into()),
      cx,
      |_, _| ProgressState::default(),
    );

    let (actual, pending, pending_seconds, duration) = {
      let state = state.read(cx);
      let duration = self.duration.max(0.0);
      let actual = percentage(self.position, duration);
      let pending = state
        .pending
        .map(|seconds| percentage(seconds, duration))
        .filter(|pending| (*pending - actual).abs() > f32::EPSILON);
      (actual, pending, state.pending, duration)
    };

    let primary = cx.theme().primary;
    let colors = RailColors {
      primary,
      warning: cx.theme().warning,
      track: cx.theme().foreground.opacity(0.1),
    };
    let spans = rail_spans(actual, pending);
    let waveform = window.use_keyed_state(
      ElementId::Name(format!("music-progress-waveform-{}", self.id).into()),
      cx,
      |_, _| WaveformState::default(),
    );
    let width: f32 = state.read(cx).bounds.size.width.into();
    let (levels, bar_colors) = animate_waveform(
      &waveform,
      self.generation,
      WaveformTarget {
        width,
        track: self.track.as_deref(),
        total_duration: duration,
        spans: &spans,
        colors,
      },
      window,
      cx,
    );

    let left_label = pending_seconds
      .map(|seconds| format_time(Duration::from_secs_f64(seconds.max(0.0))))
      .unwrap_or_else(|| format_time(Duration::from_secs_f64(self.position.max(0.0))));
    let right_label = format_time(Duration::from_secs_f64(duration));
    let handler = self.on_seek.clone();
    let previous_handler = self.on_previous.clone();
    let play_pause_handler = self.on_play_pause.clone();
    let next_handler = self.on_next.clone();
    let queue_handler = self.on_queue.clone();
    let queue_open = self.queue_open;
    let mode_handler = self.on_cycle_mode.clone();
    let mode = self.mode;
    let settings_handler = self.on_toggle_settings.clone();
    let settings_open = self.settings_open;
    let volume_handler = self
      .on_volume
      .clone()
      .unwrap_or_else(|| Rc::new(|_, _, _| {}));
    let play_icon = if self.playing {
      IconName::Pause
    } else {
      IconName::Play
    };
    let previous_button = Button::new(format!("music-progress-previous-{}", self.id))
      .flat()
      .medium()
      .icon(Icon::new(IconName::Previous))
      .on_click(move |_, window, cx| {
        if let Some(handler) = previous_handler.as_ref() {
          handler(window, cx);
        }
      });
    let play_pause_button = Button::new(format!("music-progress-play-{}", self.id))
      .flat()
      .medium()
      .icon(Icon::new(play_icon))
      .on_click(move |_, window, cx| {
        if let Some(handler) = play_pause_handler.as_ref() {
          handler(window, cx);
        }
      });
    let next_button = Button::new(format!("music-progress-next-{}", self.id))
      .flat()
      .medium()
      .icon(Icon::new(IconName::Next))
      .on_click(move |_, window, cx| {
        if let Some(handler) = next_handler.as_ref() {
          handler(window, cx);
        }
      });
    let queue_button = Button::new(format!("music-progress-queue-{}", self.id))
      .flat()
      .medium()
      .selected(queue_open)
      .icon(Icon::new(IconName::List))
      .on_click(move |_, window, cx| {
        if let Some(handler) = queue_handler.as_ref() {
          handler(window, cx);
        }
      });
    let mode_button = Button::new(format!("music-progress-mode-{}", self.id))
      .flat()
      .medium()
      .selected(mode != PlaybackMode::Sequential)
      .icon(Icon::new(mode_icon(mode)))
      .on_click(move |_, window, cx| {
        if let Some(handler) = mode_handler.as_ref() {
          handler(window, cx);
        }
      });
    let settings_button = Button::new(format!("music-progress-settings-{}", self.id))
      .flat()
      .medium()
      .selected(settings_open)
      .icon(Icon::new(IconName::Settings))
      .on_click(move |_, window, cx| {
        if let Some(handler) = settings_handler.as_ref() {
          handler(window, cx);
        }
      });
    let volume = volume_control(
      window,
      cx,
      VolumeControlProps {
        id: self.id.clone(),
        volume: self.volume,
        on_volume: volume_handler,
      },
    );

    let state_for_paint = state.clone();
    let state_for_down = state.clone();
    let state_for_move = state.clone();
    let state_for_drag = state.clone();
    let state_for_up = state.clone();
    let state_for_up_out = state.clone();
    let handler_for_move = handler.clone();
    let handler_for_up = handler.clone();
    let handler_for_up_out = handler;
    let drag_id = self.id.clone();

    div()
      .flex()
      .flex_col()
      .w_full()
      .child(
        div()
          .h(Size::Medium.container_height())
          .w_full()
          .flex()
          .flex_row()
          .items_center()
          .px(rems(0.5))
          .child(
            div().flex_1().flex().justify_start().child(
              Button::new(format!("music-progress-left-{}", self.id))
                .flat()
                .medium()
                .label(left_label),
            ),
          )
          .child(
            div()
              .flex()
              .flex_row()
              .items_center()
              .gap(rems(0.25))
              .child(queue_button)
              .child(mode_button)
              .child(
                h_flex()
                  .justify_center()
                  .items_center()
                  .h(Size::Medium.component_height())
                  .w(Size::Medium.component_height())
                  .child(Divider::vertical().h(Size::Medium.em(1.0))),
              )
              .child(previous_button)
              .child(play_pause_button)
              .child(next_button)
              .child(
                h_flex()
                  .justify_center()
                  .items_center()
                  .h(Size::Medium.component_height())
                  .w(Size::Medium.component_height())
                  .child(Divider::vertical().h(Size::Medium.em(1.0))),
              )
              .child(volume)
              .child(settings_button),
          )
          .child(
            div().flex_1().flex().justify_end().child(
              Button::new(format!("music-progress-right-{}", self.id))
                .flat()
                .medium()
                .label(right_label),
            ),
          ),
      )
      .child(
        div()
          .id(self.id.clone())
          .relative()
          .w_full()
          .h(rems(Size::Medium.container_height().0))
          .cursor_pointer()
          .on_mouse_down(
            MouseButton::Left,
            move |event: &MouseDownEvent, _, cx: &mut App| {
              let bounds = state_for_down.read(cx).bounds;
              let seconds = seconds_at(bounds, event.position, duration);
              state_for_down.update(cx, |state, cx| {
                state.dragging = true;
                state.pending = Some(seconds);
                cx.notify();
              });
            },
          )
          .on_drag(
            ProgressDrag {
              id: self.id.clone(),
            },
            |drag, _, _, cx| {
              cx.stop_propagation();
              cx.new(|_| drag.clone())
            },
          )
          .on_drag_move(
            move |event: &DragMoveEvent<ProgressDrag>, _, cx: &mut App| {
              if event.drag(cx).id != drag_id {
                return;
              }
              let bounds = state_for_drag.read(cx).bounds;
              let seconds = seconds_at(bounds, event.event.position, duration);
              state_for_drag.update(cx, |state, cx| {
                state.dragging = true;
                state.pending = Some(seconds);
                cx.notify();
              });
            },
          )
          .on_mouse_move(
            move |event: &MouseMoveEvent, window: &mut Window, cx: &mut App| {
              if event.pressed_button.is_none() && state_for_move.read(cx).dragging {
                finish_drag(&state_for_move, handler_for_move.as_ref(), window, cx);
              }
            },
          )
          .on_mouse_up(
            MouseButton::Left,
            move |_: &MouseUpEvent, window: &mut Window, cx: &mut App| {
              finish_drag(&state_for_up, handler_for_up.as_ref(), window, cx);
            },
          )
          .on_mouse_up_out(
            MouseButton::Left,
            move |_: &MouseUpEvent, window: &mut Window, cx: &mut App| {
              finish_drag(&state_for_up_out, handler_for_up_out.as_ref(), window, cx);
            },
          )
          .child(
            canvas(
              move |bounds, _, cx| {
                state_for_paint.update(cx, |state, _| state.bounds = bounds);
              },
              move |bounds, _, window, _| {
                paint_waveform(bounds, &levels, &bar_colors, colors.track, window);
                paint_rail(bounds, actual, pending, colors, window);
              },
            )
            .size_full(),
          ),
      )
  }
}

/// Icon for the current playback order.
fn mode_icon(mode: PlaybackMode) -> IconName {
  match mode {
    PlaybackMode::Sequential => IconName::ArrowRepeatAll,
    PlaybackMode::Random => IconName::ArrowShuffle,
    PlaybackMode::RepeatOne => IconName::ArrowRepeat1,
    PlaybackMode::Reverse => IconName::ArrowCounterclockwise,
  }
}

/// Paints only the bottom 2px rail, for the auto-hidden video chrome.
pub fn progress_rail(cx: &App, position: f64, duration: f64) -> impl IntoElement {
  let colors = RailColors {
    primary: cx.theme().primary,
    warning: cx.theme().warning,
    track: cx.theme().foreground.opacity(0.1),
  };
  let actual = percentage(position, duration.max(0.0));
  canvas(
    |_, _, _| {},
    move |bounds, _, window, _| paint_rail(bounds, actual, None, colors, window),
  )
  .w_full()
  .h(px(RAIL_PX))
}

fn percentage(value: f64, duration: f64) -> f32 {
  if duration <= 0.0 {
    0.0
  } else {
    (value / duration).clamp(0.0, 1.0) as f32
  }
}

fn seconds_at(bounds: Bounds<Pixels>, position: Point<Pixels>, duration: f64) -> f64 {
  let width: f32 = bounds.size.width.into();
  if width <= 0.0 {
    return 0.0;
  }
  let origin: f32 = bounds.origin.x.into();
  let x: f32 = position.x.into();
  f64::from(((x - origin) / width).clamp(0.0, 1.0)) * duration
}

fn finish_drag(
  state: &Entity<ProgressState>, handler: Option<&SeekHandler>, window: &mut Window, cx: &mut App,
) {
  let pending = state.update(cx, |state, cx| {
    state.dragging = false;
    let pending = state.pending.take();
    cx.notify();
    pending
  });
  if let Some(seconds) = pending
    && let Some(handler) = handler
  {
    handler(seconds, window, cx);
  }
}

fn animate_waveform(
  waveform: &Entity<WaveformState>, generation: u64, target: WaveformTarget<'_>,
  window: &mut Window, cx: &mut App,
) -> (Vec<f32>, Vec<Hsla>) {
  let WaveformTarget {
    width,
    track,
    total_duration,
    spans,
    colors,
  } = target;
  if width <= 0.0 {
    // The first render happens before the canvas prepaint has recorded a
    // width; ask for one more frame so the bars can appear.
    window.request_animation_frame();
    return (Vec::new(), Vec::new());
  }
  let targets = target_levels(width, track, total_duration);
  let now = Instant::now();
  let (levels, bar_colors, animating) = waveform.update(cx, |state, _| {
    if state.generation != generation {
      state.generation = generation;
      state.levels.clear();
      state.colors.clear();
      state.last_frame = now;
    }
    if state.levels.len() != targets.len() {
      state.levels.resize(targets.len(), 1.0);
      state.colors.resize(targets.len(), colors.track);
    }

    let dt = now
      .saturating_duration_since(state.last_frame)
      .as_secs_f32()
      .min(0.1);
    state.last_frame = now;
    let alpha = 1.0 - 0.5f32.powf(dt / WAVEFORM_HALF_LIFE);

    let stride = BAR_WIDTH_PX + BAR_GAP_PX;
    let mut animating = false;
    for (index, target) in targets.iter().copied().enumerate() {
      let current = &mut state.levels[index];
      let delta = target - *current;
      if delta.abs() > 0.0015 {
        *current += delta * alpha;
        animating = true;
      } else {
        *current = target;
      }

      let share = (index as f32 * stride + BAR_WIDTH_PX * 0.5) / width;
      let target_color = color_at(spans, share, colors);
      let current_color = &mut state.colors[index];
      if !color_close(*current_color, target_color) {
        *current_color = current_color.interpolate(&target_color, alpha);
        animating = true;
      } else {
        *current_color = target_color;
      }
    }
    (state.levels.clone(), state.colors.clone(), animating)
  });
  if animating {
    window.request_animation_frame();
  }
  (levels, bar_colors)
}

fn color_close(a: Hsla, b: Hsla) -> bool {
  (a.h - b.h).abs() < 0.001
    && (a.s - b.s).abs() < 0.001
    && (a.l - b.l).abs() < 0.001
    && (a.a - b.a).abs() < 0.001
}

fn target_levels(width: f32, track: Option<&MusicTrack>, total_duration: f64) -> Vec<f32> {
  let stride = BAR_WIDTH_PX + BAR_GAP_PX;
  let bars = ((width + BAR_GAP_PX) / stride).floor().max(0.0) as usize;
  let duration = if total_duration > 0.0 {
    total_duration
  } else {
    track
      .map(|track| track.duration.as_secs_f64())
      .unwrap_or(0.0)
  };
  let analyzed_seconds = track.map(|track| track.points.len() as f64).unwrap_or(0.0);
  if duration <= 0.0 {
    return vec![1.0; bars];
  }

  (0..bars)
    .map(|index| {
      let centre = index as f32 * stride + BAR_WIDTH_PX * 0.5;
      let seconds = f64::from(centre / width) * duration;
      let radius = f64::from(SAMPLE_RADIUS_PX / width) * duration;
      if seconds <= analyzed_seconds {
        track
          .map(|track| track.average_between(seconds - radius, seconds + radius))
          .unwrap_or(1.0)
      } else {
        1.0
      }
    })
    .collect()
}

fn paint_waveform(
  bounds: Bounds<Pixels>, levels: &[f32], bar_colors: &[Hsla], fallback: Hsla, window: &mut Window,
) {
  let width: f32 = bounds.size.width.into();
  let height: f32 = bounds.size.height.into();
  let bar_area = (height - RAIL_PX - BAR_TOP_GAP_PX - BAR_BOTTOM_GAP_PX).max(0.0);
  let bar_bottom = height - RAIL_PX - BAR_BOTTOM_GAP_PX;
  if width <= 0.0 || bar_area <= 0.0 {
    return;
  }

  let stride = BAR_WIDTH_PX + BAR_GAP_PX;
  let last = levels.len().saturating_sub(1);
  for (index, level) in levels.iter().enumerate() {
    // Drop the first and last bars rather than shrinking the drawing scope.
    if index == 0 || index == last {
      continue;
    }
    let left = index as f32 * stride;
    let bar_height = (f64::from(*level) * f64::from(bar_area))
      .round()
      .min(f64::from(bar_area)) as f32;
    if bar_height < 1.0 {
      continue;
    }
    let color = bar_colors.get(index).copied().unwrap_or(fallback);
    paint_quad(
      window,
      Bounds::new(
        point(
          bounds.origin.x + px(left),
          bounds.origin.y + px(bar_bottom - bar_height),
        ),
        size(px(BAR_WIDTH_PX), px(bar_height)),
      ),
      color,
      Corners::all(px(BAR_WIDTH_PX.min(bar_height) * 0.5)),
    );
  }
}

fn color_at(spans: &[(f32, f32, RailKind)], share: f32, colors: RailColors) -> Hsla {
  spans
    .iter()
    .find(|(from, to, _)| share >= *from && share <= *to)
    .map(|(_, _, kind)| match kind {
      RailKind::Primary => colors.primary,
      RailKind::Warning => colors.warning,
      RailKind::Track => colors.track,
    })
    .unwrap_or(colors.track)
}

fn paint_rail(
  bounds: Bounds<Pixels>, actual: f32, pending: Option<f32>, colors: RailColors,
  window: &mut Window,
) {
  let width: f32 = bounds.size.width.into();
  let height: f32 = bounds.size.height.into();
  if width <= 0.0 || height <= 0.0 {
    return;
  }
  let y = bounds.origin.y + px(height - RAIL_PX);
  let radius = px(RAIL_PX * 0.5);

  paint_quad(
    window,
    Bounds::new(point(bounds.origin.x, y), size(px(width), px(RAIL_PX))),
    colors.track,
    Corners::all(radius),
  );

  for (from, to, kind) in rail_spans(actual, pending) {
    if kind == RailKind::Track {
      continue;
    }
    let x0 = (from * width).round();
    let x1 = (to * width).round();
    if x1 <= x0 {
      continue;
    }
    let color = match kind {
      RailKind::Primary => colors.primary,
      RailKind::Warning => colors.warning,
      RailKind::Track => continue,
    };
    let corners = if kind == RailKind::Primary {
      Corners {
        top_left: if from <= 0.0 { radius } else { px(0.0) },
        bottom_left: if from <= 0.0 { radius } else { px(0.0) },
        top_right: if to >= 1.0 { radius } else { px(0.0) },
        bottom_right: if to >= 1.0 { radius } else { px(0.0) },
      }
    } else {
      Corners::default()
    };
    paint_quad(
      window,
      Bounds::new(
        point(bounds.origin.x + px(x0), y),
        size(px(x1 - x0), px(RAIL_PX)),
      ),
      color,
      corners,
    );
  }
}

fn paint_quad(window: &mut Window, bounds: Bounds<Pixels>, color: Hsla, corners: Corners<Pixels>) {
  window.paint_quad(PaintQuad {
    bounds,
    corner_radii: corners,
    background: color.into(),
    border_widths: Edges::all(px(0.0)),
    border_color: transparent_black(),
    border_style: BorderStyle::default(),
  });
}

/// Splits `0..=1` into the same primary / warning / track spans as the slider.
fn rail_spans(actual: f32, pending: Option<f32>) -> Vec<(f32, f32, RailKind)> {
  let mut cuts = vec![0.0, 1.0, actual.clamp(0.0, 1.0)];
  if let Some(pending) = pending {
    cuts.push(pending.clamp(0.0, 1.0));
  }
  cuts.sort_by(f32::total_cmp);
  cuts.dedup_by(|a, b| (*a - *b).abs() < f32::EPSILON);

  let inside = |value: f32, a: f32, b: f32| {
    let (low, high) = if a <= b { (a, b) } else { (b, a) };
    value >= low - f32::EPSILON && value <= high + f32::EPSILON
  };

  let mut spans: Vec<(f32, f32, RailKind)> = Vec::with_capacity(cuts.len());
  for pair in cuts.windows(2) {
    let (from, to) = (pair[0], pair[1]);
    if to - from <= f32::EPSILON {
      continue;
    }
    let middle = (from + to) * 0.5;
    let kind = if pending.is_some_and(|pending| inside(middle, actual, pending)) {
      RailKind::Warning
    } else if inside(middle, 0.0, actual) {
      RailKind::Primary
    } else {
      RailKind::Track
    };
    match spans.last_mut() {
      Some((_, previous_to, previous_kind)) if *previous_kind == kind => *previous_to = to,
      _ => spans.push((from, to, kind)),
    }
  }
  spans
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn spans_split_at_the_committed_and_pending_positions() {
    assert_eq!(
      rail_spans(0.4, Some(0.7)),
      vec![
        (0.0, 0.4, RailKind::Primary),
        (0.4, 0.7, RailKind::Warning),
        (0.7, 1.0, RailKind::Track),
      ]
    );
    assert_eq!(
      rail_spans(0.7, Some(0.4)),
      vec![
        (0.0, 0.4, RailKind::Primary),
        (0.4, 0.7, RailKind::Warning),
        (0.7, 1.0, RailKind::Track),
      ]
    );
    assert_eq!(
      rail_spans(0.4, None),
      vec![(0.0, 0.4, RailKind::Primary), (0.4, 1.0, RailKind::Track),]
    );
  }
  #[test]
  fn waveform_bars_use_the_span_colour() {
    let colors = RailColors {
      primary: Hsla::red(),
      warning: Hsla::green(),
      track: Hsla::blue(),
    };
    let spans = rail_spans(0.4, Some(0.7));
    assert_eq!(color_at(&spans, 0.2, colors), colors.primary);
    assert_eq!(color_at(&spans, 0.5, colors), colors.warning);
    assert_eq!(color_at(&spans, 0.8, colors), colors.track);
  }
}
