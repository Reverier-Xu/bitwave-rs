//! Eased background gradients for video chrome.
//!
//! gpui's built-in linear gradient only interpolates between two stops
//! linearly. These backdrops sample a cubic ease-out curve per pixel row
//! instead, so the wash leaves the themed background quickly and settles
//! smoothly towards transparent.

use woocraft::gpui::{
  BorderStyle, Bounds, Corners, Edges, Hsla, IntoElement, PaintQuad, Pixels, Styled as _, Window,
  canvas, point, px, size, transparent_black,
};

/// The edge the gradient is anchored to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradientEdge {
  /// Strongest at the top, fading towards the bottom.
  Top,
  /// Strongest at the bottom, fading towards the top.
  Bottom,
}

const STRENGTH: f32 = 0.8;

/// Cubic ease-out (`1 - (1 - t)^3`).
fn ease_out_cubic(t: f32) -> f32 {
  let inverse = 1.0 - t;
  1.0 - inverse * inverse * inverse
}

/// Paints `color` from 80% opacity at `edge` to zero at the opposite edge.
pub fn gradient(edge: GradientEdge, color: Hsla) -> impl IntoElement {
  canvas(
    |_, _, _| {},
    move |bounds, _, window, _| paint_gradient(bounds, edge, color, window),
  )
  .size_full()
}

fn paint_gradient(bounds: Bounds<Pixels>, edge: GradientEdge, color: Hsla, window: &mut Window) {
  let height: f32 = bounds.size.height.into();
  if height <= 0.0 {
    return;
  }

  // One band per logical pixel row: fewer bands than rows repeats colours and
  // more bands overlap the same row, both of which read as stripes once the
  // 8-bit alpha is quantized.
  let rows = (height * window.scale_factor()).ceil().max(1.0) as usize;
  let band_height = height / rows as f32;
  for index in 0..rows {
    // `t` is the distance from the transparent edge: 0 at the weak edge and 1
    // at the anchored edge. Sampling the row centre keeps the first and last
    // rows off the exact endpoints.
    let position = (index as f32 + 0.5) / rows as f32;
    let t = match edge {
      GradientEdge::Top => 1.0 - position,
      GradientEdge::Bottom => position,
    };
    let alpha = STRENGTH * ease_out_cubic(t);
    let top = bounds.origin.y + px(index as f32 * band_height);
    window.paint_quad(PaintQuad {
      bounds: Bounds::new(
        point(bounds.origin.x, top),
        size(bounds.size.width, px(band_height)),
      ),
      corner_radii: Corners::default(),
      background: color.opacity(alpha).into(),
      border_widths: Edges::all(px(0.0)),
      border_color: transparent_black(),
      border_style: BorderStyle::default(),
    });
  }
}

#[cfg(test)]
mod tests {
  use super::ease_out_cubic;

  #[test]
  fn cubic_ease_out_is_pinned_and_monotonic() {
    assert_eq!(ease_out_cubic(0.0), 0.0);
    assert_eq!(ease_out_cubic(1.0), 1.0);
    assert!((ease_out_cubic(0.5) - 0.875).abs() < f32::EPSILON);
    assert!(ease_out_cubic(0.25) < ease_out_cubic(0.75));
  }
}
