//! Small text helpers shared by the library and playlist pages.

use woocraft::{
  ActiveTheme, Size, StyledExt as _,
  gpui::{
    AnyElement, App, IntoElement, ParentElement as _, Styled as _, div, prelude::FluentBuilder as _,
  },
  h_flex,
};

use crate::i18n;

/// `count` with the localized track unit, e.g. `12 tracks` / `12 首`.
pub fn track_count(count: usize) -> String {
  format!("{count} {}", i18n::t("library.tracks"))
}

/// `count` with the localized album unit, e.g. `9 albums` / `9 张专辑`.
pub fn album_count(count: usize) -> String {
  format!("{count} {}", i18n::t("library.albums"))
}

/// The quiet heading above a track list: what it is on the left, how much of
/// it on the right, with a hairline underneath.
pub fn list_heading(cx: &App, label: String, detail: Option<String>) -> AnyElement {
  let theme = cx.theme();
  h_flex()
    .w_full()
    .flex_shrink_0()
    .items_center()
    .justify_between()
    .gap(woocraft::gpui::rems(0.5))
    .px(woocraft::gpui::rems(0.6))
    .pb(woocraft::gpui::rems(0.35))
    .border_b_1()
    .border_color(theme.border.opacity(0.5))
    .child(
      div()
        .truncate()
        .text_size(Size::Small.text_size())
        .font_semibold()
        .text_color(theme.muted_foreground)
        .child(label),
    )
    .when_some(detail, |this, detail| {
      this.child(
        div()
          .truncate()
          .text_size(Size::Small.text_size())
          .text_color(theme.muted_foreground.opacity(0.7))
          .child(detail),
      )
    })
    .into_any_element()
}
