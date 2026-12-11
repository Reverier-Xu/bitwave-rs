use woocraft::{
  Button, ButtonVariants as _, Icon, IconName, PopupMenuItem, Sizable, Size, TitleBar,
  gpui::{
    App, InteractiveElement as _, IntoElement, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, Window, div, rems, transparent_black,
  },
};

use crate::{
  actions::{OpenMedia, Quit, ToggleSidebar},
  i18n,
  ui::{SIDEBAR_WIDTH_REM, chrome},
};

/// The transparent title bar, mounted on the overlay layer.
///
/// It spans the entire window and uses a higher deferred priority than the
/// stage chrome, so it always paints on top of the transport and future panels.
pub fn title_bar(
  window: &Window, sidebar_width: f32, sidebar_visible: bool,
  on_hover: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
  let layout = toggle_layout(sidebar_width, macos_traffic_light_inset(window));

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
          .icon(Icon::new("bitwave").colorized(false))
          .title_menu(|menu, _, _| {
            menu
              .item(PopupMenuItem::new(i18n::t("menu.open_media")).action(Box::new(OpenMedia)))
              .item(
                PopupMenuItem::new(i18n::t("menu.toggle_sidebar")).action(Box::new(ToggleSidebar)),
              )
              .separator()
              .item(PopupMenuItem::new(i18n::t("menu.quit")).action(Box::new(Quit)))
          })
          .pl(rems(layout.title_leading))
          .bg(transparent_black())
          .language_button(true)
          .theme_button(true)
          .languages(["zh_CN", "zh_TW", "en_US", "ja_JP"])
          .on_language_button_click(|_, window, _| {
            window.set_window_title(&i18n::t("app.title"));
          }),
      )
      .child(
        div()
          .absolute()
          .top(rems(Size::Medium.container_py().0))
          .left(rems(layout.left))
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
  .with_priority(1)
}

/// Where the sidebar toggle sits at a given sidebar width, and how far the
/// title group is inset to make room for it once the sidebar is collapsed.
struct ToggleLayout {
  left: f32,
  title_leading: f32,
}

/// Lays the toggle out one container gap beyond the sidebar's animated right
/// edge. Collapsing the sidebar turns it into a leading control, so the title
/// group moves right by the toggle and one container gap; the title bar's own
/// container padding stays in place.
fn toggle_layout(sidebar_width: f32, traffic_light_inset: f32) -> ToggleLayout {
  let size = Size::Medium;
  let padding = size.container_px().0;
  let gap = size.container_gap().0;
  let toggle_width = size.component_height().0;
  let collapse = (1.0 - sidebar_width / SIDEBAR_WIDTH_REM).clamp(0.0, 1.0);
  ToggleLayout {
    // macOS keeps its native traffic lights at the window edge. The toggle
    // only needs to skip them as it approaches that edge, so the inset fades
    // in with the collapse instead of moving the expanded toggle.
    left: sidebar_width + padding + traffic_light_inset * collapse,
    title_leading: padding + collapse * (toggle_width + gap),
  }
}

/// The leading area woocraft's title bar reserves for the native macOS traffic
/// lights, in rems.
///
/// woocraft applies this inset inside its own title group, so an overlay that
/// wants to put a control before the title has to skip the same area. The
/// constants mirror `TRAFFIC_LIGHT_PADDING` and `TRAFFIC_LIGHT_MARGIN` in
/// woocraft's `title_bar.rs`.
#[cfg(target_os = "macos")]
fn macos_traffic_light_inset(window: &Window) -> f32 {
  if window.is_fullscreen() || window.is_simple_fullscreen() {
    return 0.0;
  }
  let rem_size = f32::from(window.rem_size());
  if rem_size > 0.0 {
    64.0 / rem_size + 1.6
  } else {
    0.0
  }
}

#[cfg(not(target_os = "macos"))]
fn macos_traffic_light_inset(_: &Window) -> f32 {
  0.0
}

#[cfg(test)]
mod tests {
  use super::{SIDEBAR_WIDTH_REM, Size, toggle_layout};

  fn gap() -> f32 {
    Size::Medium.container_gap().0
  }

  fn padding() -> f32 {
    Size::Medium.container_px().0
  }

  fn toggle_width() -> f32 {
    Size::Medium.component_height().0
  }

  #[test]
  fn expanded_toggle_stays_just_outside_the_sidebar() {
    let layout = toggle_layout(SIDEBAR_WIDTH_REM, 0.0);
    assert_eq!(layout.left, SIDEBAR_WIDTH_REM + padding());
    assert_eq!(layout.title_leading, padding());
  }

  #[test]
  fn collapsed_toggle_leads_the_title_group() {
    let layout = toggle_layout(0.0, 0.0);
    assert_eq!(layout.left, padding());
    assert_eq!(layout.title_leading, padding() + toggle_width() + gap());
    assert_eq!(layout.left + toggle_width() + gap(), layout.title_leading);
  }

  #[test]
  fn macos_traffic_lights_push_only_the_collapsed_toggle() {
    let expanded = toggle_layout(SIDEBAR_WIDTH_REM, 4.0);
    let collapsed = toggle_layout(0.0, 4.0);
    assert_eq!(expanded.left, SIDEBAR_WIDTH_REM + padding());
    assert_eq!(collapsed.left, padding() + 4.0);
    assert_eq!(collapsed.title_leading, padding() + toggle_width() + gap());
  }

  #[test]
  fn toggle_moves_left_through_the_collapse() {
    let expanded = toggle_layout(SIDEBAR_WIDTH_REM, 0.0);
    let middle = toggle_layout(SIDEBAR_WIDTH_REM / 2.0, 0.0);
    let collapsed = toggle_layout(0.0, 0.0);
    assert!(expanded.left > middle.left);
    assert!(middle.left > collapsed.left);
  }
}
