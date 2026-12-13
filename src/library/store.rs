//! Persistent library storage.
//!
//! `redb` holds the catalog and the playlists as a small set of ordered
//! tables. Tracks are keyed by a stable numeric id and indexed by their
//! canonical path, so a rescan updates a file in place instead of forking its
//! identity. Playlist entries are separate `(playlist, position)` rows: the
//! order is data, not a serialized `Vec`, which keeps insertion and removal
//! local and lets a playlist survive a track being pruned from the catalog.
//! Encoded artwork is content-addressed in the user's cache directory; the
//! database only stores cover-key-to-file-name rows, so the catalog stays
//! small and the cache can be cleared without losing the library.

use std::{
  collections::{HashMap, HashSet},
  path::{Path, PathBuf},
  time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context as _, Result, anyhow};
use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use serde::{Deserialize, Serialize};

const TRACKS: TableDefinition<u64, &[u8]> = TableDefinition::new("tracks");
const TRACK_PATHS: TableDefinition<&str, u64> = TableDefinition::new("track_paths");
const PLAYLISTS: TableDefinition<u64, &[u8]> = TableDefinition::new("playlists");
const PLAYLIST_ENTRIES: TableDefinition<(u64, u64), u64> = TableDefinition::new("playlist_entries");
/// Cover key to the cache file that holds the encoded artwork. The value is a
/// file name inside the cover cache directory, or empty for "checked, none".
/// Artwork bytes never enter the database.
const COVER_FILES: TableDefinition<&str, &[u8]> = TableDefinition::new("cover_files");
const SCAN_ROOTS: TableDefinition<&str, u64> = TableDefinition::new("scan_roots");
const META: TableDefinition<&str, u64> = TableDefinition::new("meta");

const SCHEMA_VERSION: u64 = 2;
const NEXT_TRACK_ID: &str = "next_track_id";
const NEXT_PLAYLIST_ID: &str = "next_playlist_id";
const SCHEMA_VERSION_KEY: &str = "schema_version";

/// A catalog track as exposed to the UI.
#[derive(Clone, Debug)]
pub struct Track {
  pub id: u64,
  pub path: PathBuf,
  pub title: String,
  pub artist: Option<String>,
  pub album: Option<String>,
  pub duration_secs: Option<f64>,
}

/// A playlist row in the sidebar.
#[derive(Clone, Debug)]
pub struct PlaylistSummary {
  pub id: u64,
  pub name: String,
}

/// A playlist with its ordered tracks materialized for a page.
#[derive(Clone, Debug)]
pub struct PlaylistDetail {
  pub id: u64,
  pub name: String,
  pub tracks: Vec<Track>,
}

/// A complete in-memory view of the store, produced by a background scan or a
/// foreground refresh.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
  pub tracks: Vec<Track>,
  pub playlists: Vec<PlaylistSummary>,
  pub roots: Vec<PathBuf>,
}

impl Snapshot {
  /// Looks up one catalog track by id. The snapshot is title-sorted, so this
  /// is a linear scan; callers that need many ids should use
  /// [`Snapshot::tracks_by_ids`].
  pub fn track(&self, id: u64) -> Option<&Track> {
    self.tracks.iter().find(|track| track.id == id)
  }

  /// Materializes several ids in the order requested, skipping unknown ones.
  pub fn tracks_by_ids(&self, ids: &[u64]) -> Vec<Track> {
    ids
      .iter()
      .filter_map(|id| self.track(*id).cloned())
      .collect()
  }

  /// Searches titles, artists, albums, and paths.
  ///
  /// Every whitespace-separated term must match at least one field, in any
  /// order and case-insensitively. An empty query returns the whole catalog in
  /// its stable title order, which is what an unfiltered library page shows.
  /// Results are ranked title-first, then by the remaining fields, so typing
  /// an exact song name does not bury it under an album or path match.
  pub fn search(&self, query: &str) -> Vec<Track> {
    let terms: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if terms.is_empty() {
      return self.tracks.clone();
    }

    let mut matches: Vec<(u32, &Track)> = self
      .tracks
      .iter()
      .filter_map(|track| search_score(track, &terms).map(|score| (score, track)))
      .collect();
    matches.sort_by(|(left_score, left), (right_score, right)| {
      right_score.cmp(left_score).then_with(|| {
        left
          .title
          .to_lowercase()
          .cmp(&right.title.to_lowercase())
          .then_with(|| left.path.cmp(&right.path))
      })
    });
    matches
      .into_iter()
      .map(|(_, track)| track.clone())
      .collect()
  }
}

/// Scores one track against already-lowercased query terms. `None` means at
/// least one term did not match anywhere, so the track is not a result.
fn search_score(track: &Track, terms: &[String]) -> Option<u32> {
  let title = track.title.to_lowercase();
  let artist = track.artist.as_deref().unwrap_or_default().to_lowercase();
  let album = track.album.as_deref().unwrap_or_default().to_lowercase();
  let path = track.path.to_string_lossy().to_lowercase();

  let mut total = 0;
  for term in terms {
    let score = field_score(&title, term, 8, 6, 4)
      .max(field_score(&artist, term, 3, 3, 2))
      .max(field_score(&album, term, 2, 2, 1))
      .max(field_score(&path, term, 1, 1, 1));
    if score == 0 {
      return None;
    }
    total += score;
  }
  Some(total)
}

/// `exact` / `prefix` / `contains` scores for one field, zero when absent.
fn field_score(field: &str, term: &str, exact: u32, prefix: u32, contains: u32) -> u32 {
  if field == term {
    exact
  } else if field.starts_with(term) {
    prefix
  } else if field.contains(term) {
    contains
  } else {
    0
  }
}

/// One file discovered by the scanner, ready for the catalog.
#[derive(Clone, Debug)]
pub struct ScannedTrack {
  pub path: String,
  pub title: String,
  pub artist: Option<String>,
  pub album: Option<String>,
  pub duration_secs: Option<f64>,
  pub format: Option<String>,
  pub size: u64,
  pub modified_secs: i64,
  /// Encoded cover artwork found during the probe, if any.
  pub cover: Option<Vec<u8>>,
}

/// A catalog row, including the on-disk identity the scanner compares against.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct TrackRecord {
  pub id: u64,
  pub path: String,
  pub title: String,
  #[serde(default)]
  pub artist: Option<String>,
  #[serde(default)]
  pub album: Option<String>,
  #[serde(default)]
  pub duration_secs: Option<f64>,
  #[serde(default)]
  pub format: Option<String>,
  pub size: u64,
  pub modified_secs: i64,
  pub added_at: i64,
  pub scan_generation: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PlaylistRecord {
  id: u64,
  name: String,
  created_at: i64,
  updated_at: i64,
}

/// The redb-backed catalog. Artwork lives beside it in the user's cache
/// directory; redb only stores the key-to-file association.
pub struct Store {
  db: Database,
  cover_dir: PathBuf,
}

impl Store {
  pub fn open(path: &Path) -> Result<Self> {
    let cover_dir = cover_cache_directory().context("no writable cache directory is available")?;
    Self::open_with_cache(path, cover_dir)
  }

  fn open_with_cache(path: &Path, cover_dir: PathBuf) -> Result<Self> {
    if let Some(parent) = path.parent() {
      std::fs::create_dir_all(parent)
        .with_context(|| format!("failed to create library directory {}", parent.display()))?;
    }
    std::fs::create_dir_all(&cover_dir)
      .with_context(|| format!("failed to create cover cache {}", cover_dir.display()))?;
    let db = Database::create(path)
      .with_context(|| format!("failed to open library database {}", path.display()))?;
    let write = db.begin_write()?;
    {
      // Opening each table creates it in the new database and validates the
      // existing one without changing it.
      write.open_table(TRACKS)?;
      write.open_table(TRACK_PATHS)?;
      write.open_table(PLAYLISTS)?;
      write.open_table(PLAYLIST_ENTRIES)?;
      write.open_table(COVER_FILES)?;
      write.open_table(SCAN_ROOTS)?;
      let mut meta = write.open_table(META)?;
      let version = meta.get(SCHEMA_VERSION_KEY)?.map(|version| version.value());
      match version {
        Some(version) if version != SCHEMA_VERSION => {
          return Err(anyhow!(
            "library schema {version} is not supported by this build ({SCHEMA_VERSION}); delete the library database to rescan"
          ));
        }
        Some(_) => {}
        None => {
          meta.insert(SCHEMA_VERSION_KEY, &SCHEMA_VERSION)?;
          meta.insert(NEXT_TRACK_ID, &1)?;
          meta.insert(NEXT_PLAYLIST_ID, &1)?;
        }
      }
    }
    write.commit()?;
    Ok(Self { db, cover_dir })
  }

  /// Reads the full catalog view. Sorted for stable presentation: tracks by
  /// title, playlists by creation id, roots by path.
  pub fn snapshot(&self) -> Result<Snapshot> {
    let read = self.db.begin_read()?;
    let mut tracks = Vec::new();
    {
      let table = read.open_table(TRACKS)?;
      for entry in table.iter()? {
        let (_, bytes) = entry?;
        let record: TrackRecord = decode(bytes.value())?;
        tracks.push(track_from_record(record));
      }
    }
    tracks.sort_by(|a, b| {
      a.title
        .to_lowercase()
        .cmp(&b.title.to_lowercase())
        .then_with(|| a.path.cmp(&b.path))
    });

    let mut playlists = Vec::new();
    {
      let table = read.open_table(PLAYLISTS)?;
      for entry in table.iter()? {
        let (_, bytes) = entry?;
        let record: PlaylistRecord = decode(bytes.value())?;
        playlists.push(PlaylistSummary {
          id: record.id,
          name: record.name,
        });
      }
    }
    playlists.sort_by_key(|playlist| playlist.id);

    let mut roots = Vec::new();
    {
      let table = read.open_table(SCAN_ROOTS)?;
      for entry in table.iter()? {
        let (path, _) = entry?;
        roots.push(PathBuf::from(path.value()));
      }
    }
    roots.sort();

    Ok(Snapshot {
      tracks,
      playlists,
      roots,
    })
  }

  /// Loads one playlist's ordered tracks. Missing tracks are skipped rather
  /// than leaving holes; pruning removes the entry rows as well.
  pub fn playlist(&self, id: u64) -> Result<Option<PlaylistDetail>> {
    let read = self.db.begin_read()?;
    let playlist = {
      let table = read.open_table(PLAYLISTS)?;
      table
        .get(id)?
        .map(|bytes| decode::<PlaylistRecord>(bytes.value()))
        .transpose()?
    };
    let Some(playlist) = playlist else {
      return Ok(None);
    };
    let mut tracks = Vec::new();
    {
      let entries = read.open_table(PLAYLIST_ENTRIES)?;
      let catalog = read.open_table(TRACKS)?;
      for entry in entries.range((id, 0)..(id, u64::MAX))? {
        let (_, track_id) = entry?;
        let track_id = track_id.value();
        if let Some(bytes) = catalog.get(track_id)? {
          let record: TrackRecord = decode(bytes.value())?;
          tracks.push(track_from_record(record));
        }
      }
    }
    Ok(Some(PlaylistDetail {
      id: playlist.id,
      name: playlist.name,
      tracks,
    }))
  }

  /// Creates a playlist and returns its id. Name uniqueness belongs to the
  /// caller so it can choose a localized suffix.
  pub fn create_playlist(&self, name: &str) -> Result<u64> {
    let name = name.trim();
    if name.is_empty() {
      return Err(anyhow!("a playlist needs a name"));
    }
    let write = self.db.begin_write()?;
    let id;
    {
      let mut playlists = write.open_table(PLAYLISTS)?;
      let mut meta = write.open_table(META)?;
      id = meta.get(NEXT_PLAYLIST_ID)?.map(|v| v.value()).unwrap_or(1);
      meta.insert(NEXT_PLAYLIST_ID, &(id + 1))?;
      let now = now_secs();
      let record = PlaylistRecord {
        id,
        name: name.to_owned(),
        created_at: now,
        updated_at: now,
      };
      let bytes = encode(&record)?;
      playlists.insert(id, bytes.as_slice())?;
    }
    write.commit()?;
    Ok(id)
  }

  pub fn rename_playlist(&self, id: u64, name: &str) -> Result<()> {
    let name = name.trim();
    if name.is_empty() {
      return Err(anyhow!("a playlist needs a name"));
    }
    let write = self.db.begin_write()?;
    {
      let mut playlists = write.open_table(PLAYLISTS)?;
      let mut record = playlists
        .get(id)?
        .map(|bytes| decode::<PlaylistRecord>(bytes.value()))
        .transpose()?
        .ok_or_else(|| anyhow!("playlist {id} does not exist"))?;
      record.name = name.to_owned();
      record.updated_at = now_secs();
      let bytes = encode(&record)?;
      playlists.insert(id, bytes.as_slice())?;
    }
    write.commit()?;
    Ok(())
  }

  pub fn delete_playlist(&self, id: u64) -> Result<()> {
    let write = self.db.begin_write()?;
    {
      let mut playlists = write.open_table(PLAYLISTS)?;
      playlists.remove(id)?;
    }
    {
      let mut entries = write.open_table(PLAYLIST_ENTRIES)?;
      let positions: Vec<u64> = entries
        .range((id, 0)..(id, u64::MAX))?
        .map(|entry| entry.map(|(key, _)| key.value().1))
        .collect::<std::result::Result<_, _>>()?;
      for position in positions {
        entries.remove((id, position))?;
      }
    }
    write.commit()?;
    Ok(())
  }

  /// Appends tracks to a playlist, skipping ones already present. Returns the
  /// number actually added.
  pub fn add_tracks_to_playlist(&self, playlist_id: u64, track_ids: &[u64]) -> Result<usize> {
    if track_ids.is_empty() {
      return Ok(0);
    }
    let write = self.db.begin_write()?;
    let added;
    {
      let playlists = write.open_table(PLAYLISTS)?;
      if playlists.get(playlist_id)?.is_none() {
        return Err(anyhow!("playlist {playlist_id} does not exist"));
      }
      drop(playlists);
      let tracks = write.open_table(TRACKS)?;
      let mut entries = write.open_table(PLAYLIST_ENTRIES)?;
      let existing_rows: Vec<(u64, u64)> = entries
        .range((playlist_id, 0)..(playlist_id, u64::MAX))?
        .map(|entry| entry.map(|(key, track)| (key.value().1, track.value())))
        .collect::<std::result::Result<_, _>>()?;
      let existing: HashSet<u64> = existing_rows.iter().map(|(_, track)| *track).collect();
      let mut position = existing_rows
        .iter()
        .map(|(position, _)| *position)
        .max()
        .map_or(0, |position| position + 1);
      let mut count = 0;
      for track_id in track_ids {
        if existing.contains(track_id) || tracks.get(*track_id)?.is_none() {
          continue;
        }
        entries.insert((playlist_id, position), track_id)?;
        position += 1;
        count += 1;
      }
      added = count;
      drop(entries);
      drop(tracks);
      if added > 0 {
        let mut playlists = write.open_table(PLAYLISTS)?;
        let record = {
          let guard = playlists.get(playlist_id)?;
          guard
            .map(|bytes| decode::<PlaylistRecord>(bytes.value()))
            .transpose()?
        };
        if let Some(mut record) = record {
          record.updated_at = now_secs();
          let bytes = encode(&record)?;
          playlists.insert(playlist_id, bytes.as_slice())?;
        }
      }
    }
    write.commit()?;
    Ok(added)
  }

  /// Removes one row and compacts the positions after it.
  pub fn remove_playlist_entry(&self, playlist_id: u64, position: u64) -> Result<bool> {
    let write = self.db.begin_write()?;
    let removed;
    {
      let mut entries = write.open_table(PLAYLIST_ENTRIES)?;
      let rows: Vec<(u64, u64)> = entries
        .range((playlist_id, 0)..(playlist_id, u64::MAX))?
        .map(|entry| entry.map(|(key, track)| (key.value().1, track.value())))
        .collect::<std::result::Result<_, _>>()?;
      if !rows.iter().any(|(pos, _)| *pos == position) {
        return Ok(false);
      }
      let kept: Vec<u64> = rows
        .iter()
        .filter(|(pos, _)| *pos != position)
        .map(|(_, track)| *track)
        .collect();
      for (pos, _) in &rows {
        entries.remove((playlist_id, *pos))?;
      }
      for (pos, track_id) in kept.iter().enumerate() {
        entries.insert((playlist_id, pos as u64), track_id)?;
      }
      removed = true;
      drop(entries);
      let mut playlists = write.open_table(PLAYLISTS)?;
      let record = {
        let guard = playlists.get(playlist_id)?;
        guard
          .map(|bytes| decode::<PlaylistRecord>(bytes.value()))
          .transpose()?
      };
      if let Some(mut record) = record {
        record.updated_at = now_secs();
        let bytes = encode(&record)?;
        playlists.insert(playlist_id, bytes.as_slice())?;
      }
    }
    write.commit()?;
    Ok(removed)
  }

  /// The track ids of one playlist, in playback order.
  pub fn playlist_track_ids(&self, playlist_id: u64) -> Result<Vec<u64>> {
    let read = self.db.begin_read()?;
    let entries = read.open_table(PLAYLIST_ENTRIES)?;
    let ids = entries
      .range((playlist_id, 0)..(playlist_id, u64::MAX))?
      .map(|entry| entry.map(|(_, track)| track.value()))
      .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(ids)
  }

  /// Removes one track from a playlist wherever it sits, then compacts the
  /// positions. Returns whether the track was present.
  pub fn remove_playlist_track(&self, playlist_id: u64, track_id: u64) -> Result<bool> {
    let write = self.db.begin_write()?;
    let removed;
    {
      let mut entries = write.open_table(PLAYLIST_ENTRIES)?;
      let rows: Vec<(u64, u64)> = entries
        .range((playlist_id, 0)..(playlist_id, u64::MAX))?
        .map(|entry| entry.map(|(key, track)| (key.value().1, track.value())))
        .collect::<std::result::Result<_, _>>()?;
      let kept: Vec<u64> = rows
        .iter()
        .filter(|(_, existing)| *existing != track_id)
        .map(|(_, existing)| *existing)
        .collect();
      removed = kept.len() != rows.len();
      if removed {
        for (position, _) in &rows {
          entries.remove((playlist_id, *position))?;
        }
        for (position, existing) in kept.iter().enumerate() {
          entries.insert((playlist_id, position as u64), existing)?;
        }
      }
    }
    if removed {
      self.touch_playlist(&write, playlist_id)?;
    }
    write.commit()?;
    Ok(removed)
  }

  /// Moves one entry to another position, shifting the rows in between.
  /// Returns `false` when either position is out of range.
  pub fn move_playlist_entry(&self, playlist_id: u64, from: u64, to: u64) -> Result<bool> {
    let write = self.db.begin_write()?;
    let moved;
    {
      let mut entries = write.open_table(PLAYLIST_ENTRIES)?;
      let rows: Vec<(u64, u64)> = entries
        .range((playlist_id, 0)..(playlist_id, u64::MAX))?
        .map(|entry| entry.map(|(key, track)| (key.value().1, track.value())))
        .collect::<std::result::Result<_, _>>()?;
      let length = rows.len() as u64;
      if from >= length || to >= length {
        return Ok(false);
      }
      let mut tracks: Vec<u64> = rows.iter().map(|(_, track)| *track).collect();
      let track = tracks.remove(from as usize);
      tracks.insert(to as usize, track);
      for (position, _) in &rows {
        entries.remove((playlist_id, *position))?;
      }
      for (position, track) in tracks.iter().enumerate() {
        entries.insert((playlist_id, position as u64), track)?;
      }
      moved = true;
    }
    if moved {
      self.touch_playlist(&write, playlist_id)?;
    }
    write.commit()?;
    Ok(moved)
  }

  /// Removes every entry from a playlist. Returns how many rows were removed.
  pub fn clear_playlist(&self, playlist_id: u64) -> Result<usize> {
    let write = self.db.begin_write()?;
    let removed;
    {
      let mut entries = write.open_table(PLAYLIST_ENTRIES)?;
      let positions: Vec<u64> = entries
        .range((playlist_id, 0)..(playlist_id, u64::MAX))?
        .map(|entry| entry.map(|(key, _)| key.value().1))
        .collect::<std::result::Result<_, _>>()?;
      for position in &positions {
        entries.remove((playlist_id, *position))?;
      }
      removed = positions.len();
    }
    if removed > 0 {
      self.touch_playlist(&write, playlist_id)?;
    }
    write.commit()?;
    Ok(removed)
  }

  fn touch_playlist(&self, write: &redb::WriteTransaction, playlist_id: u64) -> Result<()> {
    let mut playlists = write.open_table(PLAYLISTS)?;
    let record = {
      let guard = playlists.get(playlist_id)?;
      guard
        .map(|bytes| decode::<PlaylistRecord>(bytes.value()))
        .transpose()?
    };
    if let Some(mut record) = record {
      record.updated_at = now_secs();
      let bytes = encode(&record)?;
      playlists.insert(playlist_id, bytes.as_slice())?;
    }
    Ok(())
  }

  pub fn add_scan_root(&self, root: &Path) -> Result<()> {
    let write = self.db.begin_write()?;
    {
      let mut roots = write.open_table(SCAN_ROOTS)?;
      roots.insert(root.to_string_lossy().as_ref(), &(now_secs() as u64))?;
    }
    write.commit()?;
    Ok(())
  }

  /// The encoded artwork behind `key`, if the catalog has any.
  pub fn cover(&self, key: &str) -> Result<Option<Vec<u8>>> {
    let name = {
      let read = self.db.begin_read()?;
      let covers = read.open_table(COVER_FILES)?;
      covers
        .get(key)?
        .map(|value| String::from_utf8_lossy(value.value()).into_owned())
    };
    match name {
      None => Ok(None),
      Some(name) if name.is_empty() => Ok(Some(Vec::new())),
      Some(name) => match std::fs::read(self.cover_dir.join(name)) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).context("failed to read cached artwork"),
      },
    }
  }

  /// Which of `keys` already have usable artwork, in one read transaction.
  ///
  /// An empty value is a negative marker written after a scan found no
  /// artwork: it keeps a launch from re-reading every coverless file, while a
  /// rescan treats it as missing so newly added sidecar art is still found.
  pub fn cover_keys_present(&self, keys: &[String]) -> Result<HashSet<String>> {
    let read = self.db.begin_read()?;
    let covers = read.open_table(COVER_FILES)?;
    let mut present = HashSet::new();
    for key in keys {
      if covers
        .get(key.as_str())?
        .is_some_and(|value| !value.value().is_empty())
      {
        present.insert(key.clone());
      }
    }
    Ok(present)
  }

  /// Records that the files for `key` were checked and have no artwork.
  pub fn mark_cover_absent(&self, key: &str) -> Result<()> {
    self.put_cover_ref(key, "")
  }

  /// Writes extracted artwork to the cache and records its file name.
  pub fn put_cover(&self, key: &str, bytes: &[u8]) -> Result<()> {
    let name = self.store_cover_file(bytes)?;
    self.put_cover_ref(key, &name)
  }

  fn put_cover_ref(&self, key: &str, name: &str) -> Result<()> {
    let write = self.db.begin_write()?;
    {
      let mut covers = write.open_table(COVER_FILES)?;
      covers.insert(key, name.as_bytes())?;
    }
    write.commit()?;
    Ok(())
  }

  /// Content-addressed write, so equal artwork from different albums shares
  /// one file and a rescan never leaves a partial image behind.
  fn store_cover_file(&self, bytes: &[u8]) -> Result<String> {
    if bytes.is_empty() {
      return Ok(String::new());
    }
    let name = format!("{:016x}.{}", cover_hash(bytes), cover_extension(bytes));
    let path = self.cover_dir.join(&name);
    if !path.exists() {
      std::fs::create_dir_all(&self.cover_dir)?;
      let temp = self.cover_dir.join(format!(
        ".{name}.{}.tmp",
        SystemTime::now()
          .duration_since(UNIX_EPOCH)
          .map(|elapsed| elapsed.as_nanos())
          .unwrap_or_default()
      ));
      std::fs::write(&temp, bytes)
        .with_context(|| format!("failed to write {}", temp.display()))?;
      if let Err(error) = std::fs::rename(&temp, &path) {
        let _ = std::fs::remove_file(&temp);
        return Err(error).context("failed to install cached artwork");
      }
    }
    Ok(name)
  }

  pub fn remove_scan_root(&self, root: &Path) -> Result<bool> {
    let write = self.db.begin_write()?;
    let removed;
    {
      let mut roots = write.open_table(SCAN_ROOTS)?;
      removed = roots.remove(root.to_string_lossy().as_ref())?.is_some();
    }
    write.commit()?;
    Ok(removed)
  }

  /// Removes every catalog row under `root` and cascades the removal to all
  /// playlists. Used when the user forgets a media folder.
  pub fn remove_tracks_under(&self, root: &Path) -> Result<usize> {
    let records: Vec<TrackRecord> = self.track_records_under(root)?.into_values().collect();
    if records.is_empty() {
      return Ok(0);
    }
    let write = self.db.begin_write()?;
    let removed_ids: HashSet<u64> = records.iter().map(|record| record.id).collect();
    {
      let mut catalog = write.open_table(TRACKS)?;
      let mut paths = write.open_table(TRACK_PATHS)?;
      for record in &records {
        catalog.remove(record.id)?;
        paths.remove(record.path.as_str())?;
      }
    }
    {
      let mut entries = write.open_table(PLAYLIST_ENTRIES)?;
      let mut entries_to_clear = Vec::new();
      for entry in entries.iter()? {
        let (key, track) = entry?;
        if removed_ids.contains(&track.value()) {
          entries_to_clear.push(key.value());
        }
      }
      for (playlist_id, position) in &entries_to_clear {
        entries.remove((*playlist_id, *position))?;
      }
      let playlists: Vec<u64> = {
        let table = write.open_table(PLAYLISTS)?;
        table
          .iter()?
          .map(|entry| entry.map(|(id, _)| id.value()))
          .collect::<std::result::Result<_, _>>()?
      };
      for playlist_id in playlists {
        let rows: Vec<(u64, u64)> = entries
          .range((playlist_id, 0)..(playlist_id, u64::MAX))?
          .map(|entry| entry.map(|(key, track)| (key.value().1, track.value())))
          .collect::<std::result::Result<_, _>>()?;
        for (position, _) in &rows {
          entries.remove((playlist_id, *position))?;
        }
        for (position, (_, track)) in rows.iter().enumerate() {
          entries.insert((playlist_id, position as u64), track)?;
        }
      }
    }
    let stale_files = prune_covers(&write)?;
    write.commit()?;
    remove_cover_files(&self.cover_dir, &stale_files);
    Ok(records.len())
  }

  pub fn track_records_under(&self, root: &Path) -> Result<HashMap<String, TrackRecord>> {
    let read = self.db.begin_read()?;
    let table = read.open_table(TRACKS)?;
    let mut records = HashMap::new();
    for entry in table.iter()? {
      let (_, bytes) = entry?;
      let record: TrackRecord = decode(bytes.value())?;
      if Path::new(&record.path).starts_with(root) {
        records.insert(record.path.clone(), record);
      }
    }
    Ok(records)
  }

  /// Inserts or updates scanned files in one transaction. Returned ids follow
  /// `tracks` order, so import can add exactly the files the user chose.
  pub fn upsert_tracks(&self, tracks: &[ScannedTrack], generation: u64) -> Result<Vec<u64>> {
    let write = self.db.begin_write()?;
    let mut ids = Vec::with_capacity(tracks.len());
    {
      let mut catalog = write.open_table(TRACKS)?;
      let mut paths = write.open_table(TRACK_PATHS)?;
      let mut covers = write.open_table(COVER_FILES)?;
      let mut meta = write.open_table(META)?;
      let mut next_id = meta.get(NEXT_TRACK_ID)?.map(|v| v.value()).unwrap_or(1);
      for track in tracks {
        let existing_id = paths.get(track.path.as_str())?.map(|id| id.value());
        // A path index row without a readable catalog row is a half-written
        // record: rebuild it under the id the index already points at instead
        // of allocating a new one and orphaning the old row.
        let existing = match existing_id {
          Some(id) => catalog
            .get(id)?
            .and_then(|bytes| decode::<TrackRecord>(bytes.value()).ok()),
          None => None,
        };
        let id = existing_id.unwrap_or_else(|| {
          let id = next_id;
          next_id += 1;
          id
        });
        let added_at = existing
          .as_ref()
          .map(|record| record.added_at)
          .unwrap_or_else(now_secs);
        let record = TrackRecord {
          id,
          path: track.path.clone(),
          title: track.title.clone(),
          artist: track.artist.clone(),
          album: track.album.clone(),
          duration_secs: track.duration_secs,
          format: track.format.clone(),
          size: track.size,
          modified_secs: track.modified_secs,
          added_at,
          scan_generation: generation,
        };
        let bytes = encode(&record)?;
        catalog.insert(id, bytes.as_slice())?;
        paths.insert(track.path.as_str(), &id)?;
        if let Some(cover) = &track.cover
          && !cover.is_empty()
        {
          let key = super::cover_key(track.album.as_deref(), Path::new(&track.path));
          let name = self.store_cover_file(cover)?;
          covers.insert(key.as_str(), name.as_bytes())?;
        }
        ids.push(id);
      }
      meta.insert(NEXT_TRACK_ID, &next_id)?;
    }
    write.commit()?;
    Ok(ids)
  }

  /// Removes tracks under `root` not touched by `generation`, and cascades the
  /// removal to every playlist. Returns the number of catalog rows removed.
  pub fn prune_root(&self, root: &Path, generation: u64) -> Result<usize> {
    let write = self.db.begin_write()?;
    let removed;
    {
      let mut removed_ids = HashSet::new();
      let mut removed_paths = Vec::new();
      let stale: Vec<(u64, String)> = {
        let catalog = write.open_table(TRACKS)?;
        let mut stale = Vec::new();
        for entry in catalog.iter()? {
          let (_, bytes) = entry?;
          let record: TrackRecord = decode(bytes.value())?;
          if Path::new(&record.path).starts_with(root) && record.scan_generation != generation {
            removed_ids.insert(record.id);
            removed_paths.push(record.path.clone());
            stale.push((record.id, record.path));
          }
        }
        stale
      };
      {
        let mut catalog = write.open_table(TRACKS)?;
        let mut paths = write.open_table(TRACK_PATHS)?;
        for (id, path) in &stale {
          catalog.remove(*id)?;
          paths.remove(path.as_str())?;
        }
      }
      removed = removed_ids.len();

      if removed > 0 {
        let playlist_ids: Vec<u64> = {
          let playlists = write.open_table(PLAYLISTS)?;
          playlists
            .iter()?
            .map(|entry| entry.map(|(id, _)| id.value()))
            .collect::<std::result::Result<_, _>>()?
        };
        let mut entries = write.open_table(PLAYLIST_ENTRIES)?;
        for playlist_id in playlist_ids {
          let rows: Vec<(u64, u64)> = entries
            .range((playlist_id, 0)..(playlist_id, u64::MAX))?
            .map(|entry| entry.map(|(key, track)| (key.value().1, track.value())))
            .collect::<std::result::Result<_, _>>()?;
          let kept: Vec<u64> = rows
            .iter()
            .filter(|(_, track)| !removed_ids.contains(track))
            .map(|(_, track)| *track)
            .collect();
          if kept.len() != rows.len() {
            for (pos, _) in &rows {
              entries.remove((playlist_id, *pos))?;
            }
            for (pos, track) in kept.iter().enumerate() {
              entries.insert((playlist_id, pos as u64), track)?;
            }
          }
        }
      }
    }
    let stale_files = prune_covers(&write)?;
    write.commit()?;
    remove_cover_files(&self.cover_dir, &stale_files);
    Ok(removed)
  }
}

/// Drops artwork no remaining catalog track references. Runs inside the write
/// transaction that removed tracks, so a forgotten folder does not leave its
/// artwork behind in the database.
fn prune_covers(write: &redb::WriteTransaction) -> Result<Vec<String>> {
  let mut live = HashSet::new();
  {
    let tracks = write.open_table(TRACKS)?;
    for entry in tracks.iter()? {
      let (_, bytes) = entry?;
      let record: TrackRecord = decode(bytes.value())?;
      live.insert(super::cover_key(
        record.album.as_deref(),
        Path::new(&record.path),
      ));
    }
  }
  let mut covers = write.open_table(COVER_FILES)?;
  let stale: Vec<(String, String)> = covers
    .iter()?
    .map(|entry| {
      entry.map(|(key, value)| {
        (
          key.value().to_owned(),
          String::from_utf8_lossy(value.value()).into_owned(),
        )
      })
    })
    .collect::<std::result::Result<_, _>>()?;
  let mut files = Vec::new();
  for (key, name) in stale {
    if !live.contains(&key) {
      covers.remove(key.as_str())?;
      if !name.is_empty() {
        files.push(name);
      }
    }
  }
  // The cache is content-addressed: a file can serve several cover keys, so
  // only drop the ones no surviving row references.
  let referenced: HashSet<String> = covers
    .iter()?
    .filter_map(|entry| entry.ok())
    .map(|(_, value)| String::from_utf8_lossy(value.value()).into_owned())
    .filter(|name| !name.is_empty())
    .collect();
  files.retain(|name| !referenced.contains(name));
  Ok(files)
}

/// Deletes cache files after the transaction that stopped referencing them
/// has committed, so a failed commit cannot lose artwork the catalog still
/// points at.
fn remove_cover_files(directory: &Path, files: &[String]) {
  for name in files {
    if let Err(error) = std::fs::remove_file(directory.join(name))
      && error.kind() != std::io::ErrorKind::NotFound
    {
      tracing::warn!(%error, name, "failed to remove cached artwork");
    }
  }
}

fn cover_hash(bytes: &[u8]) -> u64 {
  let mut hash = 0xCBF2_9CE4_8422_2325_u64;
  for byte in bytes {
    hash ^= u64::from(*byte);
    hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
  }
  hash
}

fn cover_extension(bytes: &[u8]) -> &'static str {
  if bytes.starts_with(b"\x89PNG") {
    "png"
  } else if bytes.starts_with(b"\xff\xd8\xff") {
    "jpg"
  } else if bytes.starts_with(b"GIF8") {
    "gif"
  } else if bytes.len() > 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
    "webp"
  } else if bytes.starts_with(b"BM") {
    "bmp"
  } else if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
    "tiff"
  } else {
    "img"
  }
}

#[cfg(target_os = "windows")]
fn cover_cache_directory() -> Option<PathBuf> {
  std::env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("Bit Wave").join("covers"))
}

#[cfg(target_os = "macos")]
fn cover_cache_directory() -> Option<PathBuf> {
  std::env::var_os("HOME").map(|base| {
    PathBuf::from(base)
      .join("Library")
      .join("Caches")
      .join("Bit Wave")
      .join("covers")
  })
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn cover_cache_directory() -> Option<PathBuf> {
  std::env::var_os("XDG_CACHE_HOME")
    .map(PathBuf::from)
    .filter(|path| !path.as_os_str().is_empty())
    .or_else(|| std::env::var_os("HOME").map(|base| PathBuf::from(base).join(".cache")))
    .map(|base| base.join("bitwave").join("covers"))
}

fn track_from_record(record: TrackRecord) -> Track {
  Track {
    id: record.id,
    path: PathBuf::from(record.path),
    title: record.title,
    artist: record.artist,
    album: record.album,
    duration_secs: record.duration_secs,
  }
}

fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>> {
  serde_json::to_vec(value).context("failed to encode library record")
}

fn decode<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> Result<T> {
  serde_json::from_slice(bytes).context("failed to decode library record")
}

fn now_secs() -> i64 {
  SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .map(|duration| duration.as_secs() as i64)
    .unwrap_or(0)
}

#[cfg(test)]
mod tests {
  use std::{
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
  };

  use super::{ScannedTrack, Store};

  struct TestStore {
    path: PathBuf,
    store: Store,
  }

  impl TestStore {
    fn new(name: &str) -> Self {
      let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
      let path = std::env::temp_dir().join(format!(
        "bitwave-library-{name}-{}-{unique}",
        std::process::id()
      ));
      let store = Store::open_with_cache(&path.join("library.redb"), path.join("covers")).unwrap();
      Self { path, store }
    }
  }

  impl Drop for TestStore {
    fn drop(&mut self) {
      let _ = std::fs::remove_dir_all(&self.path);
    }
  }

  fn scanned(root: &str, name: &str, title: &str, modified: i64) -> ScannedTrack {
    ScannedTrack {
      path: format!("{root}/{name}"),
      title: title.to_owned(),
      artist: Some("Artist".to_owned()),
      album: None,
      duration_secs: Some(123.0),
      format: Some("flac".to_owned()),
      size: 42,
      modified_secs: modified,
      cover: None,
    }
  }

  #[test]
  fn playlist_order_is_persistent() {
    let test = TestStore::new("playlist-order");
    let root = test.path.display().to_string();
    let first = scanned(&root, "a.flac", "Alpha", 1);
    let second = scanned(&root, "b.flac", "Beta", 1);
    let ids = test.store.upsert_tracks(&[first, second], 1).unwrap();
    let playlist = test.store.create_playlist("Favorites").unwrap();
    assert_eq!(
      test.store.add_tracks_to_playlist(playlist, &ids).unwrap(),
      2
    );

    let loaded = test.store.playlist(playlist).unwrap().unwrap();
    assert_eq!(
      loaded
        .tracks
        .iter()
        .map(|track| track.title.as_str())
        .collect::<Vec<_>>(),
      ["Alpha", "Beta"]
    );

    assert!(test.store.remove_playlist_entry(playlist, 0).unwrap());
    let loaded = test.store.playlist(playlist).unwrap().unwrap();
    assert_eq!(loaded.tracks.len(), 1);
    assert_eq!(loaded.tracks[0].title, "Beta");
    assert_eq!(
      test.store.add_tracks_to_playlist(playlist, &ids).unwrap(),
      1
    );
    let loaded = test.store.playlist(playlist).unwrap().unwrap();
    assert_eq!(
      loaded
        .tracks
        .iter()
        .map(|track| track.title.as_str())
        .collect::<Vec<_>>(),
      ["Beta", "Alpha"]
    );
  }

  #[test]
  fn prune_drops_stale_rows_and_playlist_entries() {
    let test = TestStore::new("prune");
    let root = test.path.display().to_string();
    let stale = scanned(&root, "stale.flac", "Stale", 1);
    let kept = scanned(&root, "kept.flac", "Kept", 1);
    let ids = test.store.upsert_tracks(&[stale, kept], 1).unwrap();
    let playlist = test.store.create_playlist("Mix").unwrap();
    test.store.add_tracks_to_playlist(playlist, &ids).unwrap();

    // Rescan generation 2 only sees the kept file.
    let kept = scanned(&root, "kept.flac", "Kept", 1);
    test.store.upsert_tracks(&[kept], 2).unwrap();
    assert_eq!(test.store.prune_root(test.path.as_path(), 2).unwrap(), 1);

    let snapshot = test.store.snapshot().unwrap();
    assert_eq!(snapshot.tracks.len(), 1);
    assert_eq!(snapshot.tracks[0].title, "Kept");
    let loaded = test.store.playlist(playlist).unwrap().unwrap();
    assert_eq!(loaded.tracks.len(), 1);
    assert_eq!(loaded.tracks[0].title, "Kept");
  }

  #[test]
  fn rename_and_delete_update_the_summary() {
    let test = TestStore::new("rename-delete");
    let id = test.store.create_playlist("Old").unwrap();
    test.store.rename_playlist(id, "New").unwrap();
    assert_eq!(test.store.snapshot().unwrap().playlists[0].name, "New");
    test.store.delete_playlist(id).unwrap();
    assert!(test.store.snapshot().unwrap().playlists.is_empty());
    assert!(test.store.playlist(id).unwrap().is_none());
  }

  fn catalog_track(
    root: &str, name: &str, title: &str, artist: Option<&str>, album: Option<&str>,
  ) -> ScannedTrack {
    ScannedTrack {
      path: format!("{root}/{name}"),
      title: title.to_owned(),
      artist: artist.map(str::to_owned),
      album: album.map(str::to_owned),
      duration_secs: Some(60.0),
      format: Some("flac".to_owned()),
      size: 10,
      modified_secs: 1,
      cover: None,
    }
  }

  #[test]
  fn search_matches_every_term_across_fields() {
    let test = TestStore::new("search");
    let root = test.path.display().to_string();
    test
      .store
      .upsert_tracks(
        &[
          catalog_track(&root, "alpha.flac", "Alpha", Some("Nova"), Some("First")),
          catalog_track(&root, "beta.flac", "Beta", Some("Nova"), Some("Second")),
          catalog_track(&root, "gamma.flac", "Gamma", Some("Orbit"), None),
        ],
        1,
      )
      .unwrap();
    let snapshot = test.store.snapshot().unwrap();

    assert_eq!(snapshot.search("").len(), 3);
    assert_eq!(
      snapshot
        .search("alpha")
        .iter()
        .map(|track| track.title.as_str())
        .collect::<Vec<_>>(),
      ["Alpha"]
    );
    assert_eq!(
      snapshot
        .search("NOVA beta")
        .iter()
        .map(|track| track.title.as_str())
        .collect::<Vec<_>>(),
      ["Beta"]
    );
    assert_eq!(
      snapshot
        .search("gamma.flac")
        .iter()
        .map(|track| track.title.as_str())
        .collect::<Vec<_>>(),
      ["Gamma"]
    );
    assert!(snapshot.search("missing").is_empty());
  }

  #[test]
  fn playlist_entries_can_move_and_be_removed_by_track() {
    let test = TestStore::new("playlist-move");
    let root = test.path.display().to_string();
    let first = scanned(&root, "a.flac", "Alpha", 1);
    let second = scanned(&root, "b.flac", "Beta", 1);
    let third = scanned(&root, "c.flac", "Gamma", 1);
    let ids = test
      .store
      .upsert_tracks(&[first, second, third], 1)
      .unwrap();
    let playlist = test.store.create_playlist("Mix").unwrap();
    test.store.add_tracks_to_playlist(playlist, &ids).unwrap();

    assert!(test.store.move_playlist_entry(playlist, 0, 2).unwrap());
    assert_eq!(
      test.store.playlist_track_ids(playlist).unwrap(),
      [ids[1], ids[2], ids[0]]
    );
    assert!(!test.store.move_playlist_entry(playlist, 0, 9).unwrap());

    assert!(test.store.remove_playlist_track(playlist, ids[2]).unwrap());
    assert_eq!(
      test.store.playlist_track_ids(playlist).unwrap(),
      [ids[1], ids[0]]
    );
    assert_eq!(test.store.clear_playlist(playlist).unwrap(), 2);
    assert!(test.store.playlist_track_ids(playlist).unwrap().is_empty());
  }

  #[test]
  fn forgetting_a_root_removes_its_tracks_and_entries() {
    let test = TestStore::new("forget-root");
    let root = test.path.display().to_string();
    test.store.add_scan_root(test.path.as_path()).unwrap();
    let track = scanned(&root, "a.flac", "Alpha", 1);
    let ids = test.store.upsert_tracks(&[track], 1).unwrap();
    let playlist = test.store.create_playlist("Mix").unwrap();
    test.store.add_tracks_to_playlist(playlist, &ids).unwrap();

    assert!(test.store.remove_scan_root(test.path.as_path()).unwrap());
    assert_eq!(
      test.store.remove_tracks_under(test.path.as_path()).unwrap(),
      1
    );

    let snapshot = test.store.snapshot().unwrap();
    assert!(snapshot.roots.is_empty());
    assert!(snapshot.tracks.is_empty());
    assert!(
      test
        .store
        .playlist(playlist)
        .unwrap()
        .unwrap()
        .tracks
        .is_empty()
    );
  }

  #[test]
  fn artwork_is_stored_with_the_catalog_and_pruned_with_it() {
    let test = TestStore::new("covers");
    let root = test.path.display().to_string();
    let mut track = scanned(&root, "a.flac", "Alpha", 1);
    track.album = Some("Album".to_owned());
    track.cover = Some(vec![1, 2, 3]);
    test.store.upsert_tracks(&[track], 1).unwrap();
    assert_eq!(test.store.cover("a:album").unwrap(), Some(vec![1, 2, 3]));
    let cached = std::fs::read_dir(test.path.join("covers")).unwrap().count();
    assert_eq!(cached, 1);
    assert!(
      test
        .store
        .cover_keys_present(&["a:album".to_owned(), "a:other".to_owned()])
        .unwrap()
        .contains("a:album")
    );

    // A negative marker means "checked, no artwork": it is not a usable cover,
    // but it is stored so a launch does not re-read the file.
    test.store.mark_cover_absent("a:none").unwrap();
    assert!(
      !test
        .store
        .cover_keys_present(&["a:none".to_owned()])
        .unwrap()
        .contains("a:none")
    );
    assert_eq!(test.store.cover("a:none").unwrap(), Some(Vec::new()));

    // An unchanged rescan carries no cover bytes and must keep the stored one.
    let mut rescan = scanned(&root, "a.flac", "Alpha", 1);
    rescan.album = Some("Album".to_owned());
    test.store.upsert_tracks(&[rescan], 2).unwrap();
    assert_eq!(test.store.cover("a:album").unwrap(), Some(vec![1, 2, 3]));

    test.store.remove_tracks_under(test.path.as_path()).unwrap();
    assert!(test.store.cover("a:album").unwrap().is_none());
    assert_eq!(
      std::fs::read_dir(test.path.join("covers")).unwrap().count(),
      0
    );
  }
}
