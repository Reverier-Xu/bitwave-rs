//! Theme ownership: follow the system appearance.

use woocraft::{
  Theme,
  gpui::{App, Window},
};

/// Applies the system's current light/dark appearance.
pub fn apply_system(cx: &mut App) {
  Theme::set_mode(cx.window_appearance().into(), cx);
}

/// Applies a window's current appearance after the system changed it.
pub fn apply_window_appearance(window: &Window, cx: &mut App) {
  Theme::set_mode(window.appearance().into(), cx);
}
