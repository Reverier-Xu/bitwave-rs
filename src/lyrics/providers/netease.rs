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

/// Candidates requested from the search endpoint; the best-scoring one wins.
const SEARCH_LIMIT: usize = 10;

/// Score for a title that matches the request exactly.
const SCORE_TITLE_EXACT: i32 = 8;
/// Score for a title that contains the requested one, or vice versa.
const SCORE_TITLE_PARTIAL: i32 = 4;
/// Score for an artist line that matches the request exactly.
const SCORE_ARTIST_EXACT: i32 = 4;
/// Score for an artist line that contains the requested one, or vice versa.
const SCORE_ARTIST_PARTIAL: i32 = 2;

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
    let source = self.name();
    Box::pin(async move {
      let body = smol::unblock(move || fetch_blocking(&agent, &search)).await?;
      Ok(body.and_then(|body| Lyrics::parse(&body.lyric, body.translation.as_deref(), source)))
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
  let songs = search_songs(agent, &query)?;
  // A zero score means neither the title nor the artist matched anything, so
  // the maximum search would hand back an arbitrary candidate; treat the
  // search as a miss and let the registry fall through to other providers.
  let Some((song, _)) = songs
    .iter()
    .map(|song| (song, score(song, &search.title, &search.artist)))
    .max_by_key(|(_, score)| *score)
    .filter(|(_, score)| *score > 0)
  else {
    return Ok(None);
  };
  let Some(id) = song.get("id").and_then(Value::as_i64) else {
    return Ok(None);
  };

  let url = format!("https://music.163.com/api/song/lyric?os=pc&id={id}&lv=-1&kv=-1&tv=-1");
  let lyric_body: Value = agent
    .get(&url)
    .header("User-Agent", USER_AGENT)
    .header("Referer", "https://music.163.com/")
    .call()
    .context("NetEase lyric request failed")?
    .body_mut()
    .read_json()
    .context("NetEase lyric response was invalid JSON")?;

  let code = lyric_body
    .get("code")
    .and_then(Value::as_i64)
    .unwrap_or(200);
  if code != 200 {
    anyhow::bail!("NetEase lyric request returned code {code}");
  }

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

/// Queries the search API, preferring the modern cloud-search endpoint and
/// falling back to the legacy one. The old `/api/search/get/web` endpoint now
/// answers 405 ("too frequent") for ordinary clients, so it is not used.
fn search_songs(agent: &ureq::Agent, query: &str) -> Result<Vec<Value>> {
  let encoded = urlencoding::encode(query);
  let endpoints = [
    format!(
      "https://music.163.com/api/cloudsearch/pc?s={encoded}&type=1&offset=0&limit={SEARCH_LIMIT}"
    ),
    format!(
      "https://music.163.com/api/search/get?s={encoded}&type=1&offset=0&total=true&limit={SEARCH_LIMIT}"
    ),
  ];
  let mut last_error = None;
  for url in endpoints {
    let body = agent
      .get(&url)
      .header("User-Agent", USER_AGENT)
      .header("Referer", "https://music.163.com/")
      .call();
    let body = match body {
      Ok(response) => response,
      Err(error) => {
        last_error = Some(anyhow::anyhow!("{error}"));
        continue;
      }
    };
    let search_body: Value = match body.into_body().read_json() {
      Ok(body) => body,
      Err(error) => {
        last_error = Some(anyhow::anyhow!("{error}"));
        continue;
      }
    };
    if let Some(songs) = search_body
      .pointer("/result/songs")
      .and_then(Value::as_array)
    {
      return Ok(songs.clone());
    }
    // An error body (anti-bot throttling answers HTTP 200 with a code) is a
    // failure, not an empty result: try the other endpoint and report an error
    // if both refuse.
    let code = search_body
      .get("code")
      .and_then(Value::as_i64)
      .unwrap_or(200);
    if code != 200 {
      last_error = Some(anyhow::anyhow!("NetEase search returned code {code}"));
      continue;
    }
    return Ok(Vec::new());
  }
  Err(last_error.unwrap_or_else(|| anyhow::anyhow!("no search endpoint answered")))
}

/// Artist names and aliases from either search flavour. Cloud search returns
/// `ar`, the legacy endpoint `artists`; aliases carry the localized artist
/// name that the tags usually hold.
fn song_artists(song: &Value) -> String {
  let artists = song
    .get("ar")
    .or_else(|| song.get("artists"))
    .and_then(Value::as_array);
  let mut names = Vec::new();
  for artist in artists.into_iter().flatten() {
    if let Some(name) = artist.get("name").and_then(Value::as_str) {
      names.push(name.to_owned());
    }
    if let Some(aliases) = artist.get("alias").and_then(Value::as_array) {
      names.extend(aliases.iter().filter_map(Value::as_str).map(str::to_owned));
    }
  }
  names.join(" ")
}

fn score(song: &Value, title: &str, artist: &str) -> i32 {
  let mut score = 0;
  let name = song.get("name").and_then(Value::as_str).unwrap_or_default();
  let title = title.to_lowercase();
  let name = name.to_lowercase();
  if !title.is_empty() {
    if name == title {
      score += SCORE_TITLE_EXACT;
    } else if name.contains(&title) || title.contains(&name) {
      score += SCORE_TITLE_PARTIAL;
    }
  }
  if !artist.is_empty() {
    let song_artist = song_artists(song).to_lowercase();
    let artist = artist.to_lowercase();
    if song_artist == artist {
      score += SCORE_ARTIST_EXACT;
    } else if song_artist.contains(&artist) || artist.contains(&song_artist) {
      score += SCORE_ARTIST_PARTIAL;
    }
  }
  score
}

#[cfg(test)]
mod tests {
  use serde_json::json;

  use super::{score, song_artists};

  #[test]
  fn exact_title_and_artist_score_highest() {
    let exact = json!({"name": "Song", "artists": [{"name": "Artist"}]});
    let cover = json!({"name": "Song (Cover)", "artists": [{"name": "Other"}]});
    assert!(score(&exact, "Song", "Artist") > score(&cover, "Song", "Artist"));
  }

  #[test]
  fn artists_come_from_either_search_shape() {
    let legacy = json!({"artists": [{"name": "Artist"}]});
    let cloud = json!({"ar": [{"name": "Jay", "alias": ["周杰伦"]}]});
    assert_eq!(song_artists(&legacy), "Artist");
    assert!(song_artists(&cloud).contains("周杰伦"));
    assert!(score(&cloud, "晴天", "周杰伦") > score(&cloud, "晴天", "Someone"));
  }
}
