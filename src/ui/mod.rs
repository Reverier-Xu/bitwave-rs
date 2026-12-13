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
//!    video stage mounts a same-sized deferred [`Stack`] that layers the
//!    pointer-activity catcher, the Player / Library / Playlist / Settings page
//!    surfaces, and the transport. The transport owns a bottom drawer whose
//!    page stack holds the queue today and player settings later; the drawer
//!    raises the transport until it meets the title bar. Each stage layer is
//!    its own deferred draw, ordered page < drawer < transport, so a scroll
//!    layer inside the page can never paint above the drawer that covers it.
//!    The title bar spans the full window on the highest layer.
//!
//! The native layer sits above the base layer but below the overlay layer.
//! Consequently, anything that must be visible while video is playing has to
//! be mounted with [`chrome`]; a plain base-layer sibling would be covered by
//! the video.

mod art;
mod chrome;
mod drawer;
mod empty_state;
mod gradient;
mod heading;
mod library_page;
mod menus;
mod music_progress;
mod player;
mod playlist_dialog;
mod playlist_page;
mod queue_page;
mod scan_banner;
mod settings_page;
mod sidebar;
mod stack;
mod track_picker;
mod track_row;
mod volume;

use std::{path::PathBuf, rc::Rc};

pub use art::generated_cover;
pub use chrome::{ChromeVisibility, HoverSource, title_bar};
pub use drawer::drawer_header;
pub use empty_state::{EmptyStateProps, empty_state};
pub use gradient::{GradientEdge, gradient};
pub use heading::{album_count, list_heading, track_count};
pub use library_page::{LibraryPageProps, LibraryView, library_page};
pub use menus::{PlaylistTarget, TrackMenuActions, TrackMenuProps, playlist_menu, track_menu};
pub use music_progress::{MusicProgress, progress_rail};
pub use player::{PlayerPageProps, player_page};
pub use playlist_dialog::{confirm_dialog, playlist_dialog};
pub use playlist_page::{PlaylistPage, PlaylistPageProps, playlist_page};
pub use queue_page::{QueuePageProps, queue_page};
pub use scan_banner::scan_banner;
pub use settings_page::{
  PlayerSetting, PlayerSettingsEvent, PlayerSettingsProps, PlayerSettingsState,
  PlayerSettingsValues, settings_page, sync_player_settings,
};
pub use sidebar::{
  NowPlaying, Page, SidebarAction, SidebarActionHandler, SidebarPlaylist, SidebarProps,
  WIDTH_REM as SIDEBAR_WIDTH_REM, sidebar,
};
pub use stack::Stack;
pub use track_picker::{TrackPickerProps, track_picker};
pub use track_row::{TrackListProps, track_list};
pub use volume::{VolumeControlProps, volume_control};
use woocraft::{
  Size,
  gpui::{App, Deferred, IntoElement, Window, deferred},
};

/// A UI action that needs the window and application context.
pub type WindowAction = Rc<dyn Fn(&mut Window, &mut App)>;

/// The page the bottom drawer currently shows.
///
/// The queue is the first page; player settings will stack beside it without a
/// new overlay or a second animation channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawerPage {
  Queue,
  Settings,
}

/// Starts a queue at a given position.
pub type PlayAction = Rc<dyn Fn(Vec<PathBuf>, usize, &mut Window, &mut App)>;

/// Activates a track row at `index` in the list's paths.
///
/// Library and playlist rows start that list through [`PlayAction`]; the queue
/// page uses the same row and menu machinery but jumps within the existing
/// queue instead of replacing it.
pub type TrackActivateAction = Rc<dyn Fn(Rc<Vec<PathBuf>>, usize, &mut Window, &mut App)>;

/// Adapts a [`PlayAction`] to the shared row activation contract, for the
/// library and playlist lists.
pub fn play_activate(play: &PlayAction) -> TrackActivateAction {
  let play = play.clone();
  Rc::new(move |paths, index, window, cx| play((*paths).clone(), index, window, cx))
}

/// Replaces the queue with a shuffled order and starts it.
pub type ShuffleAction = Rc<dyn Fn(Vec<PathBuf>, &mut Window, &mut App)>;

/// Picks the library collection to show.
pub type LibraryViewAction = Rc<dyn Fn(LibraryView, &mut Window, &mut App)>;

/// Opens an album by key, or closes the open one with `None`.
pub type AlbumOpenAction = Rc<dyn Fn(Option<String>, &mut Window, &mut App)>;

/// Removes one catalog track from a playlist.
pub type TrackRemoveAction = Rc<dyn Fn(u64, &mut Window, &mut App)>;

/// Inserts a set of queue paths right after the current entry.
pub type PlayNextAction = Rc<dyn Fn(Vec<PathBuf>, &mut Window, &mut App)>;

/// Appends a set of queue paths to the end of the queue.
pub type EnqueueAction = Rc<dyn Fn(Vec<PathBuf>, &mut Window, &mut App)>;

/// Adds catalog track ids to an existing playlist.
pub type PlaylistAddAction = Rc<dyn Fn(u64, Vec<u64>, &mut Window, &mut App)>;

/// Creates a playlist seeded with catalog track ids.
pub type PlaylistCreateAction = Rc<dyn Fn(Vec<u64>, &mut Window, &mut App)>;

/// Toggles one track in a picker selection.
pub type PickerToggleAction = Rc<dyn Fn(u64, &mut Window, &mut App)>;

/// Removes one entry from the play queue by position, not by catalog id: a
/// queue may repeat the same path.
pub type QueueRemoveAction = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// Selects an audio or subtitle track, or turns it off with `None`.
pub type TrackSelectAction = Rc<dyn Fn(Option<i64>, &mut Window, &mut App)>;

/// Selects every filtered track in a picker, or clears the selection.
pub type PickerSelectAction = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// Asks the library to decode artwork for the given cover keys.
pub type CoverRequestAction = Rc<dyn Fn(Vec<String>, &mut App)>;

/// Height of the waveform rail: the one definition used by the transport, its
/// auto-hidden state, and the bars the progress bar draws on it.
pub const RAIL_PX: f32 = 2.0;
/// How far a chrome wash fades out past the chrome it belongs to.
pub const CHROME_FADE_REM: f32 = 2.0;

// The stage is one deferred band, ordered structurally: page, then drawer,
// then transport, then the title bar. It deliberately sits below Woocraft
// popovers (priority 1), so context menus and dropdowns open above the
// transport instead of underneath it.
pub const LAYER_STAGE: usize = 0;
pub const LAYER_NOTIFICATIONS: usize = 3;

/// Title bar height, shared by chrome layers and pages that need to clear it.
pub fn title_bar_height() -> f32 {
  Size::Medium.container_height().0
}

/// Music progress height (labels + waveform), shared by pages that need to
/// clear the transport.
pub fn transport_height() -> f32 {
  Size::Medium.container_height().0 * 2.0
}

/// Height of the transport and the gradient fade above it. Scrolling pages
/// append this much blank space *inside* their scroll content, so the final
/// row can be scrolled clear of the occluding control layer.
pub fn page_bottom_inset() -> f32 {
  transport_height() + CHROME_FADE_REM
}

/// Top safe area for a page rendered over the player stage: below the title
/// bar plus one wide gutter.
pub fn page_top_inset() -> f32 {
  title_bar_height() + Size::Large.container_gap().0 * 2.0
}

/// A duration as `m:ss`, or `h:mm:ss` once it reaches an hour.
pub fn format_duration(seconds: f64) -> String {
  if !seconds.is_finite() || seconds <= 0.0 {
    return "0:00".to_owned();
  }
  let total = seconds.round() as u64;
  let hours = total / 3600;
  let minutes = (total % 3600) / 60;
  let seconds = total % 60;
  if hours > 0 {
    format!("{hours}:{minutes:02}:{seconds:02}")
  } else {
    format!("{minutes}:{seconds:02}")
  }
}

/// Moves window chrome onto gpui's deferred overlay layer.
pub fn chrome(child: impl IntoElement) -> Deferred {
  deferred(child)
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
  fn durations_read_as_a_clock() {
    assert_eq!(super::format_duration(0.0), "0:00");
    assert_eq!(super::format_duration(-4.0), "0:00");
    assert_eq!(super::format_duration(65.4), "1:05");
    assert_eq!(super::format_duration(3600.0), "1:00:00");
    assert_eq!(super::format_duration(3723.0), "1:02:03");
  }

  #[test]
  fn ease_out_expo_is_pinned_at_both_ends() {
    assert_eq!(ease_out_expo(0.0), 0.0);
    assert_eq!(ease_out_expo(1.0), 1.0);
    assert_eq!(ease_out_expo(2.0), 1.0);
    assert!(ease_out_expo(0.5) > 0.96);
  }
}
