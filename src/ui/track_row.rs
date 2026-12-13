//! One row of a track list, shared by the library and playlist pages.
//!
//! Rows are uniform height so pages can render them through `uniform_list`
//! and keep a library with thousands of tracks cheap to scroll. The cover is
//! handed in already decoded; the artwork cache owns the read.

use std::{path::Path, rc::Rc, sync::Arc};

use woocraft::{
  ActiveTheme, Icon, IconName, MenuExt as _, Scrollbar, ScrollbarShow, Size, StyledExt as _,
  gpui::{
    AnyElement, App, ElementId, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, RenderImage, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, UniformListScrollHandle, div, img, prelude::FluentBuilder as _, rems,
    uniform_list,
  },
  h_flex,
};

use crate::{
  library::{CoverMap, Track, track_cover_key},
  ui::{
    CoverRequestAction, QueueRemoveAction, TrackActivateAction, TrackMenuActions, TrackMenuProps,
    TrackRemoveAction, WindowAction, format_duration, track_menu,
  },
};

/// Height every row occupies, used by the uniform lists that host them.
pub const ROW_HEIGHT_REM: f32 = 3.4;

/// Everything one row needs; callers own the playback decision.
pub struct TrackRowProps {
  /// Stable suffix for the row element id and its hover group.
  pub key: String,
  /// Zero-based position in the list, shown as a one-based number.
  pub index: usize,
  pub track: Track,
  /// Decoded album artwork, when it has been cached.
  pub cover: Option<Arc<RenderImage>>,
  /// Whether this track is the media session's current source.
  pub current: bool,
  /// Whether the current source is actually playing.
  pub playing: bool,
  /// Horizontal inset applied inside the row wrapper, so it belongs to the
  /// scrolling content rather than the list viewport.
  pub padding_x_rem: f32,
  /// Called when the row itself is activated.
  pub on_play: WindowAction,
  /// Adds "remove from playlist" to the row's context menu.
  pub on_remove: Option<TrackRemoveAction>,
  /// Adds "remove from queue" to the row's context menu.
  pub on_remove_queue: Option<WindowAction>,
  /// Playlist targets and queue callbacks shared by the context menu.
  pub menus: TrackMenuActions,
}

/// Everything a track list needs to render its rows lazily.
pub struct TrackListProps<'a> {
  /// Stable element id for the uniform list.
  pub id: &'static str,
  pub tracks: &'a [Track],
  pub covers: &'a CoverMap,
  /// Path of the media session's current source.
  pub current: Option<&'a Path>,
  /// Exact current row, for lists that may repeat a path (the queue). When
  /// present it wins over the path match.
  pub current_index: Option<usize>,
  pub playing: bool,
  /// Horizontal content inset, applied to each row.
  pub padding_x_rem: f32,
  /// Blank space appended after the last row **inside the scroll content**, so
  /// the transport never leaves the final row permanently underneath it.
  /// Uniform lists have no footer, so this is rounded up to whole row slots.
  pub bottom_gap_rem: f32,
  pub scroll: &'a UniformListScrollHandle,
  /// Activates a row. Library and playlist lists start their paths; the queue
  /// page jumps to the queue position instead.
  pub on_activate: &'a TrackActivateAction,
  /// Adds "remove from playlist" to every row's context menu when present.
  pub remove: Option<&'a TrackRemoveAction>,
  /// Adds "remove from queue" to every row's context menu when present, bound
  /// to the row's queue position.
  pub remove_queue: Option<&'a QueueRemoveAction>,
  /// Playlist targets and queue callbacks for the row context menu.
  pub menus: &'a TrackMenuActions,
  /// Asks for decoded artwork for rows in the visible range.
  pub on_covers: &'a CoverRequestAction,
}

/// Renders the track rows of a page through `uniform_list`.
///
/// The uniforms list renders lazily during paint, so every value it needs is
/// cloned into the row closure up front. Covers and paths are shared through
/// `Rc`; only the small row metadata is copied.
pub fn track_list(props: TrackListProps) -> AnyElement {
  let rows: Vec<Track> = props.tracks.to_vec();
  let covers = props.covers.clone();
  let current = props.current.map(Path::to_path_buf);
  let current_index = props.current_index;
  let on_activate = props.on_activate.clone();
  let remove = props.remove.cloned();
  let remove_queue = props.remove_queue.cloned();
  let playing = props.playing;
  let menus = props.menus.clone();
  let scroll = props.scroll.clone();
  let on_covers = props.on_covers.clone();
  let padding_x_rem = props.padding_x_rem;
  let bottom_gap_rem = props.bottom_gap_rem;
  let paths: Rc<Vec<std::path::PathBuf>> =
    Rc::new(rows.iter().map(|track| track.path.clone()).collect());
  let count = rows.len();
  let spacer_rows = if count == 0 {
    0
  } else {
    (bottom_gap_rem / ROW_HEIGHT_REM).ceil() as usize
  };
  let item_count = count + spacer_rows;
  let id = props.id;
  let scrollbar = scroll.clone();

  let list = uniform_list(id, item_count, move |range, _window, cx| {
    let mut missing = Vec::new();
    let mut rendered = Vec::with_capacity(range.len());
    for index in range {
      if index >= count {
        rendered.push(div().h(rems(ROW_HEIGHT_REM)).w_full().into_any_element());
        continue;
      }
      let rendered_row = {
        let track = rows[index].clone();
        let cover_key = track_cover_key(&track);
        let cover = covers.get(&cover_key);
        if cover.is_none() {
          missing.push(cover_key);
        }
        let paths = Rc::clone(&paths);
        let on_activate = on_activate.clone();
        let on_play: WindowAction = Rc::new(move |window, cx| {
          on_activate(Rc::clone(&paths), index, window, cx);
        });
        let on_remove = remove.clone();
        let on_remove_queue = remove_queue.as_ref().map(|remove| {
          let remove = remove.clone();
          let on_remove: WindowAction = Rc::new(move |window, cx| remove(index, window, cx));
          on_remove
        });
        let is_current = match current_index {
          Some(current) => current == index,
          None => current.as_deref() == Some(track.path.as_path()),
        };
        let menus = menus.clone();
        track_row(
          cx,
          TrackRowProps {
            key: format!("{id}-{index}"),
            index,
            track,
            cover,
            current: is_current,
            playing,
            padding_x_rem,
            on_play,
            on_remove,
            on_remove_queue,
            menus,
          },
        )
      };
      rendered.push(rendered_row);
    }
    if !missing.is_empty() {
      let request = on_covers.clone();
      cx.defer(move |cx| request(missing, cx));
    }
    rendered
  })
  .track_scroll(&scrollbar)
  .flex_1()
  .min_w_0()
  .h_full();

  // `uniform_list` is the viewport-lazy list primitive (it only builds the
  // visible range), so its scroll region needs Woocraft's scrollbar attached
  // rather than a `Scroll` wrapper, which cannot virtualize.
  // The Scrollbar owns a full-size absolute hitbox. Keep it in a narrow
  // right-hand lane so it only receives wheel/drag input over the strip it
  // draws; the list viewport keeps the rest, including its rows.
  h_flex()
    .flex_1()
    .min_h_0()
    .w_full()
    .child(list)
    .child(
      div()
        .relative()
        .flex_shrink_0()
        .h_full()
        .w(rems(1.0))
        .child(Scrollbar::vertical(&scrollbar).scrollbar_show(ScrollbarShow::Always)),
    )
    .into_any_element()
}

/// Renders one track row.
pub fn track_row(cx: &App, props: TrackRowProps) -> AnyElement {
  let theme = cx.theme();
  let group = format!("track-row-{}", props.key);
  let index_cell = index_cell(cx, &props, &group);
  let cover = cover(cx, props.cover.clone());
  let subtitle = subtitle(&props.track);
  let duration = props
    .track
    .duration_secs
    .filter(|seconds| *seconds > 0.0)
    .map(format_duration)
    .unwrap_or_else(|| "--:--".to_owned());
  let title_color = if props.current {
    theme.accent
  } else {
    theme.foreground
  };
  let on_play = props.on_play;
  // Context-menu data, kept separate from the row's own click behaviour: the
  // row plays its list, the menu starts, queues, or files the track.
  let menu_play = on_play.clone();
  let menu_track = props.track.id;
  // Zero is the sentinel for a queue row resolved outside the catalog: it has
  // no playlist identity, so the add-to-playlist submenu stays absent.
  let menu_ids = if props.track.id == 0 {
    Vec::new()
  } else {
    vec![props.track.id]
  };
  let menu_paths = vec![props.track.path.clone()];
  let menu_actions = props.menus.clone();
  let menu_remove = props.on_remove.clone();
  let menu_remove_queue = props.on_remove_queue.clone();
  let menu_id = format!("track-row-menu-{}", props.key);

  let activate = div()
    .id(ElementId::Name(format!("track-row-{}", props.key).into()))
    .flex()
    .flex_1()
    .min_w_0()
    .h_full()
    .items_center()
    .gap(rems(0.75))
    .cursor_pointer()
    .on_click(move |_, window, cx| on_play(window, cx))
    .child(index_cell)
    .child(cover)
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
            .text_color(title_color)
            .child(props.track.title.clone()),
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
    );

  let mut row = div()
    .group(group.clone())
    .w_full()
    .h(rems(ROW_HEIGHT_REM))
    .flex_shrink_0()
    .flex()
    .items_center()
    .px(rems(0.6))
    .rounded(theme.radius)
    .when(props.current, |this| {
      this.bg(theme.state.selected.opacity(0.55))
    })
    .hover(|style| style.bg(theme.state.hover))
    .child(activate)
    .child(
      div()
        .flex_shrink_0()
        .w(rems(4.0))
        .text_right()
        .text_size(Size::Small.text_size())
        .text_color(theme.muted_foreground.opacity(0.8))
        .child(duration),
    );

  // Removal lives in the row's context menu; the row itself keeps a quiet
  // trailing gutter so the duration column stays aligned across pages.
  row = row.child(div().flex_shrink_0().w(rems(1.6)));

  // A right-click menu on the whole row. The unique wrapper keeps the menu's
  // element state per row: `uniform_list` rows share one element id path, and
  // the popover alone would key every row's menu to the same state.
  let row = row
    .menu(move |menu, window, cx| {
      track_menu(
        menu,
        window,
        cx,
        TrackMenuProps {
          ids: menu_ids.clone(),
          paths: menu_paths.clone(),
          actions: menu_actions.clone(),
          on_play: menu_play.clone(),
          on_shuffle: None,
          on_remove: menu_remove.clone(),
          remove_id: Some(menu_track),
          on_remove_queue: menu_remove_queue.clone(),
        },
      )
    })
    .at_pointer();

  div()
    .id(ElementId::Name(menu_id.into()))
    .w_full()
    .flex_shrink_0()
    .px(rems(props.padding_x_rem))
    .child(row)
    .into_any_element()
}

/// The leading cell: the position, or a play / pause glyph for the current
/// track. On hover the number gives way to a play glyph, like a desktop player.
fn index_cell(cx: &App, props: &TrackRowProps, group: &str) -> AnyElement {
  let theme = cx.theme();
  let cell = div()
    .relative()
    .w(rems(1.5))
    .h_full()
    .flex_shrink_0()
    .flex()
    .items_center()
    .justify_center();

  if props.current {
    return cell
      .child(
        Icon::new(if props.playing {
          IconName::PauseFilled
        } else {
          IconName::PlayFilled
        })
        .size(rems(0.85))
        .text_color(theme.accent),
      )
      .into_any_element();
  }

  cell
    .child(
      div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .text_size(Size::Small.text_size())
        .text_color(theme.muted_foreground.opacity(0.75))
        .group_hover(group.to_owned(), |style| style.opacity(0.0))
        .child((props.index + 1).to_string()),
    )
    .child(
      div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .opacity(0.0)
        .group_hover(group.to_owned(), |style| style.opacity(1.0))
        .child(
          Icon::new(IconName::PlayFilled)
            .size(rems(0.78))
            .text_color(theme.foreground),
        ),
    )
    .into_any_element()
}

/// A 2.25rem square cover with the themed placeholder underneath.
pub fn cover(cx: &App, cover: Option<Arc<RenderImage>>) -> AnyElement {
  let theme = cx.theme();
  let size = rems(2.25);
  match cover {
    Some(cover) => div()
      .size(size)
      .flex_shrink_0()
      .rounded(theme.radius)
      .overflow_hidden()
      .child(img(cover).size_full().object_fit(ObjectFit::Cover))
      .into_any_element(),
    None => div()
      .size(size)
      .flex_shrink_0()
      .flex()
      .items_center()
      .justify_center()
      .rounded(theme.radius)
      .bg(theme.state.selected)
      .child(
        Icon::new(IconName::MusicNote2)
          .size(rems(1.0))
          .text_color(theme.muted_foreground.opacity(0.8)),
      )
      .into_any_element(),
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
