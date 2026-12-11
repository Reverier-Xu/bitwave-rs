//! Application-owned assets, searched after Woocraft's built-in assets.

use rust_embed::RustEmbed;

/// Embedded SVG icons and other application resources.
#[derive(RustEmbed)]
#[folder = "assets"]
#[include = "icons/**/*.svg"]
pub struct Assets;
