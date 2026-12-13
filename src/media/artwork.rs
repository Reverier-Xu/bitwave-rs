//! Embedded artwork decoding.
//!
//! The image crate decodes the formats this build enables — JPEG and PNG — and
//! this module is the one place that also knows the pixel layout gpui expects,
//! so a cover can be handed to an `img` element as a [`RenderImage`].

use std::sync::Arc;

use woocraft::gpui::RenderImage;

/// Decodes encoded artwork bytes into a gpui image.
pub fn decode(bytes: &[u8]) -> Option<Arc<RenderImage>> {
  decode_scaled(bytes, u32::MAX)
}

/// Decodes artwork, fitting it inside a `max_edge` square first.
///
/// Album cards never show more than a few hundred pixels, so capping the
/// decoded size keeps a large library cache to a few hundred megabytes instead
/// of several gigabytes. The aspect ratio is preserved.
pub fn decode_scaled(bytes: &[u8], max_edge: u32) -> Option<Arc<RenderImage>> {
  let image = image::load_from_memory(bytes).ok()?;
  let image = if max_edge > 0 && (image.width() > max_edge || image.height() > max_edge) {
    image.resize(max_edge, max_edge, image::imageops::FilterType::Triangle)
  } else {
    image
  };
  let mut rgba = image.to_rgba8();
  // `RenderImage` stores pixels in BGRA order, while the image crate hands
  // back RGBA. Swap red and blue before handing the frame to gpui; otherwise
  // every embedded cover renders with its red and blue channels exchanged.
  for pixel in rgba.pixels_mut() {
    pixel.0.swap(0, 2);
  }
  Some(Arc::new(RenderImage::new([image::Frame::new(rgba)])))
}
