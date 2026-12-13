//! Collapsible navigation sidebar.
//!
//! The sidebar is part of the base layer, beside the player column, and spans
//! the window height. The full-width title bar is overlaid on top of it, so the
//! content starts below a reserved gap instead of under the title bar.

use std::{rc::Rc, sync::Arc};

use woocraft::{
  ActiveTheme, Button, ButtonVariants as _, Icon, IconLabel, IconName, Scroll, Selectable as _,
  Sizable, Size, Spinner, StyleSized as _, StyledExt as _,
  gpui::{
    App, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _, RenderImage,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, div, img,
    prelude::FluentBuilder as _, rems,
  },
};

use crate::{i18n, ui};

/// Expanded sidebar width. The root view animates this down to zero when the
/// sidebar is hidden.
pub const WIDTH_REM: f32 = 16.0;

/// The page shown over the video surface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
  #[default]
  Player,
  Library,
  Playlist,
  /// Reserved for the settings page; no trigger renders it yet.
  #[allow(dead_code)]
  Settings,
}

/// One navigation request emitted by the sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarAction {
  Page(Page),
  Playlist(u64),
  CreatePlaylist,
}

/// A playlist summary rendered in the sidebar.
#[derive(Clone, Debug)]
pub struct SidebarPlaylist {
  pub id: u64,
  pub name: String,
}

impl SidebarPlaylist {
  pub fn new(id: u64, name: impl Into<String>) -> Self {
    Self {
      id,
      name: name.into(),
    }
  }
}

/// Callback for sidebar navigation requests.
pub type SidebarActionHandler = Rc<dyn Fn(SidebarAction, &mut Window, &mut App)>;

/// Everything the now-playing row needs.
#[derive(Clone)]
pub struct NowPlaying {
  pub title: String,
  pub subtitle: String,
  pub cover: Option<Arc<RenderImage>>,
}

/// Inputs and callbacks for one sidebar render.
pub struct SidebarProps {
  pub active_page: Page,
  pub active_playlist: Option<u64>,
  pub playlists: Vec<SidebarPlaylist>,
  pub now_playing: NowPlaying,
  /// Background catalog work is running; the library entry shows a spinner.
  pub busy: bool,
  pub on_action: SidebarActionHandler,
}

/// Renders the navigation shell.
pub fn sidebar(cx: &App, props: SidebarProps) -> impl IntoElement {
  let theme = cx.theme();
  let size = Size::Medium;
  let action = props.on_action.clone();
  let library_action = action.clone();
  let create_action = action.clone();
  let now_action = action;

  let playlists = props
    .playlists
    .iter()
    .map(|playlist| {
      let action = library_action.clone();
      let id = playlist.id;
      Button::new(format!("sidebar-playlist-{id}"))
        .flat()
        .medium()
        .expand(true)
        .selected(props.active_page == Page::Playlist && props.active_playlist == Some(playlist.id))
        .icon(Icon::new(IconName::MusicNote2))
        .label(playlist.name.clone())
        .on_click(move |_, window, cx| {
          action(SidebarAction::Playlist(id), window, cx);
        })
    })
    .collect::<Vec<_>>();
  let playlists_header = IconLabel::new("sidebar-playlists-header")
    .medium()
    .icon(Icon::new(IconName::List))
    .label(i18n::t("sidebar.playlists"))
    .label_flex_1()
    .w_full()
    // The header is a row, not a container: do not reserve container padding
    // after the trailing add button. The sidebar root already provides the
    // outer container inset.
    .pr_0()
    .child(
      Button::new("sidebar-playlist-add")
        .flat()
        .medium()
        .icon(Icon::new(IconName::Add))
        .on_click(move |_, window, cx| {
          create_action(SidebarAction::CreatePlaylist, window, cx);
        }),
    );

  // The now-playing row is a standard container: a 2.5rem content box with
  // 0.25rem of padding on every side, so the 2.5rem cover is inset equally.
  // Fixing the content height also keeps the row from changing size when
  // metadata arrives between renders.
  let content_height = size.container_height();
  let card_height = rems(content_height.0 + size.container_py().0 * 2.0);
  let cover = match props.now_playing.cover.clone() {
    Some(cover) => img(cover)
      .object_fit(ObjectFit::Cover)
      .size(content_height)
      .flex_shrink_0()
      .rounded(theme.radius)
      .into_any_element(),
    None => div()
      .size(content_height)
      .flex_shrink_0()
      .flex()
      .items_center()
      .justify_center()
      .rounded(theme.radius)
      .bg(theme.state.selected)
      .child(
        Icon::new(IconName::MusicNote2)
          .with_size(Size::Medium)
          .text_color(theme.muted_foreground),
      )
      .into_any_element(),
  };

  div()
    .flex()
    .flex_col()
    .w(rems(WIDTH_REM))
    .h_full()
    .flex_shrink_0()
    .bg(theme.background)
    .container_padding(size)
    // The sidebar content starts one container gap below the title bar.
    .pt(rems(
      ui::title_bar_height() + Size::Medium.container_gap().0,
    ))
    .container_gap(size)
    .child(
      div()
        .relative()
        .w_full()
        .child(
          Button::new("sidebar-library")
            .flat()
            .medium()
            .expand(true)
            .selected(props.active_page == Page::Library)
            .icon(Icon::new(IconName::Library))
            .label(i18n::t("sidebar.library"))
            .on_click(move |_, window, cx| {
              library_action(SidebarAction::Page(Page::Library), window, cx);
            }),
        )
        // Activity rides on the library row instead of floating between the
        // navigation and the playlist list.
        .when(props.busy, |this| {
          this.child(
            div()
              .absolute()
              .right(Size::Medium.component_px())
              .top_0()
              .bottom_0()
              .flex()
              .items_center()
              .child(Spinner::new().small().color(theme.muted_foreground)),
          )
        }),
    )
    .child(playlists_header)
    .child(
      Scroll::vertical()
        .id("sidebar-playlist-scroll")
        .flex_1()
        .min_h_0()
        .child(
          div()
            .flex()
            .flex_col()
            .container_gap(size)
            .children(playlists),
        ),
    )
    .child(
      div()
        .id("sidebar-now-playing")
        .w_full()
        .h(card_height)
        .flex_shrink_0()
        .container_padding(size)
        .rounded(theme.radius)
        .flex()
        .items_center()
        .component_gap(size)
        .cursor_pointer()
        .on_click(move |_, window, cx| {
          now_action(SidebarAction::Page(Page::Player), window, cx);
        })
        .child(cover)
        .child(
          div()
            .flex()
            .flex_col()
            .h(content_height)
            .justify_center()
            .min_w_0()
            .flex_1()
            .child(
              div()
                .min_w_0()
                .truncate()
                .text_size(size.text_size())
                .line_height(size.em(1.25))
                .font_semibold()
                .child(props.now_playing.title),
            )
            .child(
              div()
                .min_w_0()
                .truncate()
                .text_size(Size::Small.text_size())
                .line_height(Size::Small.em(1.25))
                .text_color(theme.muted_foreground)
                .child(props.now_playing.subtitle),
            ),
        ),
    )
}
