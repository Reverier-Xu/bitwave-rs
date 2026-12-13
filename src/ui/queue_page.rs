//! The playback queue page revealed under the transport.
//!
//! It is the same track list as the library and playlist pages: same rows,
//! same hover treatment, same context menu. The only difference is what
//! activating a row does — it jumps within the existing queue instead of
//! replacing it.

use std::rc::Rc;

use woocraft::{
  ActiveTheme, IconName,
  gpui::{
    AnyElement, App, IntoElement, ParentElement as _, Styled as _, UniformListScrollHandle, div,
    rems,
  },
  v_flex,
};

use crate::{
  i18n,
  library::{CoverMap, Track},
  ui::{
    CoverRequestAction, EmptyStateProps, QueueRemoveAction, TrackActivateAction, TrackListProps,
    TrackMenuActions, drawer_header, empty_state, track_count, track_list,
  },
};

/// Everything the queue page renders from.
pub struct QueuePageProps {
  /// One track per queue entry, resolved from the catalog where possible.
  pub tracks: Rc<Vec<Track>>,
  pub covers: CoverMap,
  /// Queue position of the entry that is loaded; the list highlights its path.
  pub current: Option<usize>,
  /// Whether the current entry is actually playing.
  pub playing: bool,
  pub scroll: UniformListScrollHandle,
  /// Playlist targets and queue callbacks for the shared row menu.
  pub menus: TrackMenuActions,
  /// Jumps playback to one queue position.
  pub on_activate: TrackActivateAction,
  /// Asks for decoded artwork for rows in view.
  pub on_covers: CoverRequestAction,
  /// Removes one entry from the queue, bound to its position.
  pub on_remove: QueueRemoveAction,
}

/// Builds the queue page.
pub fn queue_page(cx: &mut App, props: QueuePageProps) -> AnyElement {
  let theme = cx.theme().clone();
  let total = props.tracks.len();
  let position = props
    .current
    .map(|index| format!("{} / {total}", index + 1))
    .unwrap_or_else(|| track_count(total));
  let current_path = props
    .current
    .and_then(|index| props.tracks.get(index))
    .map(|track| track.path.as_path());

  let header = div()
    .px(rems(2.0))
    .child(drawer_header(cx, i18n::t("queue.title"), position));

  let body: AnyElement = if total == 0 {
    empty_state(
      cx,
      EmptyStateProps {
        icon: IconName::List,
        title: i18n::t("queue.empty"),
        hint: i18n::t("queue.empty_hint"),
        action: None,
      },
    )
  } else {
    track_list(TrackListProps {
      id: "queue-tracks",
      tracks: &props.tracks,
      covers: &props.covers,
      current: current_path,
      current_index: props.current,
      playing: props.playing,
      padding_x_rem: 2.0,
      bottom_gap_rem: 0.0,
      scroll: &props.scroll,
      on_activate: &props.on_activate,
      remove: None,
      remove_queue: Some(&props.on_remove),
      menus: &props.menus,
      on_covers: &props.on_covers,
    })
  };

  v_flex()
    .size_full()
    .bg(theme.background)
    .text_color(theme.foreground)
    .overflow_hidden()
    .gap(rems(0.6))
    .pt(rems(1.0))
    .child(header)
    // A flex wrapper, not a plain box: the shared list resolves its height
    // from this flexible column.
    .child(v_flex().flex_1().min_h_0().w_full().child(body))
    .into_any_element()
}
