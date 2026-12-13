//! Filesystem discovery and lightweight metadata probing.
//!
//! The scanner walks a root once, reuses the catalog record for files whose
//! size and modification time did not change, and probes only new or changed
//! files. Probing uses Symphonia's container/meta readers without decoding
//! audio, so a scan of a large library stays I/O-bound instead of CPU-bound.

use std::{
  fs,
  path::{Path, PathBuf},
  time::UNIX_EPOCH,
};

use anyhow::{Context as _, Result};
use symphonia::core::meta::StandardTag;

use super::store::{ScannedTrack, Store};
use crate::{
  media,
  probe::{self, Container},
};

/// What the background scan reports while it runs.
#[derive(Clone, Debug)]
pub enum ScanEvent {
  Progress {
    root: PathBuf,
    visited: usize,
    total: usize,
    indexed: usize,
  },
  Finished {
    root: PathBuf,
    indexed: usize,
    removed: usize,
    errors: usize,
    /// The scan indexed every directory it saw, so stale rows may be pruned.
    complete: bool,
  },
}

/// Scans `root` recursively, writing catalog batches as it goes.
pub fn scan_root(
  store: std::sync::Arc<Store>, root: PathBuf, events: async_channel::Sender<ScanEvent>,
) {
  let (files, complete) = match collect_media_files(&root) {
    Ok(files) => files,
    Err(error) => {
      tracing::warn!(%error, root = %root.display(), "failed to walk media root");
      let _ = events.send_blocking(ScanEvent::Finished {
        root,
        indexed: 0,
        removed: 0,
        errors: 1,
        complete: false,
      });
      return;
    }
  };

  let generation = generation();
  let mut existing = match store.track_records_under(&root) {
    Ok(records) => records,
    Err(error) => {
      tracing::warn!(%error, root = %root.display(), "failed to read existing tracks");
      Default::default()
    }
  };
  // Unchanged files keep their tags, but an older catalog may predate cover
  // indexing. Probe only the artwork those records are missing.
  let existing_keys: Vec<String> = existing
    .values()
    .map(|record| super::cover_key(record.album.as_deref(), Path::new(&record.path)))
    .collect();
  let mut covers_present = store.cover_keys_present(&existing_keys).unwrap_or_default();

  let total = files.len();
  let mut indexed = 0;
  let mut errors = 0;
  let mut batch = Vec::with_capacity(BATCH_SIZE);

  for (index, path) in files.into_iter().enumerate() {
    let visited = index + 1;
    let key = path.to_string_lossy().into_owned();
    let changed = match existing.get(&key) {
      Some(record) => !matches_disk(record, &path),
      None => true,
    };

    let scanned = if changed {
      match scan_file(&path) {
        Ok(track) => {
          // Later files of the same release can share this artwork; do not
          // probe them for a cover again in this pass.
          if let Some(cover) = &track.cover
            && !cover.is_empty()
          {
            covers_present.insert(super::cover_key(
              track.album.as_deref(),
              Path::new(&track.path),
            ));
          }
          track
        }
        Err(error) => {
          tracing::debug!(%error, path = %path.display(), "skipping unreadable media file");
          errors += 1;
          continue;
        }
      }
    } else {
      let Some(record) = existing.remove(&key) else {
        continue;
      };
      let cover_key = super::cover_key(record.album.as_deref(), Path::new(&record.path));
      let cover = if covers_present.contains(&cover_key) {
        None
      } else {
        let cover = extract_cover(Path::new(&record.path));
        if cover.is_some() {
          covers_present.insert(cover_key);
        }
        cover
      };
      ScannedTrack {
        path: record.path,
        title: record.title,
        artist: record.artist,
        album: record.album,
        duration_secs: record.duration_secs,
        format: record.format,
        size: record.size,
        modified_secs: record.modified_secs,
        cover,
      }
    };

    batch.push(scanned);
    if batch.len() >= BATCH_SIZE {
      match store.upsert_tracks(&batch, generation) {
        Ok(ids) => indexed += ids.len(),
        Err(error) => {
          tracing::warn!(%error, "failed to write a track batch");
          errors += batch.len();
        }
      }
      batch.clear();
      let _ = events.send_blocking(ScanEvent::Progress {
        root: root.clone(),
        visited,
        total,
        indexed,
      });
    }
  }

  if !batch.is_empty() {
    match store.upsert_tracks(&batch, generation) {
      Ok(ids) => indexed += ids.len(),
      Err(error) => {
        tracing::warn!(%error, "failed to write the final track batch");
        errors += batch.len();
      }
    }
  }

  let removed = if complete {
    match store.prune_root(&root, generation) {
      Ok(removed) => removed,
      Err(error) => {
        tracing::warn!(%error, root = %root.display(), "failed to prune removed tracks");
        0
      }
    }
  } else {
    0
  };

  let _ = events.send_blocking(ScanEvent::Finished {
    root,
    indexed,
    removed,
    errors,
    complete,
  });
}

/// Probes one media file without decoding it. Files that Symphonia cannot
/// parse are still indexed with a filename title and no duration: a scanner
/// should catalogue what is on disk, not silently hide it.
pub fn scan_file(path: &Path) -> Result<ScannedTrack> {
  let metadata = fs::metadata(path)
    .with_context(|| format!("failed to read metadata for {}", path.display()))?;
  let modified_secs = metadata
    .modified()
    .ok()
    .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
    .map(|duration| duration.as_secs() as i64)
    .unwrap_or(0);
  let fallback_title = path
    .file_stem()
    .and_then(|stem| stem.to_str())
    .unwrap_or("Unknown title")
    .to_owned();
  let format = path
    .extension()
    .and_then(|extension| extension.to_str())
    .map(|extension| extension.to_ascii_lowercase());

  let (probe, cover) = probe_media(path);
  Ok(ScannedTrack {
    path: path.to_string_lossy().into_owned(),
    title: probe.title.unwrap_or(fallback_title),
    artist: probe.artist,
    album: probe.album,
    duration_secs: probe.duration_secs,
    format,
    size: metadata.len(),
    modified_secs,
    cover,
  })
}

#[derive(Default)]
struct ProbedMetadata {
  title: Option<String>,
  artist: Option<String>,
  album: Option<String>,
  duration_secs: Option<f64>,
}

/// Probes one file for tags and artwork.
///
/// The container is opened once: its metadata gives the tags and, from the
/// same revision, the embedded front cover. A container without embedded
/// artwork falls back to the album folder's sidecar image.
fn probe_media(path: &Path) -> (ProbedMetadata, Option<Vec<u8>>) {
  let Ok(mut container) = Container::open(path) else {
    return (ProbedMetadata::default(), sidecar_cover(path));
  };
  let probe = container.probe();
  let mut metadata = ProbedMetadata::default();
  for tag in &probe.tags {
    match &tag.std {
      Some(StandardTag::TrackTitle(value)) => {
        metadata.title = media::non_empty(Some(value));
      }
      Some(StandardTag::Artist(value)) => {
        metadata.artist = media::non_empty(Some(value));
      }
      Some(StandardTag::Album(value)) => {
        metadata.album = media::non_empty(Some(value));
      }
      _ => {}
    }
  }
  metadata.duration_secs = probe.duration.map(|duration| duration.as_secs_f64());
  let cover = container.cover().or_else(|| sidecar_cover(path));
  (metadata, cover)
}

/// Reads the artwork for `path` without re-probing tags. Embedded artwork wins
/// over a folder image.
pub(crate) fn extract_cover(path: &Path) -> Option<Vec<u8>> {
  let embedded = Container::open(path)
    .ok()
    .and_then(|mut container| container.cover());
  embedded.or_else(|| sidecar_cover(path))
}

/// Recognized front-cover stems, in preference order. Compared after
/// normalization to lowercase alphanumerics, so `AlbumArt`, `album_art`, and
/// `ALBUM-ART` all match the same entry.
const FRONT_COVER_STEMS: &[&str] = &[
  "cover",
  "folder",
  "front",
  "albumart",
  "coverart",
  "albumartwork",
  "artwork",
  "album",
  "coverfront",
  "thumb",
  "thumbnail",
  "disc",
  "cd",
  "poster",
  "art",
];
const SIDECAR_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp", "bmp", "gif", "tif", "tiff"];
/// Covers larger than this are treated as unrelated artwork.
const MAX_COVER_BYTES: u64 = 8 * 1024 * 1024;
/// How many parent folders are checked for a shared cover. One level covers
/// the common `Artist/Album/CD1` layout without reaching an unrelated folder.
const PARENT_COVER_DEPTH: usize = 1;

/// Finds album artwork next to the media file.
///
/// The file's own folder wins; a parent folder is checked once so a
/// multi-disc release can share one cover. Only front-cover names are
/// accepted, which keeps a `back.jpg` or a booklet scan from becoming the
/// card image.
fn sidecar_cover(path: &Path) -> Option<Vec<u8>> {
  let mut directory = path.parent()?;
  for _ in 0..=PARENT_COVER_DEPTH {
    if let Some(bytes) = sidecar_in(directory) {
      return Some(bytes);
    }
    let Some(parent) = directory.parent() else {
      break;
    };
    directory = parent;
  }
  None
}

fn sidecar_in(directory: &Path) -> Option<Vec<u8>> {
  let directory_stem = directory
    .file_name()
    .and_then(|name| name.to_str())
    .map(normalize_stem)
    .unwrap_or_default();
  let mut candidates: Vec<(usize, usize, PathBuf)> = Vec::new();
  for entry in fs::read_dir(directory).ok()?.flatten() {
    let candidate = entry.path();
    let Some(extension) = candidate
      .extension()
      .and_then(|extension| extension.to_str())
    else {
      continue;
    };
    let Some(extension_rank) = SIDECAR_EXTENSIONS
      .iter()
      .position(|known| extension.eq_ignore_ascii_case(known))
    else {
      continue;
    };
    let Some(stem) = candidate.file_stem().and_then(|stem| stem.to_str()) else {
      continue;
    };
    let stem = normalize_stem(stem);
    let rank = FRONT_COVER_STEMS
      .iter()
      .position(|known| *known == stem)
      .or_else(|| {
        (!directory_stem.is_empty() && stem == directory_stem).then_some(FRONT_COVER_STEMS.len())
      });
    let Some(rank) = rank else {
      continue;
    };
    candidates.push((rank, extension_rank, candidate));
  }
  candidates.sort_by_key(|(rank, extension_rank, _)| (*rank, *extension_rank));
  candidates
    .into_iter()
    .find_map(|(_, _, candidate)| read_cover_file(&candidate))
}

fn read_cover_file(path: &Path) -> Option<Vec<u8>> {
  let metadata = fs::metadata(path).ok()?;
  if !metadata.is_file() || metadata.len() == 0 || metadata.len() > MAX_COVER_BYTES {
    return None;
  }
  fs::read(path).ok().filter(|bytes| !bytes.is_empty())
}

fn normalize_stem(stem: &str) -> String {
  stem
    .chars()
    .flat_map(|character| character.to_lowercase())
    .filter(|character| character.is_alphanumeric())
    .collect()
}

fn matches_disk(record: &super::store::TrackRecord, path: &Path) -> bool {
  let Ok(metadata) = fs::metadata(path) else {
    return false;
  };
  let modified_secs = metadata
    .modified()
    .ok()
    .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
    .map(|duration| duration.as_secs() as i64)
    .unwrap_or(0);
  record.size == metadata.len() && record.modified_secs == modified_secs
}

/// Walks `root` without following directory symlinks. The boolean reports
/// whether every directory was read; a partial walk must not prune rows that
/// live under an unreadable directory.
fn collect_media_files(root: &Path) -> Result<(Vec<PathBuf>, bool)> {
  let mut files = Vec::new();
  let mut complete = true;
  let mut stack = vec![root.to_path_buf()];
  while let Some(directory) = stack.pop() {
    let entries = match fs::read_dir(&directory) {
      Ok(entries) => entries,
      Err(error) => {
        tracing::warn!(%error, directory = %directory.display(), "failed to read media directory");
        complete = false;
        continue;
      }
    };
    for entry in entries {
      let Ok(entry) = entry else {
        complete = false;
        continue;
      };
      let path = entry.path();
      let Ok(file_type) = entry.file_type() else {
        complete = false;
        continue;
      };
      if file_type.is_dir() {
        stack.push(path);
      } else if file_type.is_file()
        && probe::is_media_file(&path)
        && let Ok(canonical) = fs::canonicalize(&path)
      {
        files.push(canonical);
      }
    }
  }
  files.sort();
  files.dedup();
  Ok((files, complete))
}

/// Resolves a user-picked folder to the form stored in the catalog.
pub fn canonicalize_root(path: &Path) -> Result<PathBuf> {
  fs::canonicalize(path).with_context(|| format!("failed to resolve {}", path.display()))
}

pub(crate) fn generation() -> u64 {
  std::time::SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .map(|duration| duration.as_nanos() as u64)
    .unwrap_or_else(|_| 1)
}

const BATCH_SIZE: usize = 32;

#[cfg(test)]
mod tests {
  use std::{
    io::Write,
    path::PathBuf,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
  };

  use super::{ScanEvent, scan_root};
  use crate::library::store::Store;

  struct TempDir(PathBuf);

  impl TempDir {
    fn new(name: &str) -> Self {
      let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
      let path = std::env::temp_dir().join(format!(
        "bitwave-scanner-{name}-{}-{unique}",
        std::process::id()
      ));
      std::fs::create_dir_all(&path).unwrap();
      Self(path)
    }
  }

  impl Drop for TempDir {
    fn drop(&mut self) {
      let _ = std::fs::remove_dir_all(&self.0);
    }
  }

  fn write_sine_wav(path: &std::path::Path) {
    let sample_rate = 8_000u32;
    let samples = sample_rate;
    let data_len = samples * 2;
    let mut file = std::fs::File::create(path).unwrap();
    file.write_all(b"RIFF").unwrap();
    file.write_all(&(36 + data_len).to_le_bytes()).unwrap();
    file.write_all(b"WAVEfmt ").unwrap();
    file.write_all(&16u32.to_le_bytes()).unwrap();
    file.write_all(&1u16.to_le_bytes()).unwrap();
    file.write_all(&1u16.to_le_bytes()).unwrap();
    file.write_all(&sample_rate.to_le_bytes()).unwrap();
    file.write_all(&(sample_rate * 2).to_le_bytes()).unwrap();
    file.write_all(&2u16.to_le_bytes()).unwrap();
    file.write_all(&16u16.to_le_bytes()).unwrap();
    file.write_all(b"data").unwrap();
    file.write_all(&data_len.to_le_bytes()).unwrap();
    for index in 0..samples {
      let phase = index as f32 / sample_rate as f32 * std::f32::consts::TAU * 440.0;
      let sample = (phase.sin() * 0.5 * i16::MAX as f32) as i16;
      file.write_all(&sample.to_le_bytes()).unwrap();
    }
  }

  #[test]
  fn scan_root_indexes_a_wav_and_reports_progress() {
    let dir = TempDir::new("scan");
    let media = dir.0.join("media");
    std::fs::create_dir_all(&media).unwrap();
    write_sine_wav(&media.join("tone.wav"));

    let db_dir = TempDir::new("db");
    let store = Arc::new(Store::open(&db_dir.0.join("library.redb")).unwrap());
    let (tx, rx) = async_channel::unbounded();
    scan_root(store.clone(), media.clone(), tx);

    let mut finished = None;
    while let Ok(event) = rx.try_recv() {
      if let ScanEvent::Finished {
        indexed, removed, ..
      } = event
      {
        finished = Some((indexed, removed));
      }
    }
    assert_eq!(finished, Some((1, 0)));

    let snapshot = store.snapshot().unwrap();
    assert_eq!(snapshot.tracks.len(), 1);
    assert_eq!(snapshot.tracks[0].title, "tone");
    assert_eq!(snapshot.tracks[0].duration_secs, Some(1.0));
  }

  #[test]
  fn scan_file_indexes_a_folder_cover() {
    let dir = TempDir::new("cover");
    let audio = dir.0.join("tone.wav");
    write_sine_wav(&audio);
    std::fs::write(dir.0.join("Cover.PNG"), [9, 8, 7]).unwrap();

    let track = super::scan_file(&audio).unwrap();
    assert_eq!(track.cover, Some(vec![9, 8, 7]));
  }

  #[test]
  fn scan_file_finds_a_shared_parent_cover() {
    let dir = TempDir::new("parent-cover");
    let album = dir.0.join("Album");
    let disc = album.join("CD1");
    std::fs::create_dir_all(&disc).unwrap();
    let audio = disc.join("tone.wav");
    write_sine_wav(&audio);
    // A multi-disc layout keeps one cover at the release root.
    std::fs::write(album.join("Album_Art.JPG"), [4, 5, 6]).unwrap();

    let track = super::scan_file(&audio).unwrap();
    assert_eq!(track.cover, Some(vec![4, 5, 6]));
  }
}
