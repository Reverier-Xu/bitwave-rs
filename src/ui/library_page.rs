//! The media library page: albums as artwork cards, songs as a dense list.
//!
//! The page is stateless. The window owns the search input, the selected view,
//! and the opened album; this module only lays them out and hands every
//! activation back through the callbacks in [`LibraryPageProps`].

use std::{path::PathBuf, rc::Rc, sync::Arc};

use woocraft::{
  ActiveTheme, Button, ButtonVariants as _, Icon, IconName, Input, InputState, MenuExt as _,
  Scrollbar, ScrollbarShow, Selectable as _, Sizable, Size, Spinner, StyleSized as _,
  StyledExt as _, WidgetGroup,
  gpui::{
    AnyElement, App, ElementId, Entity, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, RenderImage, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, UniformListScrollHandle, Window, black, div, img,
    prelude::FluentBuilder as _, rems, uniform_list,
  },
  h_flex, v_flex,
};

use crate::{
  i18n,
  library::{Album, CoverMap, ScanState, Track},
  ui::{
    AlbumOpenAction, CoverRequestAction, EmptyStateProps, LibraryViewAction, PlayAction,
    ShuffleAction, TrackActivateAction, TrackListProps, TrackMenuActions, TrackMenuProps,
    WindowAction, album_count, empty_state, format_duration, generated_cover, list_heading,
    page_bottom_inset, page_top_inset, play_activate, playlist_menu, scan_banner, track_count,
    track_list, track_menu,
  },
};

/// Which collection the library body shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LibraryView {
  /// Album artwork cards.
  #[default]
  Albums,
  /// Every catalog track as a row.
  Songs,
}

/// Everything one library render needs.
pub struct LibraryPageProps {
  /// All album buckets.
  pub albums: Vec<Album>,
  /// The songs to list: the whole catalog, or the search results when the
  /// query is not empty.
  pub songs: Vec<Track>,
  pub query: String,
  pub view: LibraryView,
  /// Album opened for detail, `None` for the overview.
  pub album: Option<Album>,
  pub scan: ScanState,
  /// Whether the catalog is still being opened from disk.
  pub loading: bool,
  pub has_roots: bool,
  pub total_tracks: usize,
  pub total_albums: usize,
  pub total_duration: f64,
  pub search: Entity<InputState>,
  pub covers: CoverMap,
  /// Path of the media session's current source.
  pub current: Option<PathBuf>,
  pub playing: bool,
  pub scroll: UniformListScrollHandle,
  /// Scroll state of the virtualized album grid.
  pub grid_scroll: UniformListScrollHandle,
  /// Asks for decoded artwork for the cards and rows in view.
  pub on_covers: CoverRequestAction,
  /// Expanded sidebar width in rems, used to size the album grid.
  pub sidebar_width: f32,
  pub on_view: LibraryViewAction,
  /// Opens an album by key, or closes it with `None`.
  pub on_album: AlbumOpenAction,
  pub on_play: PlayAction,
  pub on_shuffle: ShuffleAction,
  pub on_add_folder: WindowAction,
  pub on_rescan: WindowAction,
  pub on_clear_search: WindowAction,
  /// Playlist targets and queue callbacks for row and album context menus.
  pub menus: TrackMenuActions,
}

/// Builds the library page.
pub fn library_page(cx: &mut App, window: &mut Window, props: LibraryPageProps) -> AnyElement {
  let theme = cx.theme();
  let content_width = content_width_rem(window, props.sidebar_width);
  let header = page_header(cx, &props);
  let banner = scan_banner(cx, &props.scan);
  let body = page_body(cx, content_width, props);

  div()
    .size_full()
    .bg(theme.background)
    .text_color(theme.foreground)
    .overflow_hidden()
    .flex()
    .flex_col()
    .gap(rems(1.0))
    .pt(rems(page_top_inset()))
    .child(header)
    .when_some(banner, |this, banner| this.child(banner))
    .child(div().flex_1().min_h_0().w_full().child(body))
    .into_any_element()
}

/// The page's left and right padding together.
const PAGE_PADDING_REM: f32 = 4.0;
/// Grid scrollbar and the grid's own trailing inset.
const GRID_INSET_REM: f32 = 1.5;
/// Gap between a card's artwork and its caption block.
const CARD_ARTWORK_GAP_REM: f32 = 0.4;
/// Gap between an album's title and its subtitle. It is deliberately smaller
/// than [`CARD_ARTWORK_GAP_REM`]: the title's line box already adds leading
/// below the glyphs, so an equal gap would read as a hole.
const CARD_CAPTION_GAP_REM: f32 = 0.15;
/// Empty space between two grid rows.
const GRID_ROW_GAP_REM: f32 = 0.9;

/// The exact height of a card below its artwork: the artwork gap, the title
/// line, the caption gap, and the subtitle line.
fn card_caption_height_rem() -> f32 {
  CARD_ARTWORK_GAP_REM + Size::Medium.em(1.25).0 + CARD_CAPTION_GAP_REM + Size::Small.em(1.25).0
}

/// Width available to page content in rems: the window, less the sidebar and
/// the page's horizontal padding.
fn content_width_rem(window: &Window, sidebar_width: f32) -> f32 {
  let rem = f32::from(window.rem_size()).max(1.0);
  (f32::from(window.viewport_size().width) / rem - sidebar_width - PAGE_PADDING_REM - 1.0).max(1.0)
}

fn page_header(cx: &App, props: &LibraryPageProps) -> AnyElement {
  let (toggle, rescan, add) = header_controls(cx, props);
  v_flex()
    .w_full()
    .px(rems(2.0))
    .gap(rems(0.85))
    .child(page_heading(cx, props))
    // One toolbar row: search and the view switch on the leading edge, then a
    // flexible spacer, then the folder actions pinned to the trailing edge.
    .child(
      h_flex()
        .w_full()
        .items_center()
        .gap(rems(0.55))
        .child(search_field(cx, &props.search, &props.on_clear_search))
        .child(toggle)
        .child(div().flex_1())
        .when_some(rescan, |this, rescan| this.child(rescan))
        .child(add),
    )
    .into_any_element()
}

fn page_heading(cx: &App, props: &LibraryPageProps) -> AnyElement {
  let theme = cx.theme();
  let stats = format!(
    "{} · {} · {}",
    track_count(props.total_tracks),
    album_count(props.total_albums),
    format_duration(props.total_duration),
  );
  // Title on the leading edge, catalog totals on the trailing edge, both at
  // the same medium size: one readable line above the toolbar.
  h_flex()
    .w_full()
    .min_w_0()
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
        .child(i18n::t("library.title")),
    )
    .child(
      div()
        .flex_shrink_0()
        .text_size(Size::Medium.text_size())
        .line_height(Size::Medium.em(1.3))
        .text_color(theme.muted_foreground)
        .child(stats),
    )
    .into_any_element()
}

/// The controls other than the search field, in visual order. The caller
/// places the search field itself because its width follows the header mode.
#[allow(clippy::type_complexity)]
fn header_controls(
  cx: &App, props: &LibraryPageProps,
) -> (AnyElement, Option<AnyElement>, AnyElement) {
  let theme = cx.theme();
  let view = props.view;
  let on_view = props.on_view.clone();
  let on_add = props.on_add_folder.clone();
  let on_rescan = props.on_rescan.clone();

  let view_toggle = h_flex()
    .flex_shrink_0()
    .container_padding(Size::Small)
    .container_gap(Size::Small)
    .container_rounded(Size::Small)
    .bg(theme.state.selected)
    .child(
      Button::new("library-view-albums")
        .flat()
        .small()
        .selected(view == LibraryView::Albums)
        .icon(Icon::new(IconName::Grid).with_size(Size::Medium))
        .on_click({
          let on_view = on_view.clone();
          move |_, window, cx| on_view(LibraryView::Albums, window, cx)
        }),
    )
    .child(
      Button::new("library-view-songs")
        .flat()
        .small()
        .selected(view == LibraryView::Songs)
        .icon(Icon::new(IconName::List).with_size(Size::Medium))
        .on_click(move |_, window, cx| on_view(LibraryView::Songs, window, cx)),
    )
    .into_any_element();

  let rescan = props.has_roots.then(|| {
    Button::new("library-rescan")
      .flat()
      .medium()
      .icon(Icon::new(IconName::ArrowClockwise))
      .label(i18n::t("library.rescan"))
      .on_click(move |_, window, cx| on_rescan(window, cx))
      .into_any_element()
  });
  let add = Button::new("library-add-folder")
    .primary()
    .medium()
    .icon(Icon::new(IconName::FolderAdd))
    .label(i18n::t("library.add_folder"))
    .on_click(move |_, window, cx| on_add(window, cx))
    .into_any_element();
  (view_toggle, rescan, add)
}

/// The standard Medium input with a search glyph drawn inside it.
///
/// The input keeps its own component box (`component_height` = 2rem), border,
/// radius and padding; the glyph is only an overlay and the left padding is
/// derived from the same size tokens, so the field lines up with every other
/// component in the header.
fn search_field(cx: &App, input: &Entity<InputState>, on_clear: &WindowAction) -> AnyElement {
  let theme = cx.theme();
  let empty = input.read(cx).value().is_empty();
  let inset = Size::Medium.component_px();
  let text_inset = rems(Size::Medium.component_height().0 + inset.0 + 0.0625);
  let clear = on_clear.clone();
  let focus = input.clone();
  div()
    .relative()
    .w(rems(15.0))
    .flex_shrink_0()
    .child(
      WidgetGroup::new("library-search")
        .medium()
        .w_full()
        // Both flanks are square component buttons, so the group reads as
        // icon-button / field / icon-button rather than a decorated input.
        .child(
          Button::new("library-search-icon")
            .medium()
            .icon(Icon::new(IconName::Search).with_size(Size::Small))
            .on_click(move |_, window, cx| {
              focus.update(cx, |input, cx| input.focus(window, cx));
            }),
        )
        .child(Input::new(input).medium().flex_1().cleanable(false))
        .child(
          Button::new("library-search-clear")
            .medium()
            .icon(Icon::new(IconName::Dismiss))
            .on_click(move |_, window, cx| clear(window, cx)),
        ),
    )
    // The kernel placeholder does not paint for an empty single-line buffer in
    // this Woocraft version; draw it inert above the group.
    .when(empty, |this| {
      this.child(
        div()
          .absolute()
          .left(text_inset)
          .right(rems(2.6))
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
              .child(i18n::t("library.search_placeholder")),
          ),
      )
    })
    .into_any_element()
}

/// The catalog is opening on the background executor; say so instead of
/// showing the empty-library call to action.
fn loading_state(cx: &App) -> AnyElement {
  let theme = cx.theme();
  v_flex()
    .size_full()
    .items_center()
    .justify_center()
    .gap(rems(0.9))
    .child(Spinner::new().large().color(theme.muted_foreground))
    .child(
      div()
        .text_size(rems(1.2))
        .line_height(rems(1.5))
        .font_semibold()
        .child(i18n::t("library.loading")),
    )
    .child(
      div()
        .max_w(rems(26.0))
        .text_center()
        .text_size(Size::Small.text_size())
        .line_height(Size::Small.em(1.45))
        .text_color(theme.muted_foreground)
        .child(i18n::t("library.loading_hint")),
    )
    .into_any_element()
}

fn page_body(cx: &App, content_width: f32, props: LibraryPageProps) -> AnyElement {
  if props.loading {
    return loading_state(cx);
  }
  if props.total_tracks == 0 {
    let (label, action) = if props.has_roots {
      (i18n::t("library.rescan"), props.on_rescan.clone())
    } else {
      (i18n::t("library.add_folder"), props.on_add_folder.clone())
    };
    return empty_state(
      cx,
      EmptyStateProps {
        icon: IconName::FolderOpen,
        title: i18n::t("library.empty"),
        hint: if props.has_roots {
          i18n::t("library.empty_rescan_hint")
        } else {
          i18n::t("library.empty_hint")
        },
        action: Some((label, action)),
      },
    );
  }

  if !props.query.trim().is_empty() {
    if props.songs.is_empty() {
      return empty_state(
        cx,
        EmptyStateProps {
          icon: IconName::Search,
          title: i18n::t("library.no_results"),
          hint: i18n::t("library.no_results_hint"),
          action: None,
        },
      );
    }
    return list_page(
      cx,
      &props.songs,
      &props,
      "library-search-songs",
      i18n::t("library.results"),
      Some(track_count(props.songs.len())),
    );
  }

  if let Some(album) = props.album.clone() {
    return album_detail(cx, &props, album);
  }

  match props.view {
    LibraryView::Albums => {
      if props.albums.is_empty() {
        return empty_state(
          cx,
          EmptyStateProps {
            icon: IconName::Library,
            title: i18n::t("library.no_albums"),
            hint: i18n::t("library.no_albums_hint"),
            action: None,
          },
        );
      }
      album_grid(content_width, &props)
    }
    LibraryView::Songs => list_page(
      cx,
      &props.songs,
      &props,
      "library-songs",
      i18n::t("library.songs"),
      Some(track_count(props.total_tracks)),
    ),
  }
}

/// A heading over the whole track list, shared by the search and song views.
fn list_page(
  cx: &App, tracks: &[Track], props: &LibraryPageProps, id: &'static str, label: String,
  detail: Option<String>,
) -> AnyElement {
  let on_activate: TrackActivateAction = play_activate(&props.on_play);
  v_flex()
    .size_full()
    .gap(rems(0.35))
    .child(div().px(rems(2.0)).child(list_heading(cx, label, detail)))
    .child(track_list(TrackListProps {
      id,
      tracks,
      covers: &props.covers,
      current: props.current.as_deref(),
      current_index: None,
      playing: props.playing,
      padding_x_rem: 2.0,
      bottom_gap_rem: page_bottom_inset(),
      scroll: &props.scroll,
      on_activate: &on_activate,
      remove: None,
      remove_queue: None,
      menus: &props.menus,
      on_covers: &props.on_covers,
    }))
    .into_any_element()
}

fn album_grid(content_width: f32, props: &LibraryPageProps) -> AnyElement {
  let available = (content_width - GRID_INSET_REM).max(5.0);
  let gap = 1.25;
  let target = 9.5;
  let columns = ((available / (target + gap)).floor() as usize).clamp(1, 8);
  // Wrapping counts a gap after every column, including the last, so the card
  // gives up one full gap. The extra 0.05 keeps a rounding error from pushing
  // the last column onto a new row.
  let card = ((available / columns as f32) - gap - 0.05).clamp(7.0, 12.0);
  let row_height = card + card_caption_height_rem() + GRID_ROW_GAP_REM;
  let albums = Rc::new(props.albums.clone());
  let covers = props.covers.clone();
  let on_covers = props.on_covers.clone();
  let on_album = props.on_album.clone();
  let play = props.on_play.clone();
  let shuffle = props.on_shuffle.clone();
  let menus = props.menus.clone();
  let scrollbar = props.grid_scroll.clone();
  let rows = albums.len().div_ceil(columns);
  // A uniform list has no footer slot. Append whole empty rows after the real
  // ones so the final album can scroll clear of the transport instead of
  // staying trapped underneath it.
  let spacer_rows = if rows == 0 {
    0
  } else {
    (page_bottom_inset() / row_height).ceil() as usize
  };

  // Rows are virtualized: only the visible albums are laid out, and only those
  // keys are requested from the artwork cache. A 2000-album library therefore
  // holds the dozen covers on screen, not two thousand.
  let grid = uniform_list(
    "library-album-grid",
    rows + spacer_rows,
    move |range, _window, cx| {
      let mut missing = Vec::new();
      let rendered = range
        .map(|row| {
          if row >= rows {
            return h_flex().h(rems(row_height)).w_full().into_any_element();
          }
          let start = row * columns;
          let end = (start + columns).min(albums.len());
          let cards = (start..end)
            .map(|index| {
              let album = &albums[index];
              let cover = covers.get(&album.key);
              if cover.is_none() {
                missing.push(album.key.clone());
              }
              let paths: Rc<Vec<PathBuf>> = Rc::new(
                album
                  .tracks
                  .iter()
                  .map(|track| track.path.clone())
                  .collect(),
              );
              let open = on_album.clone();
              let open_key = album.key.clone();
              let play = play.clone();
              let shuffle = shuffle.clone();
              let menus = menus.clone();
              album_card(
                cx,
                album,
                cover,
                card,
                paths,
                &play,
                &shuffle,
                &menus,
                move |window, cx| open(Some(open_key.clone()), window, cx),
              )
            })
            .collect::<Vec<_>>();
          h_flex()
            .h(rems(row_height))
            .w_full()
            .items_start()
            .gap(rems(gap))
            .px(rems(2.0))
            .children(cards)
            .into_any_element()
        })
        .collect::<Vec<_>>();
      if !missing.is_empty() {
        let request = on_covers.clone();
        cx.defer(move |cx| request(missing, cx));
      }
      rendered
    },
  )
  .track_scroll(&scrollbar)
  .flex_1()
  .min_w_0()
  .h_full();

  h_flex()
    .size_full()
    .child(grid)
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

#[allow(clippy::too_many_arguments)]
fn album_card(
  cx: &App, album: &Album, cover: Option<Arc<RenderImage>>, width: f32, paths: Rc<Vec<PathBuf>>,
  play: &PlayAction, shuffle: &ShuffleAction, menus: &TrackMenuActions,
  on_open: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
  let theme = cx.theme();
  let group = format!("album-card-{}", album.key);
  let radius = rems((width * 0.055).clamp(0.45, 1.0));
  let subtitle = match &album.artist {
    Some(artist) => format!("{artist} · {}", track_count(album.tracks.len())),
    None => track_count(album.tracks.len()),
  };
  let artwork = cover_art(cx, cover, &album.title, width);

  // The hover play affordance and the context menu start the same album from
  // different entry points; both own a clone of the album's playable paths.
  let hover_play = play.clone();
  let hover_paths = paths.clone();
  let menu_play = play.clone();
  let menu_shuffle = shuffle.clone();
  let menu_paths = paths;
  let menu_ids: Vec<u64> = album.tracks.iter().map(|track| track.id).collect();
  let menu_actions = menus.clone();
  let menu_id = format!("album-card-menu-{}", album.key);

  let card = div()
    .id(ElementId::Name(format!("album-card-{}", album.key).into()))
    .group(group.clone())
    .w(rems(width))
    .flex_shrink_0()
    .flex()
    .flex_col()
    .gap(rems(CARD_ARTWORK_GAP_REM))
    .cursor_pointer()
    .on_click(move |_, window, cx| on_open(window, cx))
    .child(
      div()
        .relative()
        .w_full()
        .h(rems(width))
        .flex_shrink_0()
        .rounded(radius)
        .overflow_hidden()
        .bg(theme.state.selected)
        .shadow_md()
        .child(artwork)
        // A quiet scrim so the play affordance always reads, on a bright
        // cover as well as a dark one.
        .child(
          div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(black().opacity(0.0))
            .group_hover(group.clone(), |style| style.bg(black().opacity(0.22))),
        )
        .child(
          div()
            .absolute()
            .right(rems(0.55))
            .bottom(rems(0.55))
            .size(Size::Medium.component_height())
            .flex()
            .items_center()
            .justify_center()
            .rounded(Size::Medium.component_height())
            .bg(theme.primary)
            .shadow_lg()
            .opacity(0.0)
            .group_hover(group.clone(), |style| style.opacity(1.0))
            .id(ElementId::Name(
              format!("album-card-play-{}", album.key).into(),
            ))
            .on_click(move |_, window, cx| hover_play((*hover_paths).clone(), 0, window, cx))
            .child(
              Icon::new(IconName::PlayFilled)
                .with_size(Size::Small)
                .text_color(theme.primary_foreground),
            ),
        ),
    )
    .child(
      v_flex()
        .w_full()
        .min_w_0()
        .gap(rems(CARD_CAPTION_GAP_REM))
        .child(
          div()
            .w_full()
            .min_w_0()
            .truncate()
            .text_size(Size::Medium.text_size())
            .line_height(Size::Medium.em(1.25))
            .font_semibold()
            .child(album.title.clone()),
        )
        .child(
          div()
            .w_full()
            .min_w_0()
            .truncate()
            .text_size(Size::Small.text_size())
            .line_height(Size::Small.em(1.25))
            .text_color(theme.muted_foreground)
            .child(subtitle),
        ),
    );

  // The wrapper gives each card's menu its own element-state path; the grid
  // renders every card from one closure, so the popover alone would be shared.
  let card = card
    .menu(move |menu, window, cx| {
      let play = menu_play.clone();
      let paths = menu_paths.clone();
      let on_play: WindowAction = Rc::new(move |window, cx| play((*paths).clone(), 0, window, cx));
      let shuffle = menu_shuffle.clone();
      let paths = menu_paths.clone();
      let on_shuffle: WindowAction =
        Rc::new(move |window, cx| shuffle((*paths).clone(), window, cx));
      track_menu(
        menu,
        window,
        cx,
        TrackMenuProps {
          ids: menu_ids.clone(),
          paths: (*menu_paths).clone(),
          actions: menu_actions.clone(),
          on_play,
          on_shuffle: Some(on_shuffle),
          on_remove: None,
          remove_id: None,
          on_remove_queue: None,
        },
      )
    })
    .at_pointer();

  div()
    .id(ElementId::Name(menu_id.into()))
    .child(card)
    .into_any_element()
}

fn album_detail(cx: &App, props: &LibraryPageProps, album: Album) -> AnyElement {
  let theme = cx.theme();
  let cover = props.covers.get(&album.key);
  let back = props.on_album.clone();
  let play = props.on_play.clone();
  let shuffle = props.on_shuffle.clone();
  let paths: Rc<Vec<PathBuf>> = Rc::new(
    album
      .tracks
      .iter()
      .map(|track| track.path.clone())
      .collect(),
  );
  let play_paths = Rc::clone(&paths);
  let shuffle_paths = paths;
  let menu_ids: Vec<u64> = album.tracks.iter().map(|track| track.id).collect();
  let album_menus = props.menus.clone();
  let on_activate: TrackActivateAction = play_activate(&props.on_play);
  let hero_width = 10.5;
  let hero = match cover {
    Some(cover) => div()
      .size(rems(hero_width))
      .flex_shrink_0()
      .rounded(rems(0.9))
      .overflow_hidden()
      .shadow_lg()
      .child(img(cover).size_full().object_fit(ObjectFit::Cover))
      .into_any_element(),
    None => div()
      .size(rems(hero_width))
      .flex_shrink_0()
      .rounded(rems(0.9))
      .overflow_hidden()
      .shadow_lg()
      .child(generated_cover(cx, &album.title, hero_width, None))
      .into_any_element(),
  };

  let meta = format!(
    "{} · {}",
    track_count(album.tracks.len()),
    format_duration(album.duration_secs())
  );

  v_flex()
    .size_full()
    .gap(rems(0.8))
    .child(
      v_flex()
        .w_full()
        .px(rems(2.0))
        .gap(rems(0.8))
        .child(
          h_flex().flex_shrink_0().items_center().child(
            Button::new("library-album-back")
              .flat()
              .medium()
              .icon(Icon::new(IconName::ArrowLeft))
              .label(i18n::t("library.all_albums"))
              .on_click(move |_, window, cx| back(None, window, cx)),
          ),
        )
        .child(
          h_flex()
            .flex_shrink_0()
            .flex_wrap()
            .items_end()
            .gap(rems(1.5))
            .child(hero)
            .child(
              v_flex()
                .flex_1()
                .min_w(rems(15.0))
                .gap(rems(0.3))
                .pb(rems(0.35))
                .child(
                  div()
                    .text_size(Size::Small.text_size())
                    .font_semibold()
                    .text_color(theme.muted_foreground)
                    .child(i18n::t("library.album")),
                )
                .child(
                  div()
                    .line_clamp(2)
                    .text_size(rems(2.1))
                    .line_height(rems(2.5))
                    .font_semibold()
                    .child(album.title.clone()),
                )
                .when_some(album.artist.clone(), |this, artist| {
                  this.child(
                    div()
                      .truncate()
                      .text_size(rems(1.0))
                      .text_color(theme.muted_foreground)
                      .child(artist),
                  )
                })
                .child(
                  div()
                    .text_size(Size::Small.text_size())
                    .text_color(theme.muted_foreground.opacity(0.8))
                    .child(meta.clone()),
                )
                .child(
                  h_flex()
                    .mt(rems(0.55))
                    .gap(rems(0.5))
                    .child(
                      Button::new("library-album-play")
                        .primary()
                        .medium()
                        .icon(Icon::new(IconName::PlayFilled))
                        .label(i18n::t("library.play_all"))
                        .on_click(move |_, window, cx| play((*play_paths).clone(), 0, window, cx)),
                    )
                    .child(
                      Button::new("library-album-shuffle")
                        .flat()
                        .medium()
                        .icon(Icon::new(IconName::ArrowShuffle))
                        .label(i18n::t("library.shuffle"))
                        .on_click(move |_, window, cx| {
                          shuffle((*shuffle_paths).clone(), window, cx)
                        }),
                    )
                    .child(
                      Button::new("library-album-add")
                        .flat()
                        .medium()
                        .icon(Icon::new(IconName::Add))
                        .label(i18n::t("menu.add_to_playlist"))
                        .menu(move |menu, window, cx| {
                          playlist_menu(menu, window, cx, menu_ids.clone(), &album_menus)
                        }),
                    ),
                ),
            ),
        )
        .child(list_heading(
          cx,
          i18n::t("library.track_list"),
          Some(meta.clone()),
        )),
    )
    .child(track_list(TrackListProps {
      id: "library-album-tracks",
      tracks: &album.tracks,
      covers: &props.covers,
      current: props.current.as_deref(),
      current_index: None,
      playing: props.playing,
      padding_x_rem: 2.0,
      bottom_gap_rem: page_bottom_inset(),
      scroll: &props.scroll,
      on_activate: &on_activate,
      remove: None,
      remove_queue: None,
      menus: &props.menus,
      on_covers: &props.on_covers,
    }))
    .into_any_element()
}

fn cover_art(cx: &App, cover: Option<Arc<RenderImage>>, title: &str, width: f32) -> AnyElement {
  match cover {
    Some(cover) => img(cover)
      .size_full()
      .object_fit(ObjectFit::Cover)
      .into_any_element(),
    None => generated_cover(cx, title, width, None),
  }
}
