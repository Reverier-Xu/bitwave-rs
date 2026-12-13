//! The centered empty / no-results composition shared by pages and dialogs.

use woocraft::{
  ActiveTheme, Button, ButtonVariants as _, Icon, IconName, Sizable, Size, StyledExt as _,
  gpui::{
    AnyElement, App, IntoElement, ParentElement as _, Styled as _, div,
    prelude::FluentBuilder as _, rems,
  },
};

use crate::ui::WindowAction;

/// Content for one empty state.
pub struct EmptyStateProps {
  pub icon: IconName,
  pub title: String,
  /// A short explanation under the title; skipped when empty.
  pub hint: String,
  /// A primary call to action under the hint.
  pub action: Option<(String, WindowAction)>,
}

/// Renders a vertically centered icon, title, hint, and optional action.
///
/// The caller gives it all remaining height, so the block stays centered in
/// the page body instead of hugging the header.
pub fn empty_state(cx: &App, props: EmptyStateProps) -> AnyElement {
  let theme = cx.theme();
  let icon_box = 4.5;
  let action = props.action;

  div()
    .size_full()
    .flex()
    .flex_col()
    .items_center()
    .justify_center()
    .gap(rems(0.9))
    .px(rems(2.0))
    .child(
      div()
        .size(rems(icon_box))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(rems(icon_box * 0.32))
        .bg(theme.state.selected)
        .child(
          Icon::new(props.icon)
            .size(rems(icon_box * 0.42))
            .text_color(theme.muted_foreground.opacity(0.86)),
        ),
    )
    .child(
      div()
        .text_size(rems(1.2))
        .line_height(rems(1.5))
        .font_semibold()
        .child(props.title),
    )
    .when(!props.hint.is_empty(), |this| {
      this.child(
        div()
          .max_w(rems(26.0))
          .text_center()
          .text_size(Size::Small.text_size())
          .line_height(Size::Small.em(1.45))
          .text_color(theme.muted_foreground)
          .child(props.hint),
      )
    })
    .when_some(action, |this, (label, action)| {
      this.child(
        div().mt(rems(0.4)).child(
          Button::new("empty-state-action")
            .primary()
            .medium()
            .label(label)
            .on_click(move |_, window, cx| action(window, cx)),
        ),
      )
    })
    .into_any_element()
}
