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
use symphonia::core::{
  formats::{FormatOptions, TrackType, probe::Hint},
  io::MediaSourceStream,
  meta::{MetadataOptions, StandardTag},
};

use super::store::{ScannedTrack, Store};

/// Extensions the catalog considers playable. They mirror the file picker so
/// the only difference between opening a file and scanning it is persistence.
pub const MEDIA_EXTENSIONS: &[&str] = &[
  "mp3", "flac", "wav", "ogg", "oga", "opus", "m4a", "aac", "alac", "ape", "mka", "mp4", "mkv",
  "webm", "mov", "avi",
];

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
        Ok(track) => track,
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
      ScannedTrack {
        path: record.path,
        title: record.title,
        artist: record.artist,
        album: record.album,
        duration_secs: record.duration_secs,
        format: record.format,
        size: record.size,
        modified_secs: record.modified_secs,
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

  let probe = probe_metadata(path).unwrap_or_default();
  Ok(ScannedTrack {
    path: path.to_string_lossy().into_owned(),
    title: probe.title.unwrap_or(fallback_title),
    artist: probe.artist,
    album: probe.album,
    duration_secs: probe.duration_secs,
    format,
    size: metadata.len(),
    modified_secs,
  })
}

#[derive(Default)]
struct ProbedMetadata {
  title: Option<String>,
  artist: Option<String>,
  album: Option<String>,
  duration_secs: Option<f64>,
}

fn probe_metadata(path: &Path) -> Option<ProbedMetadata> {
  let file = fs::File::open(path).ok()?;
  let source = MediaSourceStream::new(Box::new(file), Default::default());
  let mut hint = Hint::new();
  if let Some(extension) = path.extension().and_then(|extension| extension.to_str()) {
    hint.with_extension(extension);
  }
  let mut format = symphonia::default::get_probe()
    .probe(
      &hint,
      source,
      FormatOptions::default(),
      MetadataOptions::default(),
    )
    .ok()?;

  let mut metadata = ProbedMetadata::default();
  if let Some(revision) = format.metadata().skip_to_latest() {
    for tag in &revision.media.tags {
      match &tag.std {
        Some(StandardTag::TrackTitle(value)) => {
          metadata.title = non_empty(value);
        }
        Some(StandardTag::Artist(value)) => {
          metadata.artist = non_empty(value);
        }
        Some(StandardTag::Album(value)) => {
          metadata.album = non_empty(value);
        }
        _ => {}
      }
    }
  }

  let track = format
    .default_track(TrackType::Audio)
    .or_else(|| format.default_track(TrackType::Video));
  if let Some(track) = track
    && let (Some(time_base), Some(duration)) = (track.time_base, track.duration)
    && let Some(duration) = time_base.calc_duration(duration)
  {
    let seconds = duration.as_secs_f64();
    if seconds.is_finite() && seconds > 0.0 {
      metadata.duration_secs = Some(seconds);
    }
  }

  Some(metadata)
}

fn non_empty(value: &str) -> Option<String> {
  let value = value.trim();
  if value.is_empty() {
    None
  } else {
    Some(value.to_owned())
  }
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
        && is_media_file(&path)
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

pub fn is_media_file(path: &Path) -> bool {
  path
    .extension()
    .and_then(|extension| extension.to_str())
    .is_some_and(|extension| {
      MEDIA_EXTENSIONS
        .iter()
        .any(|candidate| extension.eq_ignore_ascii_case(candidate))
    })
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
}
