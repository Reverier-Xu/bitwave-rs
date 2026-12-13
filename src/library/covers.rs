//! Catalog-backed artwork.
//!
//! The scanner reads a cover while it already has the container open and the
//! store writes the encoded image into the cache directory, remembering only
//! the file name. The library decodes that file on the background executor
//! into this bounded cache, so pages never reopen media files to draw an album
//! card and the catalog itself stays small.

use std::{
  collections::{HashMap, HashSet, VecDeque},
  rc::Rc,
  sync::Arc,
};

use woocraft::gpui::RenderImage;

/// The decoded artwork of one cover key, or the memory that it has none.
pub type CoverImage = Option<Arc<RenderImage>>;

/// How many decoded covers stay in memory. Only covers the pages ask for are
/// decoded, and every visible card asks again each frame, so the least
/// recently used entry is by construction off-screen: evicting it cannot make
/// a visible card flip back to its placeholder.
const MAX_COVERS: usize = 192;

/// Longest edge of a decoded cover. Cards are never larger than about 14rem.
pub(crate) const COVER_EDGE: u32 = 384;

/// A frame-stable view of the cache for lazy list renderers.
#[derive(Clone, Default)]
pub struct CoverMap(Rc<HashMap<String, CoverImage>>);

impl CoverMap {
  /// The artwork cached under `key`, if it has been decoded already.
  pub fn get(&self, key: &str) -> CoverImage {
    self.0.get(key).cloned().flatten()
  }
}

/// Decoded artwork keyed by catalog cover key, plus the decodes in flight.
#[derive(Default)]
pub(crate) struct CoverCache {
  entries: HashMap<String, CoverImage>,
  pending: HashSet<String>,
  /// Most-recently-requested order. Every visible key is touched on request.
  order: VecDeque<String>,
}

impl CoverCache {
  /// A shared snapshot of every finished decode, for lazy list rendering.
  pub fn snapshot(&self) -> CoverMap {
    CoverMap(Rc::new(self.entries.clone()))
  }

  /// Claims a background decode for `key`. Returns `false` when the cover is
  /// cached or already being decoded.
  pub fn begin(&mut self, key: &str) -> bool {
    if self.entries.contains_key(key) {
      self.touch(key);
      return false;
    }
    if self.pending.contains(key) {
      return false;
    }
    while self.entries.len() + self.pending.len() >= MAX_COVERS {
      let Some(oldest) = self.order.pop_front() else {
        return false;
      };
      self.entries.remove(&oldest);
    }
    self.pending.insert(key.to_owned());
    true
  }

  fn touch(&mut self, key: &str) {
    if let Some(position) = self.order.iter().position(|existing| existing == key) {
      self.order.remove(position);
    }
    self.order.push_back(key.to_owned());
  }

  /// Installs a finished decode. `None` records that the key has no readable
  /// artwork, so the pages keep their placeholder without retrying forever.
  pub fn finish(&mut self, key: String, image: CoverImage) {
    self.pending.remove(&key);
    if self.entries.contains_key(&key) {
      return;
    }
    self.entries.insert(key.clone(), image);
    self.touch(&key);
  }

  /// Drops only the keys known to have no artwork. Called after a scan or
  /// import so covers found later can be decoded; keys that already show a
  /// cover stay untouched, so nothing flashes back to its placeholder.
  pub fn clear_missing(&mut self) {
    self.entries.retain(|_, image| image.is_some());
  }
}

#[cfg(test)]
mod tests {
  use super::CoverCache;

  #[test]
  fn failed_decodes_are_not_retried() {
    let mut cache = CoverCache::default();
    assert!(cache.begin("album"));
    cache.finish("album".to_owned(), None);
    assert!(!cache.begin("album"));
    assert!(cache.snapshot().get("album").is_none());
  }
}
