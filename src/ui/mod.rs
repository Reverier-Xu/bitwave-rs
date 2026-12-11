//! Shared UI construction.
//!
//! The window is a full-width title bar over a horizontal row: a collapsible
//! navigation sidebar beside a player column that owns the stage and transport.
//! Three visual layers stack bottom to top:
//!
//! 1. **Base** — the root view: the sidebar and the player stage with its
//!    `PlayerView`, with the window background painted over the stage while the
//!    mpv surface is idle.
//! 2. **Native** — the mpv composition surface inside the player stage.
//! 3. **Overlay** — every piece of chrome, painted through [`chrome`]. The
//!    video stage mounts a same-sized [`video_overlay`] whose [`Stack`] layers
//!    the Player / Library / Playlist / Settings page surfaces and the
//!    transport. The title bar spans the full window and uses priority 1
//!    deferred drawing, so it always paints above the sidebar and the video
//!    overlay.
//!
//! The native layer sits above the base layer but below the overlay layer.
//! Consequently, anything that must be visible while video is playing has to
//! be mounted with [`chrome`]; a plain base-layer sibling would be covered by
//! the video.

mod chrome;
mod gradient;
mod music_progress;
mod player;
mod sidebar;
mod stack;

pub use chrome::title_bar;
pub use gradient::{GradientEdge, gradient};
pub use music_progress::{MusicProgress, progress_rail};
pub(crate) use player::lyric_scroll_target;
pub use player::{PlayerPageProps, player_page};
pub use sidebar::{
  NowPlaying, Page, SidebarAction, SidebarActionHandler, SidebarPlaylist, SidebarProps,
  WIDTH_REM as SIDEBAR_WIDTH_REM, sidebar,
};
pub use stack::Stack;
use woocraft::gpui::{Deferred, IntoElement, ParentElement as _, Styled as _, deferred, div};

/// Title bar height, shared by chrome layers and pages that need to clear it.
pub const TITLEBAR_HEIGHT_REM: f32 = 2.5;
/// Music progress height (labels + waveform), shared by pages that need to
/// clear the transport.
pub const BOTTOM_CHROME_HEIGHT_REM: f32 = 5.0;

/// Moves window chrome onto gpui's deferred overlay layer.
pub fn chrome(child: impl IntoElement) -> Deferred {
  deferred(child)
}

/// Covers the mpv buffer with a same-sized deferred overlay.
pub fn video_overlay(content: impl IntoElement) -> Deferred {
  chrome(div().absolute().top_0().left_0().size_full().child(content))
}

/// Exponential ease-out: quick departure, long settle.
///
/// This is the CSS `ease-out-expo` curve, `1 - 2^(-10t)`, with the end point
/// pinned so the final frame lands exactly on the target.
pub(crate) fn ease_out_expo(progress: f32) -> f32 {
  if progress >= 1.0 {
    1.0
  } else {
    1.0 - 2f32.powf(-10.0 * progress.clamp(0.0, 1.0))
  }
}

#[cfg(test)]
mod tests {
  use super::ease_out_expo;

  #[test]
  fn ease_out_expo_is_pinned_at_both_ends() {
    assert_eq!(ease_out_expo(0.0), 0.0);
    assert_eq!(ease_out_expo(1.0), 1.0);
    assert_eq!(ease_out_expo(2.0), 1.0);
    assert!(ease_out_expo(0.5) > 0.96);
  }
}
