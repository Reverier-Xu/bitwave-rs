//! Persistent library storage.
//!
//! `redb` holds the catalog and the playlists as a small set of ordered
//! tables. Tracks are keyed by a stable numeric id and indexed by their
//! canonical path, so a rescan updates a file in place instead of forking its
//! identity. Playlist entries are separate `(playlist, position)` rows: the
//! order is data, not a serialized `Vec`, which keeps insertion and removal
//! local and lets a playlist survive a track being pruned from the catalog.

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
const SCAN_ROOTS: TableDefinition<&str, u64> = TableDefinition::new("scan_roots");
const META: TableDefinition<&str, u64> = TableDefinition::new("meta");

const SCHEMA_VERSION: u64 = 1;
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

impl Track {
  /// Artist and album joined for a secondary line; `None` when neither tag is
  /// present.
  pub fn subtitle(&self) -> Option<String> {
    let parts: Vec<&str> = [self.artist.as_deref(), self.album.as_deref()]
      .into_iter()
      .flatten()
      .filter(|part| !part.is_empty())
      .collect();
    if parts.is_empty() {
      None
    } else {
      Some(parts.join(" - "))
    }
  }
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

/// The redb-backed catalog.
pub struct Store {
  db: Database,
}

impl Store {
  pub fn open(path: &Path) -> Result<Self> {
    if let Some(parent) = path.parent() {
      std::fs::create_dir_all(parent)
        .with_context(|| format!("failed to create library directory {}", parent.display()))?;
    }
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
      write.open_table(SCAN_ROOTS)?;
      let mut meta = write.open_table(META)?;
      let version = meta.get(SCHEMA_VERSION_KEY)?.map(|version| version.value());
      match version {
        Some(version) if version != SCHEMA_VERSION => {
          return Err(anyhow!(
            "library schema {version} is newer than this build supports ({SCHEMA_VERSION})"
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
    Ok(Self { db })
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

  pub fn add_scan_root(&self, root: &Path) -> Result<()> {
    let write = self.db.begin_write()?;
    {
      let mut roots = write.open_table(SCAN_ROOTS)?;
      roots.insert(root.to_string_lossy().as_ref(), &(now_secs() as u64))?;
    }
    write.commit()?;
    Ok(())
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
      let mut meta = write.open_table(META)?;
      let mut next_id = meta.get(NEXT_TRACK_ID)?.map(|v| v.value()).unwrap_or(1);
      for track in tracks {
        let existing_id = paths.get(track.path.as_str())?.map(|id| id.value());
        let existing = existing_id
          .and_then(|id| catalog.get(id).ok().flatten())
          .and_then(|bytes| decode::<TrackRecord>(bytes.value()).ok());
        let id = existing
          .as_ref()
          .map(|record| record.id)
          .unwrap_or_else(|| {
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
    write.commit()?;
    Ok(removed)
  }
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
      let store = Store::open(&path.join("library.redb")).unwrap();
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
}
