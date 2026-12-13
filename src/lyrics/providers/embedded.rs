//! Embedded metadata provider.
//!
//! Many tagged files carry lyrics as a metadata tag (`LYRICS` in Vorbis
//! comments, `USLT` in ID3, `©lyr` in MP4). Symphonia normalizes those into
//! [`StandardTag::Lyrics`]; the raw-key fallbacks keep less common taggers
//! working too.

use std::path::Path;

use anyhow::Result;
use symphonia::core::meta::{RawValue, StandardTag};

use crate::{
  lyrics::{
    Lyrics, LyricsRequest,
    registry::{LyricsProvider, ProviderFuture},
  },
  probe::Container,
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
  let mut container = Container::open(path)?;
  let probe = container.probe();

  for tag in &probe.tags {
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
