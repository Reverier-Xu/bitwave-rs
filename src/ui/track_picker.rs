//! The library picker used by "add to playlist".
//!
//! A modal dialog over a virtualized list of catalog tracks. Clicking a row
//! toggles it; the search field filters through the catalog's own ranking, so
//! the picker and the library page agree on what a query means.

use std::collections::HashSet;

use woocraft::{
  ActiveTheme, Button, ButtonVariants as _, Dialog, DialogMode, Disableable as _, Icon, IconName,
  Input, InputState, Scrollbar, Sizable, Size, StyledExt as _,
  gpui::{
    AnyElement, App, ElementId, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, UniformListScrollHandle, Window, div,
    prelude::FluentBuilder as _, rems, uniform_list,
  },
  h_flex, v_flex,
};

use crate::{
  i18n,
  library::Track,
  ui::{PickerSelectAction, PickerToggleAction, WindowAction, format_duration, track_count},
};

/// Everything the picker renders from and calls back into.
#[derive(Clone)]
pub struct TrackPickerProps {
  /// Per-opening element id, so each session starts with a fresh dialog state
  /// and `Escape` (which only dismisses that state) cannot reopen it.
  pub id: String,
  /// Tracks that match the current query, already ordered by the library.
  pub tracks: Vec<Track>,
  pub selected: HashSet<u64>,
  /// Whether every filtered track is selected; drives the bulk toggle label.
  pub all_selected: bool,
  pub search: Entity<InputState>,
  pub scroll: UniformListScrollHandle,
  /// Toggles one track in the selection.
  pub on_toggle: PickerToggleAction,
  /// Selects every filtered track (`true`) or clears the selection (`false`).
  pub on_select_all: PickerSelectAction,
  pub on_close: WindowAction,
  pub on_confirm: WindowAction,
}

/// Height of one picker row.
const ROW_HEIGHT_REM: f32 = 3.0;

/// Builds the modal library picker.
pub fn track_picker(window: &mut Window, props: TrackPickerProps) -> AnyElement {
  let close = props.on_close.clone();
  let body = props.clone();
  Dialog::new(props.id)
    .mode(DialogMode::Modal)
    .width(rems(34.0).to_pixels(window.rem_size()))
    .height(rems(30.0).to_pixels(window.rem_size()))
    .title(i18n::t("playlist.add_from_library"))
    .default_open(true)
    .on_close(move |window, cx| close(window, cx))
    .content(move |_, _, cx| picker_body(cx, body.clone()))
    .into_any_element()
}

fn picker_body(cx: &mut App, props: TrackPickerProps) -> AnyElement {
  let theme = cx.theme().clone();
  let query = props.search.read(cx).value().to_string();
  let empty_query = query.trim().is_empty();
  let catalog_empty = props.tracks.is_empty() && empty_query;
  let count = props.tracks.len();
  let selected = props.selected.len();
  let all_selected = props.all_selected;

  let mut body =
    v_flex()
      .size_full()
      .gap(rems(0.7))
      .child(search_field(cx, &props.search, empty_query));

  if catalog_empty {
    body = body.child(
      div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .text_size(Size::Small.text_size())
        .text_color(theme.muted_foreground)
        .child(i18n::t("library.empty")),
    );
  } else {
    body = body
      .child(
        h_flex()
          .w_full()
          .flex_shrink_0()
          .items_center()
          .gap(rems(0.5))
          .child(
            div()
              .flex_1()
              .min_w_0()
              .truncate()
              .text_size(Size::Small.text_size())
              .text_color(theme.muted_foreground)
              .child(if count == 0 {
                i18n::t("library.no_results")
              } else {
                track_count(count)
              }),
          )
          .child(
            Button::new("playlist-picker-select-all")
              .flat()
              .small()
              .disabled(count == 0)
              .label(if all_selected {
                i18n::t("picker.clear_selection")
              } else {
                i18n::t("picker.select_all")
              })
              .on_click({
                let select = !all_selected;
                let on_select_all = props.on_select_all.clone();
                move |_, window, cx| on_select_all(select, window, cx)
              }),
          ),
      )
      .child(if count == 0 {
        div()
          .flex_1()
          .flex()
          .items_center()
          .justify_center()
          .text_size(Size::Small.text_size())
          .text_color(theme.muted_foreground)
          .child(i18n::t("library.no_results_hint"))
          .into_any_element()
      } else {
        picker_list(cx, &props)
      });
  }

  body
    .child(
      h_flex()
        .w_full()
        .flex_shrink_0()
        .items_center()
        .gap(rems(0.5))
        .pt(rems(0.2))
        .child(
          div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_size(Size::Small.text_size())
            .text_color(theme.muted_foreground)
            .child(format!("{}: {selected}", i18n::t("picker.selected"))),
        )
        .child(
          Button::new("playlist-picker-cancel")
            .flat()
            .medium()
            .label(i18n::t("common.cancel"))
            .on_click({
              let on_close = props.on_close.clone();
              move |_, window, cx| on_close(window, cx)
            }),
        )
        .child(
          Button::new("playlist-picker-confirm")
            .primary()
            .medium()
            .icon(Icon::new(IconName::Add))
            .label(i18n::t("picker.add"))
            .disabled(selected == 0)
            .on_click({
              let on_confirm = props.on_confirm.clone();
              move |_, window, cx| on_confirm(window, cx)
            }),
        ),
    )
    .into_any_element()
}

fn search_field(cx: &App, input: &Entity<InputState>, empty: bool) -> AnyElement {
  let theme = cx.theme();
  div()
    .relative()
    .w_full()
    .flex_shrink_0()
    .child(Input::new(input).medium().w_full())
    .when(empty, |this| {
      this.child(
        div()
          .absolute()
          .left(rems(0.7))
          .right(rems(0.7))
          .top_0()
          .bottom_0()
          .flex()
          .items_center()
          .min_w_0()
          .child(
            div()
              .truncate()
              .text_size(Size::Medium.text_size())
              .text_color(theme.muted_foreground)
              .child(i18n::t("picker.search_placeholder")),
          ),
      )
    })
    .into_any_element()
}

fn picker_list(_cx: &mut App, props: &TrackPickerProps) -> AnyElement {
  let tracks = props.tracks.clone();
  let selected = props.selected.clone();
  let on_toggle = props.on_toggle.clone();
  let scroll = props.scroll.clone();
  let scrollbar = scroll.clone();
  let count = tracks.len();

  let list = uniform_list(
    "playlist-picker-tracks",
    count,
    move |range, _window, cx| {
      range
        .map(|index| {
          let track = tracks[index].clone();
          let checked = selected.contains(&track.id);
          let on_toggle = on_toggle.clone();
          picker_row(cx, track, checked, on_toggle)
        })
        .collect::<Vec<_>>()
    },
  )
  .track_scroll(&scrollbar)
  .size_full();

  div()
    .relative()
    .flex_1()
    .min_h_0()
    .w_full()
    .child(list)
    .child(Scrollbar::vertical(&scrollbar))
    .into_any_element()
}

fn picker_row(cx: &App, track: Track, checked: bool, on_toggle: PickerToggleAction) -> AnyElement {
  let theme = cx.theme();
  let id = track.id;
  let subtitle = subtitle(&track);
  let duration = track
    .duration_secs
    .filter(|seconds| *seconds > 0.0)
    .map(format_duration)
    .unwrap_or_else(|| "--:--".to_owned());

  div()
    .id(ElementId::Name(format!("playlist-picker-row-{id}").into()))
    .w_full()
    .h(rems(ROW_HEIGHT_REM))
    .flex()
    .items_center()
    .gap(rems(0.65))
    .px(rems(0.5))
    .rounded(theme.radius)
    .cursor_pointer()
    .when(checked, |this| this.bg(theme.state.selected.opacity(0.7)))
    .hover(|style| style.bg(theme.state.hover))
    .on_click(move |_, window, cx| on_toggle(id, window, cx))
    .child(check_mark(cx, checked))
    .child(
      div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .justify_center()
        .gap(rems(0.1))
        .child(
          div()
            .min_w_0()
            .truncate()
            .text_size(Size::Medium.text_size())
            .line_height(Size::Medium.em(1.25))
            .font_medium()
            .child(track.title.clone()),
        )
        .when(!subtitle.is_empty(), |this| {
          this.child(
            div()
              .min_w_0()
              .truncate()
              .text_size(Size::Small.text_size())
              .line_height(Size::Small.em(1.25))
              .text_color(theme.muted_foreground.opacity(0.82))
              .child(subtitle),
          )
        }),
    )
    .child(
      div()
        .flex_shrink_0()
        .w(rems(3.6))
        .text_right()
        .text_size(Size::Small.text_size())
        .text_color(theme.muted_foreground.opacity(0.8))
        .child(duration),
    )
    .into_any_element()
}

/// The checkbox drawn by the row itself: one hit target, one toggle.
fn check_mark(cx: &App, checked: bool) -> AnyElement {
  let theme = cx.theme();
  let box_ = div()
    .size(rems(1.0))
    .flex_shrink_0()
    .flex()
    .items_center()
    .justify_center()
    .rounded(rems(0.25))
    .border_1()
    .border_color(if checked { theme.primary } else { theme.border });
  if checked {
    box_
      .bg(theme.primary)
      .child(
        Icon::new(IconName::CheckmarkFilled)
          .size(rems(0.7))
          .text_color(theme.primary_foreground),
      )
      .into_any_element()
  } else {
    box_.into_any_element()
  }
}

/// `artist · album`, keeping whichever half exists.
fn subtitle(track: &Track) -> String {
  let artist = track
    .artist
    .as_deref()
    .map(str::trim)
    .filter(|artist| !artist.is_empty());
  let album = track
    .album
    .as_deref()
    .map(str::trim)
    .filter(|album| !album.is_empty());
  match (artist, album) {
    (Some(artist), Some(album)) => format!("{artist} · {album}"),
    (Some(artist), None) => artist.to_owned(),
    (None, Some(album)) => album.to_owned(),
    (None, None) => String::new(),
  }
}
