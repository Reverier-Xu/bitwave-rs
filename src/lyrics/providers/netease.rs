//! NetEase Cloud Music provider.
//!
//! Searches the public web API by title and artist, then fetches the selected
//! song's LRC and translated LRC. All request work runs inside `smol::unblock`
//! so the UI executor only ever awaits the result.

use std::time::Duration;

use anyhow::{Context as _, Result};
use serde_json::Value;

use crate::lyrics::{
  Lyrics, LyricsRequest,
  registry::{LyricsProvider, ProviderFuture},
};

const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";

pub struct NeteaseLyricsProvider {
  agent: ureq::Agent,
}

impl Default for NeteaseLyricsProvider {
  fn default() -> Self {
    Self::new()
  }
}

impl NeteaseLyricsProvider {
  pub fn new() -> Self {
    let config = ureq::Agent::config_builder()
      .timeout_global(Some(Duration::from_secs(10)))
      .build();
    Self {
      agent: config.into(),
    }
  }
}

impl LyricsProvider for NeteaseLyricsProvider {
  fn name(&self) -> &'static str {
    "NetEase"
  }

  fn priority(&self) -> i32 {
    10
  }

  fn accepts(&self, request: &LyricsRequest) -> bool {
    request
      .title
      .as_deref()
      .is_some_and(|title| !title.trim().is_empty())
  }

  fn fetch<'a>(&'a self, request: &'a LyricsRequest) -> ProviderFuture<'a> {
    let search = SearchRequest {
      title: request
        .title
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_owned(),
      artist: request
        .artist
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_owned(),
    };
    let agent = self.agent.clone();
    Box::pin(async move {
      let body = smol::unblock(move || fetch_blocking(&agent, &search)).await?;
      Ok(body.and_then(|body| Lyrics::parse(&body.lyric, body.translation.as_deref(), "NetEase")))
    })
  }
}

struct SearchRequest {
  title: String,
  artist: String,
}

struct RemoteLyrics {
  lyric: String,
  translation: Option<String>,
}

fn fetch_blocking(agent: &ureq::Agent, search: &SearchRequest) -> Result<Option<RemoteLyrics>> {
  let query = if search.artist.is_empty() {
    search.title.clone()
  } else {
    format!("{} {}", search.title, search.artist)
  };
  let url = format!(
    "https://music.163.com/api/search/get/web?s={}&type=1&offset=0&total=true&limit=10",
    urlencoding::encode(&query)
  );
  let search_body: Value = agent
    .get(&url)
    .header("User-Agent", USER_AGENT)
    .header("Referer", "https://music.163.com/")
    .call()
    .context("NetEase search request failed")?
    .body_mut()
    .read_json()
    .context("NetEase search returned invalid JSON")?;

  let Some(songs) = search_body
    .pointer("/result/songs")
    .and_then(Value::as_array)
  else {
    return Ok(None);
  };
  let Some(song) = songs
    .iter()
    .max_by_key(|song| score(song, &search.title, &search.artist))
  else {
    return Ok(None);
  };
  let Some(id) = song.get("id").and_then(Value::as_i64) else {
    return Ok(None);
  };

  let url = format!("https://music.163.com/api/song/lyric?id={id}&lv=-1&kv=-1&tv=-1");
  let lyric_body: Value = agent
    .get(&url)
    .header("User-Agent", USER_AGENT)
    .header("Referer", "https://music.163.com/")
    .call()
    .context("NetEase lyric request failed")?
    .body_mut()
    .read_json()
    .context("NetEase lyric response was invalid JSON")?;

  if lyric_body
    .get("nolyric")
    .and_then(Value::as_bool)
    .unwrap_or(false)
    || lyric_body
      .get("uncollected")
      .and_then(Value::as_bool)
      .unwrap_or(false)
  {
    return Ok(None);
  }

  let lyric = lyric_body
    .pointer("/lrc/lyric")
    .and_then(Value::as_str)
    .unwrap_or_default()
    .trim();
  if lyric.is_empty() {
    return Ok(None);
  }
  let translation = lyric_body
    .pointer("/tlyric/lyric")
    .and_then(Value::as_str)
    .map(str::trim)
    .filter(|translation| !translation.is_empty())
    .map(str::to_owned);

  Ok(Some(RemoteLyrics {
    lyric: lyric.to_owned(),
    translation,
  }))
}

fn score(song: &Value, title: &str, artist: &str) -> i32 {
  let mut score = 0;
  let name = song.get("name").and_then(Value::as_str).unwrap_or_default();
  let title = title.to_lowercase();
  let name = name.to_lowercase();
  if !title.is_empty() {
    if name == title {
      score += 8;
    } else if name.contains(&title) || title.contains(&name) {
      score += 4;
    }
  }
  if !artist.is_empty() {
    let song_artist = song
      .get("artists")
      .and_then(Value::as_array)
      .into_iter()
      .flatten()
      .filter_map(|artist| artist.get("name").and_then(Value::as_str))
      .collect::<Vec<_>>()
      .join(" ");
    let song_artist = song_artist.to_lowercase();
    let artist = artist.to_lowercase();
    if song_artist == artist {
      score += 4;
    } else if song_artist.contains(&artist) || artist.contains(&song_artist) {
      score += 2;
    }
  }
  score
}

#[cfg(test)]
mod tests {
  use serde_json::json;

  use super::score;

  #[test]
  fn exact_title_and_artist_score_highest() {
    let exact = json!({"name": "Song", "artists": [{"name": "Artist"}]});
    let cover = json!({"name": "Song (Cover)", "artists": [{"name": "Other"}]});
    assert!(score(&exact, "Song", "Artist") > score(&cover, "Song", "Artist"));
  }
}
