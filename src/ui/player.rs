//! Audio player page.
//!
//! Video keeps the player page fully transparent so the native mpv surface
//! shows through. Audio gets a responsive now-playing composition: artwork and
//! metadata on one side, synchronized lyrics on the other. Cover size, lyric
//! type size, and gutters are all derived from the available rems, never from a
//! fixed pixel layout.

use std::{rc::Rc, sync::Arc, time::Duration};

use woocraft::{
  ActiveTheme, Easing, Icon, IconName, Scroll, Sizable, Size, Spinner, StyleSized as _,
  StyledExt as _, Transition,
  gpui::{
    AnyElement, App, IntoElement as _, ObjectFit, ParentElement as _, RenderImage, ScrollHandle,
    Styled as _, StyledImage as _, Window, div, img, point, prelude::FluentBuilder as _, px, rems,
  },
  h_flex, transition, v_flex,
};

use crate::{
  i18n,
  lyrics::{Lyrics, LyricsState},
  media::non_empty,
  ui::{title_bar_height, transport_height},
};

/// Layout inputs after the title bar and transport safe areas are removed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PlayerLayout {
  /// Available width after the page gutter.
  pub content_width: f32,
  pub content_height: f32,
  pub gutter: f32,
  pub cover: f32,
  pub title: f32,
  pub lyric: f32,
  pub column_gap: f32,
  pub wide: bool,
}

pub(crate) fn player_layout(width: f32, height: f32) -> PlayerLayout {
  let width = width.max(1.0);
  let height = height.max(1.0);
  let gutter = (width * 0.045).clamp(1.0, 3.0);
  // Cap the composition so lyric lines do not become unreadably long on a
  // 4K display, but let it grow well past the old 74rem desktop cap.
  let content_width = (width - gutter * 2.0).clamp(1.0, 130.0);
  let wide = content_width >= 44.0 && height >= 22.0;
  let cover = if wide {
    (content_width * 0.36)
      .min((height - 8.0).max(8.0))
      .clamp(8.0, 48.0)
  } else {
    (content_width.min(height * 1.2) * 0.28).clamp(6.0, 14.0)
  };
  let lyric = (content_width * 0.022).clamp(0.95, 2.4);
  let title = (lyric * 1.45).clamp(1.25, 3.6);
  let column_gap = (content_width * 0.05).clamp(1.0, 6.0);
  PlayerLayout {
    content_width,
    content_height: height,
    gutter,
    cover,
    title,
    lyric,
    column_gap,
    wide,
  }
}

/// Everything the player page needs for one render.
pub struct PlayerPageProps {
  pub title: Option<String>,
  pub artist: Option<String>,
  pub album: Option<String>,
  pub cover: Option<Arc<RenderImage>>,
  pub lyrics: LyricsState,
  pub position: f64,
  pub sidebar_width: f32,
  pub scroll: ScrollHandle,
}

/// Builds the audio player page. Callers only mount this when there is no
/// video; the video path returns an empty element.
pub fn player_page(cx: &mut App, window: &mut Window, props: PlayerPageProps) -> AnyElement {
  let theme = cx.theme();
  let rem_size = f32::from(window.rem_size());
  if rem_size <= 0.0 {
    return div().size_full().into_any_element();
  }
  let viewport = window.viewport_size();
  let page_width = (f32::from(viewport.width) / rem_size - props.sidebar_width).max(1.0);
  let page_height = f32::from(viewport.height) / rem_size;
  let top_inset = title_bar_height() + Size::Large.container_gap().0 * 2.0;
  let bottom_inset = transport_height() + Size::Large.container_gap().0 * 2.0;
  let content_height = (page_height - top_inset - bottom_inset).max(1.0);
  let layout = player_layout(page_width, content_height);

  let page = div()
    .size_full()
    .relative()
    .overflow_hidden()
    .bg(theme.background)
    .text_color(theme.foreground)
    .child(
      div()
        .absolute()
        .top(rems(top_inset))
        .bottom(rems(bottom_inset))
        .left(rems(layout.gutter))
        .right(rems(layout.gutter))
        .flex()
        .items_center()
        .justify_center()
        .child(if props.title.is_none() {
          idle_state(cx, layout)
        } else {
          playing_state(cx, window, layout, &props)
        }),
    );
  page.into_any_element()
}

fn idle_state(cx: &App, layout: PlayerLayout) -> AnyElement {
  let theme = cx.theme();
  let icon_box = (layout.lyric * 2.6).clamp(3.5, 6.5);
  let hint_size = (layout.lyric * 0.65).max(Size::Small.text_size().0);
  let hint_width = (layout.content_width * 0.3).clamp(16.0, 40.0);
  v_flex()
    .w_full()
    .max_w(rems(layout.content_width))
    .items_center()
    .justify_center()
    .container_gap(Size::Large)
    .child(
      v_flex()
        .items_center()
        .gap(Size::Large.em(1.0))
        .child(
          div()
            .size(rems(icon_box))
            .rounded(Size::Large.container_radius())
            .bg(theme.state.selected)
            .flex()
            .items_center()
            .justify_center()
            .child(
              Icon::new(IconName::MusicNote2)
                .size(rems(icon_box * 0.48))
                .text_color(theme.muted_foreground),
            ),
        )
        .child(
          div()
            .text_size(rems(layout.title))
            .line_height(rems(layout.title * 1.25))
            .font_semibold()
            .child(i18n::t("sidebar.nothing_playing")),
        ),
    )
    .child(
      div()
        .max_w(rems(hint_width))
        .text_center()
        .text_size(rems(hint_size))
        .line_height(rems(hint_size * 1.4))
        .text_color(theme.muted_foreground)
        .child(i18n::t("player.idle_hint")),
    )
    .into_any_element()
}

fn playing_state(
  cx: &mut App, window: &mut Window, layout: PlayerLayout, props: &PlayerPageProps,
) -> AnyElement {
  let foreground = cx.theme().foreground;
  let title = props.title.clone().unwrap_or_default();
  let artist =
    non_empty(props.artist.as_deref()).unwrap_or_else(|| i18n::t("player.unknown_artist"));
  let album = non_empty(props.album.as_deref()).unwrap_or_else(|| i18n::t("player.unknown_album"));
  let cover = cover_art(cx, props.cover.clone(), layout.cover);
  let lyrics = lyrics_panel(
    cx,
    window,
    layout,
    &props.lyrics,
    props.position,
    &props.scroll,
  );
  let metadata = || metadata_column(cx, layout, &title, &artist, &album);

  if layout.wide {
    h_flex()
      .w_full()
      .max_w(rems(layout.content_width))
      .h_full()
      .items_center()
      .gap(rems(layout.column_gap))
      .child(
        v_flex()
          .w(rems(layout.cover))
          .flex_shrink_0()
          .component_gap(Size::Large)
          .child(cover)
          .child(metadata()),
      )
      .child(div().flex_1().min_w_0().h_full().min_h_0().child(lyrics))
      .into_any_element()
  } else {
    let cover_row = h_flex()
      .w_full()
      .items_center()
      .gap(rems(layout.column_gap))
      .child(cover)
      .child(
        div()
          .flex_1()
          .min_w_0()
          .text_color(foreground)
          .child(metadata()),
      );
    v_flex()
      .w_full()
      .max_w(rems(layout.content_width))
      .h_full()
      .gap(rems(layout.column_gap))
      .child(cover_row)
      .child(div().flex_1().min_h_0().w_full().child(lyrics))
      .into_any_element()
  }
}

fn metadata_column(
  cx: &App, layout: PlayerLayout, title: &str, artist: &str, album: &str,
) -> AnyElement {
  let theme = cx.theme();
  let artist_size = layout.lyric.max(Size::Medium.text_size().0);
  let album_size = (layout.lyric * 0.78).max(Size::Small.text_size().0);
  v_flex()
    .min_w_0()
    .container_gap(Size::Small)
    .child(
      div()
        .text_size(rems(layout.title))
        .line_height(rems(layout.title * 1.22))
        .font_semibold()
        .line_clamp(2)
        .child(title.to_owned()),
    )
    .child(
      div()
        .text_size(rems(artist_size))
        .line_height(rems(artist_size * 1.3))
        .text_color(theme.muted_foreground)
        .truncate()
        .child(artist.to_owned()),
    )
    .child(
      div()
        .text_size(rems(album_size))
        .line_height(rems(album_size * 1.3))
        .text_color(theme.muted_foreground.opacity(0.72))
        .truncate()
        .child(album.to_owned()),
    )
    .into_any_element()
}

fn cover_art(cx: &App, cover: Option<Arc<RenderImage>>, size: f32) -> AnyElement {
  let theme = cx.theme();
  let radius = rems((size * 0.03).clamp(0.5, 1.4));
  match cover {
    Some(cover) => div()
      .size(rems(size))
      .flex_shrink_0()
      .rounded(radius)
      .overflow_hidden()
      .shadow_lg()
      .child(img(cover).size_full().object_fit(ObjectFit::Cover))
      .into_any_element(),
    None => div()
      .size(rems(size))
      .flex_shrink_0()
      .rounded(radius)
      .bg(theme.state.selected)
      .flex()
      .items_center()
      .justify_center()
      .child(
        Icon::new(IconName::MusicNote2)
          .size(rems(size * 0.18))
          .text_color(theme.muted_foreground),
      )
      .into_any_element(),
  }
}

fn lyrics_panel(
  cx: &mut App, window: &mut Window, layout: PlayerLayout, state: &LyricsState, position: f64,
  scroll: &ScrollHandle,
) -> AnyElement {
  let theme = cx.theme();
  let source = state.lyrics().map(Lyrics::source).map(str::to_owned);
  let header_size = (layout.lyric * 0.8).max(Size::Small.text_size().0);
  let header = h_flex()
    .w_full()
    .items_center()
    .component_gap(Size::Small)
    .child(
      Icon::new(IconName::TextQuote)
        .size(rems(header_size))
        .text_color(theme.muted_foreground),
    )
    .child(
      div()
        .text_size(rems(header_size))
        .font_semibold()
        .text_color(theme.muted_foreground)
        .child(i18n::t("lyrics.title")),
    )
    .child(div().flex_1())
    .when_some(source, |this, source| {
      this.child(
        div()
          .truncate()
          .text_size(rems(header_size))
          .text_color(theme.muted_foreground.opacity(0.75))
          .child(source),
      )
    });

  let body = match state {
    LyricsState::Idle | LyricsState::Empty => empty_lyrics(cx, layout),
    LyricsState::Loading => loading_lyrics(cx, layout),
    LyricsState::Failed(message) => failed_lyrics(cx, layout, message),
    LyricsState::Ready(lyrics) => lyrics_scroll(cx, window, layout, lyrics, position, scroll),
  };

  v_flex()
    .w_full()
    .h_full()
    .min_h_0()
    .component_gap(Size::Large)
    .child(header)
    .child(
      div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(body),
    )
    .into_any_element()
}

/// The scroll body starts and ends with a spacer so the first and last line
/// can reach the viewport centre; scroll item indices therefore include it.
const SCROLL_SPACERS_ABOVE: usize = 1;

fn scroll_row(line: usize) -> usize {
  line + SCROLL_SPACERS_ABOVE
}

/// Share of the page content height each spacer takes in the wide layout.
const SPACER_RATIO_WIDE: f32 = 0.4;
/// Share taken in the stacked layout, where the cover row already spends
/// height before the lyric panel starts.
const SPACER_RATIO_STACKED: f32 = 0.26;

/// Scroll offset that puts the given lyric line in the vertical centre of the
/// viewport, clamped to the scrollable range.
fn centering_offset(scroll: &ScrollHandle, line: usize) -> f32 {
  let viewport = scroll.bounds();
  let Some(item) = scroll.bounds_for_item(scroll_row(line)) else {
    return 0.0;
  };
  if viewport.size.height <= px(0.0) || item.size.height <= px(0.0) {
    return 0.0;
  }
  let max_offset = -f32::from(scroll.max_offset().y);
  (f32::from(viewport.center().y) - f32::from(item.center().y)).clamp(max_offset, 0.0)
}

fn lyrics_scroll(
  cx: &mut App, window: &mut Window, layout: PlayerLayout, lyrics: &Lyrics, position: f64,
  scroll: &ScrollHandle,
) -> AnyElement {
  let active = lyrics.active_index(position);
  let synced = lyrics.is_synced();
  let base = layout.lyric;
  let foreground = cx.theme().foreground;
  let muted = cx.theme().muted_foreground;

  // Animate the scroll position between lines instead of snapping the offset.
  let target = active
    .map(|line| centering_offset(scroll, line))
    .unwrap_or(0.0);
  let offset = transition(
    ("bitwave-lyrics", "offset"),
    target,
    Transition::new(Duration::from_millis(420))
      .easing(Easing::Custom(Rc::new(super::ease_out_expo))),
    window,
    cx,
  );
  scroll.set_offset(point(px(0.0), px(offset)));
  let lines = lyrics
    .lines()
    .iter()
    .enumerate()
    .map(|(index, line)| {
      let distance = match (synced, active) {
        (true, Some(active)) => index.abs_diff(active),
        _ => 0,
      };
      let is_active = synced && active == Some(index);
      let target_opacity = if !synced {
        0.78
      } else if is_active {
        1.0
      } else if active.is_none() {
        0.48
      } else {
        match distance {
          0 => 1.0,
          1 => 0.58,
          2 => 0.38,
          _ => 0.24,
        }
      };
      let opacity = transition(
        format!("bitwave-lyric-opacity-{index}"),
        target_opacity,
        Transition::new(Duration::from_millis(260))
          .easing(Easing::Custom(Rc::new(super::ease_out_expo))),
        window,
        cx,
      );
      let emphasis = transition(
        format!("bitwave-lyric-emphasis-{index}"),
        if is_active { 1.0_f32 } else { 0.0_f32 },
        Transition::new(Duration::from_millis(260))
          .easing(Easing::Custom(Rc::new(super::ease_out_expo))),
        window,
        cx,
      );
      let size = base * (1.0 + 0.24 * emphasis);
      // The translation follows the animated body size so the gap stays
      // consistent when the active line grows, instead of shrinking relative
      // to it.
      let translation_size = (size * 0.8).max(Size::Small.text_size().0);
      let translation = line.translation.clone();
      div()
        .w_full()
        .px(rems(layout.gutter * 0.5))
        .py(rems(base * 0.42))
        .flex()
        .flex_col()
        .container_gap(Size::Small)
        .child(
          div()
            .text_size(rems(size))
            .line_height(rems(size * 1.35))
            .text_color(foreground.opacity(opacity))
            .child(line.text.clone()),
        )
        .when_some(translation, |this, translation| {
          this.child(
            div()
              .text_size(rems(translation_size))
              .line_height(rems(translation_size * 1.3))
              .text_color(muted.opacity(0.62 + 0.28 * emphasis))
              .child(translation),
          )
        })
        .into_any_element()
    })
    .collect::<Vec<_>>();

  // Half-height spacers let the first and last lines reach the viewport
  // centre. They shift every lyric item by one scroll child index, which
  // [`scroll_row`] accounts for.
  let spacer_height = if layout.wide {
    layout.content_height * SPACER_RATIO_WIDE
  } else {
    layout.content_height * SPACER_RATIO_STACKED
  };
  let spacer = || {
    div()
      .w_full()
      .h(rems(spacer_height))
      .flex_shrink_0()
      .into_any_element()
  };
  let mut children = Vec::with_capacity(lines.len() + 2);
  children.push(spacer());
  children.extend(lines);
  children.push(spacer());

  Scroll::vertical()
    .scroll_handle(scroll)
    .flex_1()
    .min_h_0()
    .w_full()
    .pr(rems(Size::Large.container_gap().0 * 2.0))
    .children(children)
    .into_any_element()
}

fn loading_lyrics(cx: &App, layout: PlayerLayout) -> AnyElement {
  let theme = cx.theme();
  let hint_size = (layout.lyric * 0.65).max(Size::Small.text_size().0);
  let hint_width = (layout.content_width * 0.3).clamp(16.0, 40.0);
  v_flex()
    .size_full()
    .items_center()
    .justify_center()
    .container_gap(Size::Large)
    .child(
      v_flex()
        .items_center()
        .gap(Size::Large.em(1.0))
        .child(Spinner::new().large().color(theme.muted_foreground))
        .child(
          div()
            .text_size(rems(layout.lyric * 1.05))
            .font_semibold()
            .child(i18n::t("lyrics.loading")),
        ),
    )
    .child(
      div()
        .max_w(rems(hint_width))
        .text_center()
        .text_size(rems(hint_size))
        .line_height(rems(hint_size * 1.4))
        .text_color(theme.muted_foreground)
        .child(i18n::t("lyrics.loading_hint")),
    )
    .into_any_element()
}

fn failed_lyrics(cx: &App, layout: PlayerLayout, message: &str) -> AnyElement {
  let theme = cx.theme();
  let icon_box = (layout.lyric * 2.0).clamp(2.5, 5.5);
  let hint_size = (layout.lyric * 0.65).max(Size::Small.text_size().0);
  let hint_width = (layout.content_width * 0.36).clamp(18.0, 46.0);
  v_flex()
    .size_full()
    .items_center()
    .justify_center()
    .container_gap(Size::Large)
    .child(
      v_flex()
        .items_center()
        .gap(Size::Large.em(1.0))
        .child(
          div()
            .size(rems(icon_box))
            .rounded(Size::Large.container_radius())
            .bg(theme.state.selected)
            .flex()
            .items_center()
            .justify_center()
            .child(
              Icon::new(IconName::Warning)
                .size(rems(icon_box * 0.5))
                .text_color(theme.warning),
            ),
        )
        .child(
          div()
            .text_size(rems(layout.lyric * 1.05))
            .font_semibold()
            .child(i18n::t("lyrics.failed")),
        ),
    )
    .child(
      div()
        .max_w(rems(hint_width))
        .text_center()
        .text_size(rems(hint_size))
        .line_height(rems(hint_size * 1.4))
        .text_color(theme.muted_foreground)
        .child(i18n::t("lyrics.failed_hint")),
    )
    // The provider's own message stays visible but subordinate: it explains a
    // failure instead of leaving the user with a bare "no lyrics".
    .child(
      div()
        .max_w(rems(hint_width))
        .line_clamp(3)
        .text_center()
        .text_size(Size::Small.text_size())
        .line_height(Size::Small.em(1.35))
        .text_color(theme.muted_foreground.opacity(0.7))
        .child(message.to_owned()),
    )
    .into_any_element()
}

fn empty_lyrics(cx: &App, layout: PlayerLayout) -> AnyElement {
  let theme = cx.theme();
  let icon_box = (layout.lyric * 2.0).clamp(2.5, 5.5);
  let hint_size = (layout.lyric * 0.65).max(Size::Small.text_size().0);
  let hint_width = (layout.content_width * 0.3).clamp(16.0, 40.0);
  v_flex()
    .size_full()
    .items_center()
    .justify_center()
    .container_gap(Size::Large)
    .child(
      v_flex()
        .items_center()
        .gap(Size::Large.em(1.0))
        .child(
          div()
            .size(rems(icon_box))
            .rounded(Size::Large.container_radius())
            .bg(theme.state.selected)
            .flex()
            .items_center()
            .justify_center()
            .child(
              Icon::new(IconName::TextQuote)
                .size(rems(icon_box * 0.5))
                .text_color(theme.muted_foreground),
            ),
        )
        .child(
          div()
            .text_size(rems(layout.lyric * 1.05))
            .font_semibold()
            .child(i18n::t("lyrics.empty")),
        ),
    )
    .child(
      div()
        .max_w(rems(hint_width))
        .text_center()
        .text_size(rems(hint_size))
        .line_height(rems(hint_size * 1.4))
        .text_color(theme.muted_foreground)
        .child(i18n::t("lyrics.empty_hint")),
    )
    .into_any_element()
}

#[cfg(test)]
mod tests {
  use super::player_layout;

  #[test]
  fn cover_and_lyrics_grow_with_the_window() {
    let small = player_layout(40.0, 30.0);
    let large = player_layout(80.0, 50.0);
    assert!(large.cover > small.cover);
    assert!(large.lyric > small.lyric);
  }

  #[test]
  fn switches_to_the_stacked_layout_when_narrow() {
    assert!(!player_layout(30.0, 30.0).wide);
    assert!(player_layout(70.0, 40.0).wide);
  }

  #[test]
  fn cover_never_exceeds_the_available_height() {
    let layout = player_layout(60.0, 24.0);
    assert!(layout.cover <= layout.content_height);
    assert!(layout.cover <= layout.content_width);
  }
}
