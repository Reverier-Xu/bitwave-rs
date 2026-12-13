//! Deterministic artwork for entries without a readable cover.
//!
//! A library with untagged files should still read as a catalogue rather than
//! a wall of identical placeholders. The tile is derived from the album or
//! playlist name, so it is stable across launches and visually distinct per
//! entry.

use woocraft::{
  ActiveTheme, Icon, IconName, StyledExt as _,
  gpui::{AnyElement, App, IntoElement, ParentElement as _, Styled as _, div, hsla, rems},
};

/// Builds a square tile with a tinted glow and either the entry's initial or
/// an icon.
pub fn generated_cover(cx: &App, seed: &str, size: f32, icon: Option<IconName>) -> AnyElement {
  let theme = cx.theme();
  let dark = theme.background.l < 0.5;
  let hue = seed_hue(seed);
  let base_l = if dark { 0.28 } else { 0.82 };
  let base = hsla(hue, 0.34, base_l, 1.0);
  let glow = hsla(
    (hue + 0.10).fract(),
    0.40,
    if dark { base_l + 0.14 } else { base_l - 0.10 },
    0.62,
  );
  let haze = hsla(0.0, 0.0, if dark { 1.0 } else { 0.1 }, 0.07);
  let ink = hsla(0.0, 0.0, if dark { 0.98 } else { 0.14 }, 0.55);

  let mut tile = div()
    .size_full()
    .relative()
    .overflow_hidden()
    .bg(base)
    .child(
      div()
        .absolute()
        .size(rems(size * 0.9))
        .top(rems(-size * 0.3))
        .right(rems(-size * 0.25))
        .rounded(rems(size * 0.45))
        .bg(glow),
    )
    .child(
      div()
        .absolute()
        .size(rems(size * 0.7))
        .bottom(rems(-size * 0.35))
        .left(rems(-size * 0.15))
        .rounded(rems(size * 0.35))
        .bg(haze),
    );

  tile = if let Some(icon) = icon {
    tile.child(
      div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(Icon::new(icon).size(rems(size * 0.26)).text_color(ink)),
    )
  } else {
    let initial = seed
      .trim()
      .chars()
      .next()
      .map(|character| character.to_uppercase().collect::<String>())
      .unwrap_or_default();
    tile.child(
      div()
        .absolute()
        .left(rems(size * 0.08))
        .bottom(rems(size * 0.02))
        .text_size(rems(size * 0.30))
        .line_height(rems(size * 0.34))
        .font_semibold()
        .text_color(ink)
        .child(initial),
    )
  };
  tile.into_any_element()
}

/// Stable hue in `0..1` from the entry name.
fn seed_hue(seed: &str) -> f32 {
  let mut hash: u32 = 2_166_136_261;
  for byte in seed.as_bytes() {
    hash ^= u32::from(*byte);
    hash = hash.wrapping_mul(16_777_619);
  }
  (hash % 360) as f32 / 360.0
}
