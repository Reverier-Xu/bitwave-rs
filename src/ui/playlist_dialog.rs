//! Playlist dialogs: naming a playlist, and confirming a destructive removal.
//!
//! The dialogs own neither the name nor the playlist: they hand the decision
//! back to the caller, which owns the input entity and the library.

use woocraft::{
  ActiveTheme, Button, ButtonVariants as _, Dialog, DialogMode, Input, InputState, Sizable, Size,
  StyleSized as _,
  gpui::{
    AnyElement, App, ElementId, Entity, IntoElement as _, ParentElement as _, Styled as _, Window,
    div, rems,
  },
  h_flex, v_flex,
};

use crate::i18n;

/// Builds the playlist-name dialog around `input`.
///
/// `on_close` runs when the dialog is dismissed (close button, Escape, or
/// Cancel) and `on_confirm` when the user confirms; both decide what happens to
/// the input entity.
pub fn playlist_dialog(
  id: impl Into<ElementId>, input: &Entity<InputState>, window: &mut Window, title: String,
  confirm_label: String, on_close: impl Fn(&mut Window, &mut App) + Clone + 'static,
  on_confirm: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
  let input = input.clone();
  let cancel_close = on_close.clone();
  Dialog::new(id)
    .mode(DialogMode::Modal)
    .width(rems(22.0).to_pixels(window.rem_size()))
    .title(title)
    .default_open(true)
    .on_close(move |window, cx| on_close(window, cx))
    .content(move |_, _, _| {
      let input = input.clone();
      let cancel_close = cancel_close.clone();
      let confirm = on_confirm.clone();
      v_flex()
        .container_gap(Size::Medium)
        .child(Input::new(&input).medium().w_full())
        .child(
          h_flex()
            .justify_end()
            .container_gap(Size::Medium)
            .child(
              Button::new("playlist-dialog-cancel")
                .flat()
                .medium()
                .label(i18n::t("common.cancel"))
                .on_click(move |_, window, cx| cancel_close(window, cx)),
            )
            .child(
              Button::new("playlist-dialog-confirm")
                .medium()
                .label(confirm_label.clone())
                .on_click(move |_, window, cx| confirm(window, cx)),
            ),
        )
        .into_any_element()
    })
    .into_any_element()
}

/// Builds a confirmation dialog for a destructive playlist action.
pub fn confirm_dialog(
  dialog_id: impl Into<ElementId>, window: &mut Window, title: String, message: String,
  confirm_label: String, on_close: impl Fn(&mut Window, &mut App) + Clone + 'static,
  on_confirm: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
  let cancel_close = on_close.clone();
  Dialog::new(dialog_id)
    .mode(DialogMode::Modal)
    .width(rems(24.0).to_pixels(window.rem_size()))
    .title(title)
    .default_open(true)
    .on_close(move |window, cx| on_close(window, cx))
    .content(move |_, _, cx| {
      let cancel_close = cancel_close.clone();
      let confirm = on_confirm.clone();
      let muted = cx.theme().muted_foreground;
      v_flex()
        .container_gap(Size::Medium)
        .child(
          div()
            .text_size(Size::Small.text_size())
            .line_height(Size::Small.em(1.5))
            .text_color(muted)
            .child(message.clone()),
        )
        .child(
          h_flex()
            .justify_end()
            .container_gap(Size::Medium)
            .child(
              Button::new("confirm-dialog-cancel")
                .flat()
                .medium()
                .label(i18n::t("common.cancel"))
                .on_click(move |_, window, cx| cancel_close(window, cx)),
            )
            .child(
              Button::new("confirm-dialog-confirm")
                .danger()
                .medium()
                .label(confirm_label.clone())
                .on_click(move |_, window, cx| confirm(window, cx)),
            ),
        )
        .into_any_element()
    })
    .into_any_element()
}
