//! Context menus for catalog tracks and albums.
//!
//! The menus only describe actions; the window owns the queue, the playlists,
//! and the dialogs, and hands the builders a [`TrackMenuActions`] bundle of
//! callbacks. The same entries are shared by library rows, album cards, and
//! playlist rows, so a track behaves the same wherever it is right-clicked.

use std::{path::PathBuf, rc::Rc};

use woocraft::{
  IconName, PopupMenu, PopupMenuItem,
  gpui::{Context, Window},
};

use crate::{
  i18n,
  ui::{
    EnqueueAction, PlayNextAction, PlaylistAddAction, PlaylistCreateAction, TrackRemoveAction,
    WindowAction,
  },
};

/// One playlist a menu can add tracks to.
#[derive(Clone, Debug)]
pub struct PlaylistTarget {
  pub id: u64,
  pub name: String,
}

impl PlaylistTarget {
  pub fn new(id: u64, name: impl Into<String>) -> Self {
    Self {
      id,
      name: name.into(),
    }
  }
}

/// Callbacks every track and album menu needs.
///
/// Playback itself stays out of this bundle: a row plays its own list, an album
/// plays its own tracks, and the context supplies that closure separately.
#[derive(Clone)]
pub struct TrackMenuActions {
  /// Playlists that accept "add to playlist", in sidebar order.
  pub playlists: Rc<Vec<PlaylistTarget>>,
  /// Starts `paths` right after the current queue entry.
  pub play_next: PlayNextAction,
  /// Appends `paths` to the queue.
  pub enqueue: EnqueueAction,
  /// Adds catalog track ids to an existing playlist.
  pub add_to_playlist: PlaylistAddAction,
  /// Opens the naming dialog for a playlist holding these track ids.
  pub new_playlist: PlaylistCreateAction,
}

/// Everything one context menu needs about its target.
pub struct TrackMenuProps {
  /// Catalog ids the menu acts on.
  pub ids: Vec<u64>,
  /// The same tracks as queue paths, in the order they should play.
  pub paths: Vec<PathBuf>,
  pub actions: TrackMenuActions,
  /// Starts the queue this menu belongs to (the row's list, the album, …).
  pub on_play: WindowAction,
  /// Adds "Shuffle" next to "Play" when the target has an order to shuffle.
  pub on_shuffle: Option<WindowAction>,
  /// Removes the target from the open playlist.
  pub on_remove: Option<TrackRemoveAction>,
  /// The id `on_remove` should be called with.
  pub remove_id: Option<u64>,
  /// Removes the target from the play queue. Separate from `on_remove`
  /// because a queue is addressed by position, not by catalog id.
  pub on_remove_queue: Option<WindowAction>,
}

/// Builds the shared track / album context menu.
pub fn track_menu(
  menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>, props: TrackMenuProps,
) -> PopupMenu {
  let on_play = props.on_play;
  let play_next = props.actions.play_next.clone();
  let enqueue = props.actions.enqueue.clone();
  let paths: Rc<Vec<PathBuf>> = Rc::new(props.paths);

  let mut menu = menu.item(
    PopupMenuItem::new(i18n::t("menu.play"))
      .icon(IconName::PlayFilled)
      .on_click(move |_, window, cx| on_play(window, cx)),
  );
  if let Some(on_shuffle) = props.on_shuffle {
    menu = menu.item(
      PopupMenuItem::new(i18n::t("library.shuffle"))
        .icon(IconName::ArrowShuffle)
        .on_click(move |_, window, cx| on_shuffle(window, cx)),
    );
  }
  menu = menu
    .item(
      PopupMenuItem::new(i18n::t("menu.play_next"))
        .icon(IconName::NextFilled)
        .on_click({
          let paths = paths.clone();
          let play_next = play_next.clone();
          move |_, window, cx| play_next((*paths).clone(), window, cx)
        }),
    )
    .item(
      PopupMenuItem::new(i18n::t("menu.add_to_queue"))
        .icon(IconName::List)
        .on_click({
          let paths = paths.clone();
          let enqueue = enqueue.clone();
          move |_, window, cx| enqueue((*paths).clone(), window, cx)
        }),
    )
    .separator();

  // A path outside the catalog has no track id to file into a playlist; the
  // queue's fallback rows therefore offer queue actions only.
  if !props.ids.is_empty() {
    menu = menu.submenu(
      i18n::t("menu.add_to_playlist"),
      window,
      cx,
      playlist_submenu(props.ids, props.actions.clone()),
    );
  }

  if let (Some(on_remove), Some(remove_id)) = (props.on_remove, props.remove_id) {
    menu = menu.separator().item(
      PopupMenuItem::new(i18n::t("menu.remove_from_playlist"))
        .icon(IconName::Dismiss)
        .on_click(move |_, window, cx| on_remove(remove_id, window, cx)),
    );
  }
  if let Some(on_remove) = props.on_remove_queue {
    menu = menu.separator().item(
      PopupMenuItem::new(i18n::t("menu.remove_from_queue"))
        .icon(IconName::Dismiss)
        .on_click(move |_, window, cx| on_remove(window, cx)),
    );
  }

  menu
}

/// Builds a playlist-only menu for a "Add to playlist" button.
pub fn playlist_menu(
  menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>, ids: Vec<u64>,
  actions: &TrackMenuActions,
) -> PopupMenu {
  playlist_targets(menu, window, cx, ids, actions)
}

/// The submenu builder handed to [`PopupMenu::submenu`].
fn playlist_submenu(
  ids: Vec<u64>, actions: TrackMenuActions,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
  move |menu, window, cx| playlist_targets(menu, window, cx, ids.clone(), &actions)
}

/// Lists every playlist, then "New playlist…".
///
/// An empty playlist list would leave a menu with a single item, so the
/// separator is only drawn when there is something above it.
fn playlist_targets(
  menu: PopupMenu, _window: &mut Window, _cx: &mut Context<PopupMenu>, ids: Vec<u64>,
  actions: &TrackMenuActions,
) -> PopupMenu {
  let mut menu = menu;
  let ids: Rc<Vec<u64>> = Rc::new(ids);
  for target in actions.playlists.iter() {
    let add = actions.add_to_playlist.clone();
    let ids = ids.clone();
    let playlist = target.id;
    menu = menu.item(
      PopupMenuItem::new(target.name.clone())
        .icon(IconName::MusicNote2)
        .on_click(move |_, window, cx| add(playlist, (*ids).clone(), window, cx)),
    );
  }
  if !actions.playlists.is_empty() {
    menu = menu.separator();
  }
  let new_playlist = actions.new_playlist.clone();
  let new_ids = ids;
  menu.item(
    PopupMenuItem::new(i18n::t("menu.new_playlist"))
      .icon(IconName::Add)
      .on_click(move |_, window, cx| new_playlist((*new_ids).clone(), window, cx)),
  )
}
