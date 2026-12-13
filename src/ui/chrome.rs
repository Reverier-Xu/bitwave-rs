use std::time::{Duration, Instant};

use woocraft::{
  Button, ButtonVariants as _, Icon, IconName, PopupMenuItem, Sizable, Size, TitleBar,
  gpui::{
    App, InteractiveElement as _, IntoElement, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, Window, div, rems, transparent_black,
  },
};

use crate::{
  actions::{OpenMedia, Quit, ToggleSidebar},
  assets::APP_ICON,
  i18n,
  ui::{LAYER_STAGE, SIDEBAR_WIDTH_REM, chrome},
};

/// How long video chrome stays visible after the last pointer or playback
/// activity.
const AUTO_HIDE_DELAY: Duration = Duration::from_secs(5);

/// Leading area woocraft's title bar reserves for the native macOS traffic
/// lights, in pixels.
///
/// An overlay that puts a control before the title has to skip the same area,
/// which mirrors `TRAFFIC_LIGHT_PADDING` in woocraft's `title_bar.rs`.
#[cfg(target_os = "macos")]
const MACOS_TRAFFIC_LIGHT_INSET_PX: f32 = 64.0;

/// The rem margin woocraft adds around the traffic lights: its private
/// `TRAFFIC_LIGHT_MARGIN` of 0.8 applied on both sides.
#[cfg(target_os = "macos")]
const MACOS_TRAFFIC_LIGHT_MARGIN_REM: f32 = 1.6;

/// One of the elements whose hover keeps the chrome awake.
///
/// The title bar and the wash below it are one top region for visibility, but
/// they are separate hitboxes whose hover events interleave, so each source
/// stays tracked on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoverSource {
  TitleBar,
  TitleBarWash,
  Transport,
}

/// Which chrome layers are visible while video plays.
///
/// The title bar and the wash below it are one top region, the transport and
/// its gradient one bottom region. `player_hovered` is not a chrome region: it
/// records whether the pointer sits anywhere over the player page, which is
/// what decides where the pointer may be hidden.
///
/// The chrome hides [`AUTO_HIDE_DELAY`] after the last pointer or playback
/// activity; the pointer is hidden alongside it by the window, which restores
/// it on the next mouse move.
pub struct ChromeVisibility {
  title_bar_hovered: bool,
  wash_hovered: bool,
  transport_hovered: bool,
  player_hovered: bool,
  last_activity: Instant,
  was_eligible: bool,
  pub controls_visible: bool,
  pub titlebar_visible: bool,
}

impl ChromeVisibility {
  pub fn new(now: Instant) -> Self {
    Self {
      title_bar_hovered: false,
      wash_hovered: false,
      transport_hovered: false,
      player_hovered: false,
      last_activity: now,
      was_eligible: false,
      controls_visible: true,
      titlebar_visible: true,
    }
  }

  /// Reports activity: shows both layers and restarts the auto-hide deadline.
  /// Returns whether the visible state changed.
  pub fn note_activity(&mut self, now: Instant) -> bool {
    let changed = !self.controls_visible || !self.titlebar_visible;
    self.show(now);
    changed
  }

  /// Shows both layers and restarts the auto-hide deadline.
  pub fn show(&mut self, now: Instant) {
    self.last_activity = now;
    self.controls_visible = true;
    self.titlebar_visible = true;
  }

  /// Records whether one hover source holds the pointer.
  ///
  /// Entering a source is activity; leaving one starts a fresh countdown only
  /// once no source is hovered any more.
  pub fn set_hover(&mut self, source: HoverSource, hovered: bool, now: Instant) -> bool {
    match source {
      HoverSource::TitleBar => self.title_bar_hovered = hovered,
      HoverSource::TitleBarWash => self.wash_hovered = hovered,
      HoverSource::Transport => self.transport_hovered = hovered,
    }
    if hovered {
      return self.note_activity(now);
    }
    if !self.pointer_in_chrome() {
      // Leaving the chrome starts a fresh five-second countdown.
      self.last_activity = now;
    }
    false
  }

  /// Whether the pointer is inside any chrome hitbox.
  pub fn pointer_in_chrome(&self) -> bool {
    self.title_bar_hovered || self.wash_hovered || self.transport_hovered
  }

  /// Records whether the pointer is anywhere over the player page.
  ///
  /// This is a position, not an activity: entering or leaving the page does not
  /// restart the auto-hide deadline, because pointer motion already does.
  pub fn set_player_hover(&mut self, hovered: bool) {
    self.player_hovered = hovered;
  }

  /// Whether the pointer is over the player page but outside every control.
  pub fn pointer_over_player_alone(&self) -> bool {
    self.player_hovered && !self.pointer_in_chrome()
  }

  /// Advances the auto-hide state machine. Returns whether the visible state
  /// changed and the window needs a repaint.
  pub fn tick(
    &mut self, now: Instant, has_video: bool, playing: bool, sidebar_visible: bool,
  ) -> bool {
    let eligible = has_video && playing;
    if !eligible {
      self.was_eligible = false;
      let changed = !self.controls_visible || !self.titlebar_visible;
      self.show(now);
      return changed;
    }
    if !self.was_eligible {
      // Start the countdown when playback starts, not from whenever the
      // pointer last moved before the video appeared.
      self.was_eligible = true;
      let changed = !self.controls_visible || !self.titlebar_visible;
      self.show(now);
      return changed;
    }

    let mut changed = false;
    if sidebar_visible && !self.titlebar_visible {
      self.titlebar_visible = true;
      changed = true;
    }

    if self.pointer_in_chrome() {
      self.last_activity = now;
    } else if now.saturating_duration_since(self.last_activity) >= AUTO_HIDE_DELAY {
      if self.controls_visible {
        self.controls_visible = false;
        changed = true;
      }
      if !sidebar_visible && self.titlebar_visible {
        self.titlebar_visible = false;
        changed = true;
      }
    }
    changed
  }
}

/// The transparent title bar, mounted on the overlay layer.
///
/// It spans the entire window and is mounted after the stage in the same
/// deferred band, so it paints above the transport while still staying below
/// Woocraft's popovers.
pub fn title_bar(
  window: &Window, sidebar_width: f32, sidebar_visible: bool,
  on_hover: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
  let size = Size::Medium;
  let padding = size.container_px().0;
  let gap = size.container_gap().0;
  let toggle_width = size.component_height().0;
  let collapse = (1.0 - sidebar_width / SIDEBAR_WIDTH_REM).clamp(0.0, 1.0);
  // The toggle sits one container gap beyond the sidebar's animated right
  // edge. Collapsing the sidebar turns it into a leading control, so the title
  // group moves right by the toggle and one container gap; the title bar's own
  // container padding stays in place.
  let title_leading = padding + collapse * (toggle_width + gap);
  // macOS keeps its native traffic lights at the window edge, so the toggle is
  // clamped clear of the area woocraft reserves for them. Only the collapsed
  // toggle can reach that area; the expanded one already sits past it.
  let toggle_left = (sidebar_width + padding).max(padding + macos_traffic_light_inset(window));

  chrome(
    div()
      .id("title-bar-hover")
      .absolute()
      .top_0()
      .left_0()
      .w_full()
      .on_hover(on_hover)
      .child(
        TitleBar::new()
          .title(i18n::t("app.title"))
          .icon(Icon::new(APP_ICON).colorized(false))
          .title_menu(|menu, _, _| {
            menu
              .item(PopupMenuItem::new(i18n::t("menu.open_media")).action(Box::new(OpenMedia)))
              .item(
                PopupMenuItem::new(i18n::t("menu.toggle_sidebar")).action(Box::new(ToggleSidebar)),
              )
              .separator()
              .item(PopupMenuItem::new(i18n::t("menu.quit")).action(Box::new(Quit)))
          })
          .pl(rems(title_leading))
          .bg(transparent_black())
          .language_button(true)
          .theme_button(true),
      )
      .child(
        div()
          .absolute()
          .top(rems(Size::Medium.container_py().0))
          .left(rems(toggle_left))
          .child(
            Button::new("title-bar-sidebar")
              .flat()
              .medium()
              .icon(Icon::new(if sidebar_visible {
                IconName::LayoutColumnTwo
              } else {
                IconName::LayoutColumnTwoSplitLeft
              }))
              .on_click(|_, window, cx| {
                window.dispatch_action(Box::new(ToggleSidebar), cx);
              }),
          ),
      ),
  )
  .with_priority(LAYER_STAGE)
}

/// The leading area woocraft's title bar reserves for the native macOS traffic
/// lights, in rems. Zero when they are absent or hidden by fullscreen.
#[cfg(target_os = "macos")]
fn macos_traffic_light_inset(window: &Window) -> f32 {
  if window.is_fullscreen() || window.is_simple_fullscreen() {
    return 0.0;
  }
  let rem_size = f32::from(window.rem_size());
  if rem_size > 0.0 {
    MACOS_TRAFFIC_LIGHT_INSET_PX / rem_size + MACOS_TRAFFIC_LIGHT_MARGIN_REM
  } else {
    0.0
  }
}

#[cfg(not(target_os = "macos"))]
fn macos_traffic_light_inset(_: &Window) -> f32 {
  0.0
}
