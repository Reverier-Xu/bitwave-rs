//! The playlist page: a cover mosaic, the playlist's identity, and its tracks.
//!
//! Like the library page this module is stateless. The window owns the active
//! playlist and its dialogs; every action — play, shuffle, add, rename,
//! delete, remove one track — is a callback.

use std::{path::PathBuf, rc::Rc, sync::Arc};

use woocraft::{
  ActiveTheme, Button, ButtonVariants as _, Icon, IconName, PopupMenuItem, Sizable, Size,
  StyledExt as _,
  gpui::{
    AnyElement, App, ElementId, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, RenderImage, Styled as _, StyledImage as _, UniformListScrollHandle, div,
    img, prelude::FluentBuilder as _, rems,
  },
  h_flex, v_flex,
};

use crate::{
  i18n,
  library::{CoverMap, ScanState, Track, track_cover_key},
  ui::{
    CoverRequestAction, EmptyStateProps, PlayAction, ShuffleAction, TrackActivateAction,
    TrackListProps, TrackMenuActions, TrackRemoveAction, WindowAction, empty_state,
    format_duration, generated_cover, list_heading, page_bottom_inset, page_top_inset,
    play_activate, scan_banner, track_count, track_list,
  },
};

/// One loaded playlist, ready to render.
#[derive(Clone)]
pub struct PlaylistPage {
  pub id: u64,
  pub name: String,
  pub tracks: Vec<Track>,
}

/// Everything one playlist render needs.
pub struct PlaylistPageProps {
  /// The selected playlist, `None` when the page has no target.
  pub playlist: Option<PlaylistPage>,
  pub covers: CoverMap,
  /// Scanning / importing activity, shown above the track list as well.
  pub scan: ScanState,
  pub current: Option<PathBuf>,
  pub playing: bool,
  pub scroll: UniformListScrollHandle,
  /// Asks for decoded artwork for the tiles and rows in view.
  pub on_covers: CoverRequestAction,
  pub on_play: PlayAction,
  pub on_shuffle: ShuffleAction,
  /// Removes one catalog track from this playlist.
  pub on_remove: TrackRemoveAction,
  /// Opens the library picker over this playlist.
  pub on_add_from_library: WindowAction,
  /// Opens the multi-file picker and imports the chosen media.
  pub on_import_files: WindowAction,
  pub on_rename: WindowAction,
  pub on_delete: WindowAction,
  /// Playlist targets and queue callbacks for the row context menu.
  pub menus: TrackMenuActions,
}

/// Builds the playlist page.
pub fn playlist_page(cx: &mut App, props: PlaylistPageProps) -> AnyElement {
  let theme = cx.theme();
  let Some(playlist) = props.playlist.clone() else {
    return page_shell(cx)
      .child(empty_state(
        cx,
        EmptyStateProps {
          icon: IconName::List,
          title: i18n::t("playlist.none"),
          hint: i18n::t("playlist.none_hint"),
          action: None,
        },
      ))
      .into_any_element();
  };

  let duration: f64 = playlist
    .tracks
    .iter()
    .filter_map(|track| track.duration_secs)
    .sum();
  let total = playlist.tracks.len();
  let paths: Rc<Vec<PathBuf>> = Rc::new(
    playlist
      .tracks
      .iter()
      .map(|track| track.path.clone())
      .collect(),
  );

  let play = props.on_play.clone();
  let play_paths = Rc::clone(&paths);
  let shuffle = props.on_shuffle.clone();
  let shuffle_paths = paths;
  let on_rename = props.on_rename.clone();
  let on_delete = props.on_delete.clone();
  let remove = props.on_remove.clone();
  let on_activate: TrackActivateAction = play_activate(&props.on_play);
  // The mosaic is four tiles from the playlist's artwork; ask for any that
  // are not decoded yet. Only this small set, never the whole playlist.
  let mut mosaic_keys: Vec<String> = Vec::new();
  for track in &playlist.tracks {
    let key = track_cover_key(track);
    if !mosaic_keys.contains(&key) {
      mosaic_keys.push(key);
    }
    if mosaic_keys.len() == 4 {
      break;
    }
  }
  let missing: Vec<String> = mosaic_keys
    .into_iter()
    .filter(|key| props.covers.get(key).is_none())
    .collect();
  let art = playlist_art(cx, &playlist.name, &playlist.tracks, &props.covers, 10.5);
  let meta = format!("{} · {}", track_count(total), format_duration(duration));

  let header = h_flex()
    .w_full()
    .flex_shrink_0()
    .px(rems(2.0))
    .flex_wrap()
    .items_end()
    .gap(rems(1.5))
    .child(art)
    .child(
      v_flex()
        .flex_1()
        .min_w(rems(16.0))
        .gap(rems(0.3))
        .pb(rems(0.3))
        .child(
          div()
            .text_size(Size::Small.text_size())
            .font_semibold()
            .text_color(theme.muted_foreground)
            .child(i18n::t("playlist.title")),
        )
        .child(
          div()
            .line_clamp(2)
            .text_size(rems(2.2))
            .line_height(rems(2.6))
            .font_semibold()
            .child(playlist.name.clone()),
        )
        .child(
          div()
            .text_size(Size::Small.text_size())
            .text_color(theme.muted_foreground)
            .child(meta),
        )
        .child(
          h_flex()
            .mt(rems(0.55))
            .flex_wrap()
            .items_center()
            .gap(rems(0.5))
            .child(
              Button::new("playlist-play")
                .primary()
                .medium()
                .icon(Icon::new(IconName::PlayFilled))
                .label(i18n::t("library.play_all"))
                .on_click(move |_, window, cx| play((*play_paths).clone(), 0, window, cx)),
            )
            .child(
              Button::new("playlist-shuffle")
                .flat()
                .medium()
                .icon(Icon::new(IconName::ArrowShuffle))
                .label(i18n::t("library.shuffle"))
                .on_click(move |_, window, cx| shuffle((*shuffle_paths).clone(), window, cx)),
            )
            .child(playlist_add_button(&props))
            .child(div().flex_1())
            .child(
              Button::new("playlist-rename")
                .flat()
                .medium()
                .icon(Icon::new(IconName::Edit))
                .on_click(move |_, window, cx| on_rename(window, cx)),
            )
            .child(
              Button::new("playlist-delete")
                .flat()
                .medium()
                .icon(Icon::new(IconName::Delete))
                .text_color(theme.danger)
                .on_click(move |_, window, cx| on_delete(window, cx)),
            ),
        ),
    );

  if !missing.is_empty() {
    let request = props.on_covers.clone();
    cx.defer(move |cx| request(missing, cx));
  }

  let body: AnyElement = if total == 0 {
    let action = props.on_add_from_library.clone();
    empty_state(
      cx,
      EmptyStateProps {
        icon: IconName::MusicNote2,
        title: i18n::t("playlist.empty"),
        hint: i18n::t("playlist.empty_hint"),
        action: Some((i18n::t("playlist.add_from_library"), action)),
      },
    )
  } else {
    v_flex()
      .size_full()
      .gap(rems(0.35))
      .child(div().px(rems(2.0)).child(list_heading(
        cx,
        i18n::t("playlist.tracks"),
        Some(track_count(total)),
      )))
      .child(track_list(TrackListProps {
        id: "playlist-tracks",
        tracks: &playlist.tracks,
        covers: &props.covers,
        current: props.current.as_deref(),
        current_index: None,
        playing: props.playing,
        padding_x_rem: 2.0,
        bottom_gap_rem: page_bottom_inset(),
        scroll: &props.scroll,
        on_activate: &on_activate,
        remove: Some(&remove),
        remove_queue: None,
        menus: &props.menus,
        on_covers: &props.on_covers,
      }))
      .into_any_element()
  };

  page_shell(cx)
    .id(ElementId::Name(
      format!("playlist-page-{}", playlist.id).into(),
    ))
    .child(header)
    .when_some(scan_banner(cx, &props.scan), |this, banner| {
      this.child(banner)
    })
    .child(div().flex_1().min_h_0().w_full().child(body))
    .into_any_element()
}

/// "Add" with both sources behind one dropdown: songs from the catalog, or
/// media files that get probed and indexed on the way in.
fn playlist_add_button(props: &PlaylistPageProps) -> AnyElement {
  let add_from_library = props.on_add_from_library.clone();
  let import_files = props.on_import_files.clone();
  Button::new("playlist-add-media")
    .flat()
    .medium()
    .icon(Icon::new(IconName::Add))
    .label(i18n::t("playlist.add_media"))
    .menu(move |menu, _, _| {
      let from_library = add_from_library.clone();
      let files = import_files.clone();
      menu
        .item(
          PopupMenuItem::new(i18n::t("playlist.add_from_library"))
            .icon(IconName::Library)
            .on_click(move |_, window, cx| from_library(window, cx)),
        )
        .item(
          PopupMenuItem::new(i18n::t("playlist.import_files"))
            .icon(IconName::FolderOpen)
            .on_click(move |_, window, cx| files(window, cx)),
        )
    })
    .into_any_element()
}

fn page_shell(cx: &App) -> woocraft::gpui::Div {
  let theme = cx.theme();
  div()
    .size_full()
    .bg(theme.background)
    .text_color(theme.foreground)
    .overflow_hidden()
    .flex()
    .flex_col()
    .gap(rems(1.0))
    .px(rems(2.0))
    .pt(rems(page_top_inset()))
}

/// A cover mosaic from up to four distinct album covers, cycled when the
/// playlist has fewer. Falls back to a themed tile when no track has artwork.
fn playlist_art(
  cx: &App, name: &str, tracks: &[Track], covers: &CoverMap, size: f32,
) -> AnyElement {
  let theme = cx.theme();
  let mut keys: Vec<String> = Vec::new();
  for track in tracks {
    let key = track_cover_key(track);
    if !keys.contains(&key) {
      keys.push(key);
    }
    if keys.len() == 4 {
      break;
    }
  }
  let images: Vec<Arc<RenderImage>> = keys.iter().filter_map(|key| covers.get(key)).collect();

  let radius = rems((size * 0.055).clamp(0.7, 1.1));
  let container = div()
    .size(rems(size))
    .flex_shrink_0()
    .rounded(radius)
    .overflow_hidden()
    .bg(theme.state.selected)
    .shadow_lg();

  let Some(first) = images.first().cloned() else {
    return container
      .child(generated_cover(cx, name, size, Some(IconName::List)))
      .into_any_element();
  };

  if images.len() == 1 {
    return container
      .child(img(first).size_full().object_fit(ObjectFit::Cover))
      .into_any_element();
  }

  let half = size / 2.0;
  let tiles = (0..4)
    .map(|index| {
      let image = images[index % images.len()].clone();
      div()
        .w(rems(half))
        .h(rems(half))
        .child(img(image).size_full().object_fit(ObjectFit::Cover))
        .into_any_element()
    })
    .collect::<Vec<_>>();

  container
    .flex()
    .flex_wrap()
    .children(tiles)
    .into_any_element()
}
