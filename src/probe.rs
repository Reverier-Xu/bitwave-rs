//! Single source of truth for media files.
//!
//! Everything that has to know which extensions are playable, or how to open a
//! container and read its tags, duration, and cover bytes, goes through this
//! module: the library scanner, the embedded lyrics provider, the playback
//! analysis, and the platform file picker.

use std::{fs::File, path::Path, time::Duration};

use anyhow::{Context as _, Result};
use symphonia::core::{
  formats::{Attachment, FileAttachment, FormatOptions, FormatReader, TrackType, probe::Hint},
  io::MediaSourceStream,
  meta::{MetadataOptions, StandardVisualKey, Tag},
};

/// Extensions the player considers playable. The file picker uses the same
/// list, so the only difference between opening a file and scanning it is
/// persistence.
pub const MEDIA_EXTENSIONS: &[&str] = &[
  "mp3", "flac", "wav", "ogg", "oga", "opus", "m4a", "aac", "alac", "ape", "mka", "mp4", "mkv",
  "webm", "mov", "avi",
];

/// Whether `path` carries a playable extension.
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

/// An opened media container. The format reader stays owned here so a decoder
/// can keep pulling packets after [`Container::probe`] read the metadata.
pub struct Container {
  format: Box<dyn FormatReader>,
}

impl Container {
  pub fn open(path: &Path) -> Result<Self> {
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let source = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(extension) = path.extension().and_then(|extension| extension.to_str()) {
      hint.with_extension(extension);
    }
    let format = symphonia::default::get_probe()
      .probe(
        &hint,
        source,
        FormatOptions::default(),
        MetadataOptions::default(),
      )
      .with_context(|| format!("failed to probe {}", path.display()))?;
    Ok(Self { format })
  }

  pub fn format(&mut self) -> &mut Box<dyn FormatReader> {
    &mut self.format
  }

  /// Reads the newest metadata revision once and copies the tags into owned
  /// values: Symphonia lends them from the format reader, so nothing may
  /// outlive the borrow of the metadata handle.
  pub fn probe(&mut self) -> Probe {
    let format = self.format();
    let mut probe = Probe::default();
    if let Some(revision) = format.metadata().skip_to_latest() {
      probe.tags = revision.media.tags.clone();
      for track in &revision.per_track {
        probe.tags.extend(track.metadata.tags.iter().cloned());
      }
    }
    let track = format
      .default_track(TrackType::Audio)
      .or_else(|| format.default_track(TrackType::Video));
    if let Some(track) = track
      && let (Some(time_base), Some(duration)) = (track.time_base, track.duration)
      && let Some(time) = time_base.calc_duration(duration)
    {
      let seconds = time.as_secs_f64();
      if seconds.is_finite() && seconds > 0.0 {
        probe.duration = Some(Duration::from_secs_f64(seconds));
      }
    }
    probe
  }

  /// The front cover of the newest metadata revision, as bytes still encoded in
  /// their declared media type.
  ///
  /// Unlike [`Container::probe`] this is worth calling again after the packet
  /// walk: some containers only publish artwork in a tag at the end of the
  /// file, which a reader that has just opened it has not seen yet.
  pub fn cover(&mut self) -> Option<Vec<u8>> {
    let embedded = {
      let format = self.format();
      let mut metadata = format.metadata();
      metadata.skip_to_latest().and_then(|revision| {
        revision
          .media
          .visuals
          .iter()
          .find(|visual| visual.usage == Some(StandardVisualKey::FrontCover))
          .or_else(|| revision.media.visuals.first())
          .map(|visual| visual.data.to_vec())
      })
    };
    embedded.or_else(|| attachment_cover(self.format().attachments()))
  }
}

/// Cover artwork stored as a container attachment, as Matroska/WebM do.
///
/// Attachments named like a cover win over an arbitrary image; only files that
/// look like images are considered.
fn attachment_cover(attachments: &[Attachment]) -> Option<Vec<u8>> {
  let mut best: Option<(u8, &FileAttachment)> = None;
  for attachment in attachments {
    let Attachment::File(file) = attachment else {
      continue;
    };
    if !is_image_attachment(file) {
      continue;
    }
    let name = file.name.to_lowercase();
    let rank = if name.contains("cover") || name.contains("front") {
      0
    } else {
      1
    };
    if best.is_none_or(|(best_rank, _)| rank < best_rank) {
      best = Some((rank, file));
    }
  }
  best.map(|(_, file)| file.data.to_vec())
}

fn is_image_attachment(file: &FileAttachment) -> bool {
  if file
    .media_type
    .as_deref()
    .is_some_and(|media_type| media_type.to_lowercase().starts_with("image/"))
  {
    return true;
  }
  let name = file.name.to_lowercase();
  ["jpg", "jpeg", "png", "webp", "bmp", "gif", "tif", "tiff"]
    .iter()
    .any(|extension| name.ends_with(&format!(".{extension}")))
}

/// What one pass over a container's metadata found.
#[derive(Debug, Default)]
pub struct Probe {
  /// Media-level tags followed by per-track tags, in container order.
  pub tags: Vec<Tag>,
  /// Total duration of the default audio track, falling back to video.
  pub duration: Option<Duration>,
}
