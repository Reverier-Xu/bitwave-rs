//! LRC parsing.
//!
//! The parser is deliberately independent of where the text came from. Local
//! files, embedded metadata, and network providers all feed the same
//! [`Lyrics::parse`] entry point, which keeps timing and translation handling
//! consistent across providers.

use std::collections::HashMap;

/// One timed (or plain) lyric line.
#[derive(Clone, Debug, PartialEq)]
pub struct LyricLine {
  /// Start time in seconds. Plain lyrics use `0.0` for every line.
  pub time: f64,
  pub text: String,
  /// Optional translated line at the same timestamp.
  pub translation: Option<String>,
}

/// Parsed lyrics and the provider that supplied them.
#[derive(Clone, Debug)]
pub struct Lyrics {
  lines: Vec<LyricLine>,
  synced: bool,
  source: String,
}

impl Lyrics {
  /// Parses an LRC document and optionally merges a translated LRC document.
  ///
  /// A document with no timestamps is kept as plain text. A document with at
  /// least one timestamp is sorted by time and used for the active-line
  /// display.
  pub fn parse(body: &str, translation: Option<&str>, source: impl Into<String>) -> Option<Self> {
    let body = normalize(body);
    let (mut lines, offset_ms, has_timestamp) = parse_timed(&body);
    lines.sort_by(|left, right| left.time.total_cmp(&right.time));

    let plain = if lines.is_empty() {
      parse_plain(&body)
    } else {
      Vec::new()
    };
    let mut lines = if lines.is_empty() { plain } else { lines };
    if lines.is_empty() {
      return None;
    }

    // Merge against the unshifted timestamps, then apply the offset to the
    // lyrics and their translations together.
    if let Some(translation) = translation {
      merge_translation(&mut lines, &normalize(translation));
    }
    let offset = offset_ms.unwrap_or(0) as f64 / 1000.0;
    for line in &mut lines {
      line.time = (line.time - offset).max(0.0);
    }

    Some(Self {
      lines,
      synced: has_timestamp,
      source: source.into(),
    })
  }

  /// Builds plain, unsynced lyrics. Useful for tests and for providers that
  /// only have a text block.
  pub fn plain(lines: impl IntoIterator<Item = String>, source: impl Into<String>) -> Option<Self> {
    let lines = lines
      .into_iter()
      .map(|text| LyricLine {
        time: 0.0,
        text,
        translation: None,
      })
      .collect::<Vec<_>>();
    (!lines.is_empty()).then(|| Self {
      lines,
      synced: false,
      source: source.into(),
    })
  }

  pub fn lines(&self) -> &[LyricLine] {
    &self.lines
  }

  pub fn is_synced(&self) -> bool {
    self.synced
  }

  /// Human-readable source, supplied by the provider rather than resolved by
  /// a central match.
  pub fn source(&self) -> &str {
    &self.source
  }

  /// The latest line whose timestamp is at or before `position`.
  ///
  /// Returns `None` before the first line of a synced document and for plain
  /// lyrics.
  pub fn active_index(&self, position: f64) -> Option<usize> {
    if !self.synced || self.lines.is_empty() {
      return None;
    }
    if self.lines[0].time > position + 0.05 {
      return None;
    }
    let index = self
      .lines
      .partition_point(|line| line.time <= position + 0.05)
      .saturating_sub(1);
    (index < self.lines.len()).then_some(index)
  }
}

fn normalize(body: &str) -> String {
  body.trim_start_matches('\u{feff}').replace("\r\n", "\n")
}

/// Parses time tags and metadata. `has_timestamp` distinguishes a genuinely
/// timed document from a plain one even when every line starts at zero.
fn parse_timed(body: &str) -> (Vec<LyricLine>, Option<i64>, bool) {
  let mut lines = Vec::new();
  let mut offset = None;
  let mut has_timestamp = false;
  for raw in body.lines() {
    let (times, tags, rest) = split_line(raw);
    if let Some(value) = parse_offset(&tags) {
      offset = Some(value);
    }
    if times.is_empty() {
      continue;
    }
    has_timestamp = true;
    let text = clean_text(&rest);
    if text.is_empty() {
      continue;
    }
    for time in times {
      lines.push(LyricLine {
        time,
        text: text.clone(),
        translation: None,
      });
    }
  }
  (lines, offset, has_timestamp)
}

fn parse_plain(body: &str) -> Vec<LyricLine> {
  body
    .lines()
    .filter_map(|raw| {
      let (_, _, rest) = split_line(raw);
      let text = clean_text(&rest);
      (!text.is_empty()).then_some(LyricLine {
        time: 0.0,
        text,
        translation: None,
      })
    })
    .collect()
}

/// Splits all leading `[...]` tags from a line into parsed timestamps and the
/// remaining metadata tags.
fn split_line(raw: &str) -> (Vec<f64>, Vec<String>, String) {
  let mut times = Vec::new();
  let mut tags = Vec::new();
  let mut rest = raw;
  loop {
    let trimmed = rest.trim_start();
    let Some(after_open) = trimmed.strip_prefix('[') else {
      return (times, tags, trimmed.to_owned());
    };
    let Some(close) = after_open.find(']') else {
      return (times, tags, trimmed.to_owned());
    };
    let tag = &after_open[..close];
    if let Some(time) = parse_timestamp(tag) {
      times.push(time);
    } else {
      tags.push(tag.to_owned());
    }
    rest = &after_open[close + 1..];
  }
}

fn parse_offset(tags: &[String]) -> Option<i64> {
  tags.iter().find_map(|tag| {
    let (key, value) = tag.split_once(':')?;
    key
      .eq_ignore_ascii_case("offset")
      .then(|| value.trim().parse().ok())
      .flatten()
  })
}

fn parse_timestamp(tag: &str) -> Option<f64> {
  let (minutes, seconds) = tag.split_once(':')?;
  let minutes: f64 = minutes.trim().parse().ok()?;
  let (seconds, fraction) = match seconds.split_once(['.', ':']) {
    Some((seconds, fraction)) => (seconds, fraction),
    None => (seconds, ""),
  };
  let seconds: f64 = seconds.trim().parse().ok()?;
  let fraction = if fraction.is_empty() {
    0.0
  } else {
    let digits = fraction.trim();
    let value: f64 = digits.parse().ok()?;
    value / 10f64.powi(digits.len() as i32)
  };
  Some(minutes * 60.0 + seconds + fraction)
}

fn clean_text(text: &str) -> String {
  // Enhanced LRC can contain per-character word timings; keep the words but
  // drop the inline timing tags.
  let mut result = String::with_capacity(text.len());
  let mut index = 0;
  while index < text.len() {
    let Some(ch) = text[index..].chars().next() else {
      break;
    };
    if ch == '<' {
      let rest = &text[index + 1..];
      if let Some(close) = rest.find('>') {
        let inside = &rest[..close];
        if inside.contains(':')
          && inside
            .chars()
            .all(|c| c.is_ascii_digit() || c == ':' || c == '.')
        {
          index += 1 + close + 1;
          continue;
        }
      }
    }
    result.push(ch);
    index += ch.len_utf8();
  }
  result.trim().to_owned()
}

fn merge_translation(lines: &mut [LyricLine], translation: &str) {
  let mut by_time: HashMap<u64, String> = HashMap::new();
  for raw in translation.lines() {
    let (times, _, rest) = split_line(raw);
    let text = clean_text(&rest);
    if text.is_empty() {
      continue;
    }
    for time in times {
      by_time.insert((time * 1000.0).round() as u64, text.clone());
    }
  }
  if by_time.is_empty() {
    return;
  }
  for line in lines {
    if let Some(translation) = by_time.get(&((line.time * 1000.0).round() as u64)) {
      line.translation = Some(translation.clone());
    }
  }
}

#[cfg(test)]
mod tests {
  use super::Lyrics;

  #[test]
  fn parses_multiple_timestamps_and_merges_translation() {
    let body = "[ti:Demo]\n[offset:100]\n[00:01.00][00:03.50]Hello\n[00:02.25]World";
    let translation = "[00:01.00]你好\n[00:03.50]你好\n[00:02.25]世界";
    let lyrics = Lyrics::parse(body, Some(translation), "Local").expect("lyrics");
    assert_eq!(lyrics.source(), "Local");
    assert!(lyrics.is_synced());
    assert_eq!(lyrics.lines().len(), 3);
    assert_eq!(lyrics.lines()[0].time, 0.9);
    assert_eq!(lyrics.lines()[0].text, "Hello");
    assert_eq!(lyrics.lines()[0].translation.as_deref(), Some("你好"));
    assert_eq!(lyrics.lines()[1].time, 2.15);
    assert_eq!(lyrics.lines()[1].translation.as_deref(), Some("世界"));
    assert_eq!(lyrics.active_index(1.0), Some(0));
    assert_eq!(lyrics.active_index(2.0), Some(0));
    assert_eq!(lyrics.active_index(2.2), Some(1));
    assert_eq!(lyrics.active_index(0.1), None);
  }

  #[test]
  fn keeps_unsynced_text_as_plain_lyrics() {
    let lyrics = Lyrics::parse("First line\nSecond line", None, "Embedded").expect("lyrics");
    assert!(!lyrics.is_synced());
    assert_eq!(lyrics.lines().len(), 2);
    assert_eq!(lyrics.active_index(20.0), None);
  }

  #[test]
  fn strips_enhanced_word_timings() {
    let lyrics = Lyrics::parse(
      "[00:01.00]<00:01.00>Hello <00:01.20>world",
      None,
      "Embedded",
    )
    .expect("lyrics");
    assert_eq!(lyrics.lines()[0].text, "Hello world");
  }
}
