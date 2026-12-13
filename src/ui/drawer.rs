//! Shared header for the bottom drawer pages.

use woocraft::{
  ActiveTheme, Size, StyledExt as _,
  gpui::{AnyElement, App, IntoElement, ParentElement as _, Styled as _, div, rems},
  h_flex,
};

/// One drawer header: a medium-weight title on the leading edge and a medium
/// detail line on the trailing edge. The queue and player settings both use it
/// so switching pages does not move the header around.
pub fn drawer_header(cx: &App, title: String, detail: String) -> AnyElement {
  let theme = cx.theme();
  h_flex()
    .w_full()
    .flex_shrink_0()
    .items_center()
    .justify_between()
    .gap(rems(0.8))
    .child(
      div()
        .min_w_0()
        .truncate()
        .text_size(Size::Medium.text_size())
        .line_height(Size::Medium.em(1.3))
        .font_semibold()
        .child(title),
    )
    .child(
      div()
        .min_w_0()
        .truncate()
        .text_size(Size::Medium.text_size())
        .line_height(Size::Medium.em(1.3))
        .text_color(theme.muted_foreground)
        .child(detail),
    )
    .into_any_element()
}
