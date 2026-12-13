//! Compact volume control for the transport bar.
//!
//! Collapsed, it is a speaker button with a 2px level line underneath that
//! appears while the pointer is over it. The wheel nudges the volume in large
//! steps; a click expands the button into the standard [`Slider`] component,
//! and a click anywhere else folds it back. Both the expansion and the level
//! line are animated transitions rather than instant state changes.

use std::{rc::Rc, time::Duration};

use woocraft::{
  ActiveTheme, Button, ButtonVariants as _, Easing, Icon, IconName, Selectable as _, Sizable, Size,
  Slider, SliderEvent, SliderState, Transition,
  gpui::{
    App, AppContext as _, ElementId, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, ScrollDelta, ScrollEvent, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px, relative, rems,
  },
  transition,
};

use crate::ui::ease_out_expo;

/// Width of the expanded slider, in rems.
const SLIDER_WIDTH_REM: f32 = 7.0;
/// One wheel notch moves the volume by this much; a full loudness jump should
/// be a flick of the wheel, not a scroll.
const WHEEL_STEP: f32 = 5.0;

type VolumeHandler = Rc<dyn Fn(f64, &mut Window, &mut App)>;

/// Everything the volume control needs for one render.
pub struct VolumeControlProps {
  /// Stable suffix for the keyed UI state and element ids.
  pub id: SharedString,
  /// Current volume, 0..=100.
  pub volume: f64,
  /// Receives every new volume as it is produced.
  pub on_volume: VolumeHandler,
}

struct VolumeState {
  hovered: bool,
  expanded: bool,
  /// The standard slider; it owns the value and emits `SliderEvent::Change`.
  slider: Entity<SliderState>,
  /// The last value reported outward.
  volume: f64,
  /// Set while the control writes an external volume into the slider, so that
  /// programmatic change does not echo back into the session.
  syncing: bool,
  on_volume: VolumeHandler,
  _slider_events: Subscription,
}

/// Builds the volume control.
pub fn volume_control(
  window: &mut Window, cx: &mut App, props: VolumeControlProps,
) -> impl IntoElement {
  let target = props.volume.clamp(0.0, 100.0) as f32;
  let state = window.use_keyed_state(
    ElementId::Name(format!("volume-state-{}", props.id).into()),
    cx,
    |window, cx| {
      let slider = cx.new(|_| {
        SliderState::new()
          .min(0.0)
          .max(100.0)
          .step(1.0)
          .with_immediate(true)
          .default_value(target)
      });
      let events = cx.subscribe_in(
        &slider,
        window,
        |state: &mut VolumeState, _, event: &SliderEvent, window, cx| {
          if state.syncing {
            return;
          }
          let SliderEvent::Change(value) = event else {
            return;
          };
          let value = f64::from(value.start());
          if (value - state.volume).abs() < 0.001 {
            return;
          }
          state.volume = value;
          (state.on_volume)(value, window, cx);
          cx.notify();
        },
      );
      VolumeState {
        hovered: false,
        expanded: false,
        slider,
        volume: f64::from(target),
        syncing: false,
        on_volume: Rc::new(|_, _, _| {}),
        _slider_events: events,
      }
    },
  );

  // The session is the authority on volume. When it changes from anywhere
  // else, move the slider without letting that programmatic change echo back
  // into the session.
  if (state.read(cx).volume - f64::from(target)).abs() >= 0.001 {
    let slider = state.read(cx).slider.clone();
    state.update(cx, |state, _| state.syncing = true);
    slider.update(cx, |slider, cx| slider.set_value(target, cx));
    let actual = f64::from(slider.read(cx).value().start());
    state.update(cx, |state, _| {
      state.syncing = false;
      state.volume = actual;
    });
  }
  // The handler is rebuilt every frame and captures the current window entity.
  state.update(cx, |state, _| state.on_volume = props.on_volume.clone());

  let (hovered, expanded, volume) = {
    let state = state.read(cx);
    (state.hovered, state.expanded, state.volume)
  };
  let slider_width = transition(
    (format!("volume-slider-width-{}", props.id), "rem"),
    if expanded { SLIDER_WIDTH_REM } else { 0.0 },
    Transition::new(Duration::from_millis(180)).easing(Easing::Custom(Rc::new(ease_out_expo))),
    window,
    cx,
  );
  // A hover line under the button; it fades instead of popping in and out.
  let rail_opacity = transition(
    (format!("volume-rail-opacity-{}", props.id), "alpha"),
    if hovered && !expanded { 1.0 } else { 0.0 },
    Transition::new(Duration::from_millis(120)).easing(Easing::EaseOut),
    window,
    cx,
  );
  let theme = cx.theme();
  let icon = volume_icon(volume);
  let fraction = (volume / 100.0) as f32;
  let id = props.id.clone();

  let state_for_button = state.clone();
  let state_for_hover = state.clone();
  let state_for_out = state.clone();
  let state_for_wheel = state.clone();

  let button = Button::new(ElementId::Name(format!("volume-button-{id}").into()))
    .flat()
    .medium()
    .selected(expanded)
    .icon(Icon::new(icon))
    .on_click(move |_, _, cx| {
      state_for_button.update(cx, |state, cx| {
        state.expanded = !state.expanded;
        cx.notify();
      });
    });

  let hover_rail = div()
    .absolute()
    .left(rems(0.35))
    .right(rems(0.35))
    .bottom(px(2.0))
    .h(px(2.0))
    .rounded(px(1.0))
    .overflow_hidden()
    .bg(theme.foreground.opacity(0.12))
    .opacity(rail_opacity)
    .child(
      div()
        .h_full()
        .w(relative(fraction))
        .rounded(px(1.0))
        .bg(theme.primary),
    );

  let slider_state = state.read(cx).slider.clone();
  let slider = Slider::new(format!("volume-slider-{id}"), &slider_state)
    .medium()
    .w_full();

  div()
    .id(ElementId::Name(format!("volume-control-{id}").into()))
    .relative()
    .flex()
    .flex_row()
    .items_center()
    .gap(rems(0.1))
    .on_hover(move |hovered, _, cx| {
      state_for_hover.update(cx, |state, cx| {
        if state.hovered != *hovered {
          state.hovered = *hovered;
          cx.notify();
        }
      });
    })
    .on_mouse_down_out(move |_, _, cx| {
      state_for_out.update(cx, |state, cx| {
        if state.expanded {
          state.expanded = false;
          cx.notify();
        }
      });
    })
    .on_scroll(move |event: &ScrollEvent, _, cx: &mut App| {
      if !state_for_wheel.read(cx).hovered {
        return;
      }
      let scroll = match event.delta {
        ScrollDelta::Lines(lines) => lines.y,
        ScrollDelta::Pixels(pixels) => f32::from(pixels.y) / 30.0,
      };
      if scroll.abs() < f32::EPSILON {
        return;
      }
      // Wheel up (negative scroll) makes it louder, matching every other
      // player and the direction a scroll container's content moves.
      let step = if scroll < 0.0 {
        WHEEL_STEP
      } else {
        -WHEEL_STEP
      };
      let slider = state_for_wheel.read(cx).slider.clone();
      let current = slider.read(cx).value().start();
      slider.update(cx, |slider, cx| {
        slider.set_value((current + step).clamp(0.0, 100.0), cx);
      });
      cx.stop_propagation();
    })
    .child(
      div()
        .relative()
        .flex_shrink_0()
        .child(button)
        .child(hover_rail),
    )
    // The slider expands out of the button; content keeps its full width and
    // is clipped by the animated container.
    .child(
      div()
        .flex_shrink_0()
        .h(rems(Size::Medium.component_height().0))
        .w(rems(slider_width))
        .overflow_hidden()
        .opacity((slider_width / SLIDER_WIDTH_REM).clamp(0.0, 1.0))
        .when(expanded || slider_width > 0.01, |this| this.child(slider)),
    )
}

fn volume_icon(volume: f64) -> IconName {
  if volume <= 0.5 {
    IconName::SpeakerMute
  } else if volume < 50.0 {
    IconName::Speaker1
  } else {
    IconName::Speaker2
  }
}
