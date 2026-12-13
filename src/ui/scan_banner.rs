//! The inline progress strip shared by the library and playlist pages.
//!
//! Scanning and importing run in the background; this strip is how the pages
//! show that work without blocking the catalog they already have.

use woocraft::{
  ActiveTheme, Icon, IconName, Progress, Sizable, Size, Spinner,
  gpui::{AnyElement, App, IntoElement, ParentElement as _, Styled as _, div, rems},
  h_flex,
};

use crate::{i18n, library::ScanState};

/// The shared component draws the label, the percentage, and the bar; the page
/// only supplies the text and how far along the work is.
pub fn scan_banner(cx: &App, scan: &ScanState) -> Option<AnyElement> {
  let theme = cx.theme();
  match scan {
    ScanState::Idle => None,
    ScanState::Scanning {
      root,
      visited,
      total,
      indexed: _,
    } => {
      let label = format!("{} · {}", i18n::t("library.scanning"), root.display());
      Some(progress_banner(cx, label, fraction(*visited, *total)))
    }
    ScanState::Importing { done, total } => Some(progress_banner(
      cx,
      i18n::t("library.importing"),
      fraction(*done, *total),
    )),
    ScanState::Failed { message } => Some(
      banner_shell(cx)
        .child(
          Icon::new(IconName::Warning)
            .small()
            .text_color(theme.warning),
        )
        .child(banner_label(cx, message.clone()))
        .into_any_element(),
    ),
  }
}

fn banner_shell(cx: &App) -> woocraft::gpui::Div {
  let theme = cx.theme();
  h_flex()
    .w_full()
    .flex_shrink_0()
    .items_center()
    .gap(rems(0.6))
    .px(rems(0.7))
    .py(rems(0.45))
    .rounded(theme.radius)
    .bg(theme.state.selected.opacity(0.8))
}

fn banner_label(cx: &App, label: String) -> AnyElement {
  div()
    .flex_1()
    .min_w_0()
    .truncate()
    .text_size(Size::Small.text_size())
    .text_color(cx.theme().muted_foreground)
    .child(label)
    .into_any_element()
}

fn fraction(done: usize, total: usize) -> f32 {
  if total == 0 {
    0.0
  } else {
    (done as f32 / total as f32).clamp(0.0, 1.0)
  }
}

fn progress_banner(cx: &App, label: String, fraction: f32) -> AnyElement {
  let theme = cx.theme();
  banner_shell(cx)
    .child(Spinner::new().small().color(theme.muted_foreground))
    .child(
      Progress::new()
        .small()
        .flex_1()
        .min_w_0()
        .label(label)
        .value(fraction * 100.0)
        .color(theme.accent)
        .track_color(theme.state.selected)
        .text_color(theme.muted_foreground),
    )
    .into_any_element()
}
