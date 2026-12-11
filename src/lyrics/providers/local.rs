//! Sidecar `.lrc` file provider.
//!
//! The file lives next to the media file and shares its stem. Files are read on
//! a blocking thread pool and decoded as UTF-8, UTF-16, or GB18030 in that
//! order, which covers the encodings most Chinese LRC files use.

use std::{fs, path::Path};

use anyhow::Result;
use encoding_rs::GB18030;

use crate::lyrics::{
  Lyrics, LyricsRequest,
  registry::{LyricsProvider, ProviderFuture},
};

pub struct LocalLyricsProvider;

impl LyricsProvider for LocalLyricsProvider {
  fn name(&self) -> &'static str {
    "LRC"
  }

  fn priority(&self) -> i32 {
    100
  }

  fn accepts(&self, request: &LyricsRequest) -> bool {
    // Keep this synchronous check free of filesystem I/O: the fetch itself
    // returns `None` when the file or tag is absent.
    !request.path.as_os_str().is_empty()
  }

  fn fetch<'a>(&'a self, request: &'a LyricsRequest) -> ProviderFuture<'a> {
    let path = request.path.clone();
    Box::pin(async move {
      let contents = smol::unblock(move || read_sidecar(&path)).await?;
      Ok(contents.and_then(|body| Lyrics::parse(&body, None, self.name())))
    })
  }
}

/// Finds and reads a case-insensitive `.lrc` sibling.
fn read_sidecar(media: &Path) -> Result<Option<String>> {
  let Some(directory) = media.parent() else {
    return Ok(None);
  };
  let Some(stem) = media.file_stem().and_then(|stem| stem.to_str()) else {
    return Ok(None);
  };

  let direct = media.with_extension("lrc");
  if direct.is_file() {
    return decode_file(&direct);
  }

  let entries = match fs::read_dir(directory) {
    Ok(entries) => entries,
    Err(_) => return Ok(None),
  };
  for entry in entries.flatten() {
    let path = entry.path();
    let Some(extension) = path.extension().and_then(|extension| extension.to_str()) else {
      continue;
    };
    if extension.eq_ignore_ascii_case("lrc")
      && path
        .file_stem()
        .and_then(|candidate| candidate.to_str())
        .is_some_and(|candidate| candidate == stem)
    {
      return decode_file(&path);
    }
  }
  Ok(None)
}

fn decode_file(path: &Path) -> Result<Option<String>> {
  let bytes = match fs::read(path) {
    Ok(bytes) => bytes,
    Err(_) => return Ok(None),
  };
  if bytes.is_empty() {
    return Ok(None);
  }
  let text = decode(&bytes);
  Ok((!text.trim().is_empty()).then_some(text))
}

fn decode(bytes: &[u8]) -> String {
  if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
    return String::from_utf8_lossy(rest).into_owned();
  }
  if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
    return decode_utf16(rest, true);
  }
  if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
    return decode_utf16(rest, false);
  }
  match std::str::from_utf8(bytes) {
    Ok(text) => text.to_owned(),
    Err(_) => GB18030.decode(bytes).0.into_owned(),
  }
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> String {
  let units = bytes
    .chunks(2)
    .filter_map(|pair| {
      let [first, second] = pair else {
        return None;
      };
      Some(if little_endian {
        u16::from_le_bytes([*first, *second])
      } else {
        u16::from_be_bytes([*first, *second])
      })
    })
    .collect::<Vec<_>>();
  String::from_utf16_lossy(&units)
}

#[cfg(test)]
mod tests {
  use std::time::{SystemTime, UNIX_EPOCH};

  use super::*;

  #[test]
  fn finds_a_sidecar_with_any_extension_case() {
    let directory = std::env::temp_dir().join(format!(
      "bitwave-lrc-{}-{}",
      std::process::id(),
      SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos()
    ));
    fs::create_dir_all(&directory).expect("dir");
    let media = directory.join("Song.flac");
    fs::write(&media, b"not audio").expect("media");
    fs::write(directory.join("Song.LRC"), "[00:01.00]你好\n").expect("lrc");

    let body = read_sidecar(&media).expect("read").expect("lrc");
    assert!(body.contains("你好"));
    let _ = fs::remove_dir_all(&directory);
  }
}
