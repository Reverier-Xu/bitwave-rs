//! Embedded metadata provider.
//!
//! Many tagged files carry lyrics as a metadata tag (`LYRICS` in Vorbis
//! comments, `USLT` in ID3, `©lyr` in MP4). Symphonia normalizes those into
//! [`StandardTag::Lyrics`]; the raw-key fallbacks keep less common taggers
//! working too.

use std::{fs::File, path::Path};

use anyhow::Result;
use symphonia::core::{
  formats::{FormatOptions, probe::Hint},
  io::MediaSourceStream,
  meta::{MetadataOptions, RawValue, StandardTag},
};

use crate::lyrics::{
  Lyrics, LyricsRequest,
  registry::{LyricsProvider, ProviderFuture},
};

pub struct EmbeddedLyricsProvider;

impl LyricsProvider for EmbeddedLyricsProvider {
  fn name(&self) -> &'static str {
    "Embedded"
  }

  fn priority(&self) -> i32 {
    80
  }

  fn accepts(&self, request: &LyricsRequest) -> bool {
    // Keep this synchronous check free of filesystem I/O: the fetch itself
    // returns `None` when the file or tag is absent.
    !request.path.as_os_str().is_empty()
  }

  fn fetch<'a>(&'a self, request: &'a LyricsRequest) -> ProviderFuture<'a> {
    let path = request.path.clone();
    Box::pin(async move {
      let body = smol::unblock(move || read_embedded(&path)).await?;
      Ok(body.and_then(|body| Lyrics::parse(&body, None, self.name())))
    })
  }
}

fn read_embedded(path: &Path) -> Result<Option<String>> {
  let file = File::open(path)?;
  let source = MediaSourceStream::new(Box::new(file), Default::default());
  let mut hint = Hint::new();
  if let Some(extension) = path.extension().and_then(|extension| extension.to_str()) {
    hint.with_extension(extension);
  }
  let mut format = symphonia::default::get_probe().probe(
    &hint,
    source,
    FormatOptions::default(),
    MetadataOptions::default(),
  )?;
  let mut metadata = format.metadata();
  let Some(revision) = metadata.skip_to_latest() else {
    return Ok(None);
  };

  for tag in revision.media.tags.iter().chain(
    revision
      .per_track
      .iter()
      .flat_map(|track| track.metadata.tags.iter()),
  ) {
    if let Some(StandardTag::Lyrics(text)) = &tag.std {
      let text = text.trim();
      if !text.is_empty() {
        return Ok(Some(text.to_owned()));
      }
    }
    let key = tag.raw.key.to_ascii_uppercase();
    if matches!(
      key.as_str(),
      "LYRICS" | "UNSYNCEDLYRICS" | "UNSYNCED LYRICS" | "USLT" | "LYRIC" | "©LYR"
    ) {
      let text = match &tag.raw.value {
        RawValue::String(text) => text.to_string(),
        RawValue::StringList(lines) => lines.join("\n"),
        _ => continue,
      };
      let text = text.trim();
      if !text.is_empty() {
        return Ok(Some(text.to_owned()));
      }
    }
  }
  Ok(None)
}
