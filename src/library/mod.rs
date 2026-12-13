//! Persistent media catalog, scan roots, and playlists.
//!
//! The catalog lives in a `redb` database under the platform data directory.
//! Scans, imports, and metadata probing run on the background executor; the
//! entity keeps a materialized [`Snapshot`] for rendering and swaps it in after
//! each completed operation. Playlist order is stored as `(playlist, position)`
//! rows, so it is stable across restarts and independent of the order in which
//! tracks were discovered.

mod covers;
mod scanner;
mod store;

use std::{
  collections::HashMap,
  path::{Path, PathBuf},
  sync::Arc,
};

use anyhow::{Context as _, Result};
pub use covers::CoverMap;
use covers::{COVER_EDGE, CoverCache, CoverImage};
use scanner::ScanEvent;
pub use store::{PlaylistDetail, PlaylistSummary, Snapshot, Track};
use woocraft::gpui::{App, AppContext as _, Context, Entity};

/// One album bucket on the library page: every catalog track that shares an
/// album name, in catalog order.
#[derive(Clone, Debug)]
pub struct Album {
  /// Prefixed, lowercased album name: the grouping key and artwork cache key.
  pub key: String,
  /// The album name as first spelled in the catalog.
  pub title: String,
  /// The most common track artist in the bucket, used as the card subtitle.
  pub artist: Option<String>,
  pub tracks: Vec<Track>,
}

impl Album {
  /// Total running time of the album, ignoring tracks without a duration.
  pub fn duration_secs(&self) -> f64 {
    self
      .tracks
      .iter()
      .filter_map(|track| track.duration_secs)
      .sum()
  }
}

/// Album grouping key prefix. Prefixing keeps an album name from colliding
/// with a track path used as the fallback artwork key.
const ALBUM_KEY_PREFIX: &str = "a:";
/// Artwork fallback for a track without an album tag: one cover per file.
const TRACK_KEY_PREFIX: &str = "t:";

/// The catalog key of one track's album, `None` for a track without an album
/// tag.
pub fn album_key(track: &Track) -> Option<String> {
  let album = track.album.as_deref()?.trim();
  if album.is_empty() {
    None
  } else {
    Some(format!("{ALBUM_KEY_PREFIX}{}", album.to_lowercase()))
  }
}

/// The artwork key of one track: its album when tagged, otherwise the file
/// itself. Both the scanner and the pages go through this one function.
pub fn track_cover_key(track: &Track) -> String {
  album_key(track).unwrap_or_else(|| format!("{TRACK_KEY_PREFIX}{}", track.path.display()))
}

/// The same artwork key from raw metadata, for the scanner and the store.
pub fn cover_key(album: Option<&str>, path: &Path) -> String {
  let album = album.map(str::trim).filter(|album| !album.is_empty());
  match album {
    Some(album) => format!("{ALBUM_KEY_PREFIX}{}", album.to_lowercase()),
    None => format!("{TRACK_KEY_PREFIX}{}", path.display()),
  }
}

/// The catalog's current background activity.
#[derive(Clone, Debug, Default)]
pub enum ScanState {
  #[default]
  Idle,
  Scanning {
    root: PathBuf,
    visited: usize,
    total: usize,
    indexed: usize,
  },
  Importing {
    done: usize,
    total: usize,
  },
  Failed {
    message: String,
  },
}

impl ScanState {
  pub fn is_busy(&self) -> bool {
    matches!(self, Self::Scanning { .. } | Self::Importing { .. })
  }
}

/// Owns the database and the in-memory catalog view.
pub struct Library {
  store: Option<Arc<store::Store>>,
  snapshot: Snapshot,
  albums: Vec<Album>,
  /// Catalog path to its index in `snapshot.tracks`, rebuilt with the snapshot.
  path_index: HashMap<PathBuf, usize>,
  /// Artwork key to candidate files, rebuilt whenever the snapshot changes.
  cover_paths: HashMap<String, Vec<PathBuf>>,
  covers: CoverCache,
  active: Option<PlaylistDetail>,
  scan: ScanState,
  pending_scans: usize,
  error: Option<String>,
  /// Whether the catalog is still being opened on the background executor.
  loading: bool,
  /// Bumped whenever the snapshot (and therefore track metadata) changes.
  revision: u64,
}

impl Library {
  pub fn new(cx: &mut App) -> Entity<Self> {
    let entity = cx.new(|_| {
      let mut library = Self::empty();
      library.loading = true;
      library
    });
    // Opening a catalog with months of artwork takes seconds. Do it off the
    // main thread so the window paints immediately instead of staying black
    // until the database is ready.
    let weak = entity.downgrade();
    cx.spawn(async move |cx| {
      let loaded = cx
        .background_executor()
        .spawn(async move {
          database_path().and_then(|path| {
            let store = store::Store::open(&path)?;
            let snapshot = store.snapshot()?;
            Ok((store, snapshot))
          })
        })
        .await;
      let _ = weak.update(cx, |library, cx| {
        library.loading = false;
        match loaded {
          Ok((store, snapshot)) => {
            library.store = Some(Arc::new(store));
            library.snapshot = snapshot;
            library.refresh_albums();
          }
          Err(error) => {
            tracing::warn!(%error, "failed to open the media library");
            library.error = Some(error.to_string());
          }
        }
        cx.notify();
      });
    })
    .detach();
    entity
  }

  /// Whether the catalog is still loading from disk.
  pub fn is_loading(&self) -> bool {
    self.loading
  }

  /// Changes whenever the catalog's track rows change, so derived views such
  /// as the queue page can cache their materialized metadata.
  pub fn revision(&self) -> u64 {
    self.revision
  }

  fn empty() -> Self {
    Self {
      store: None,
      snapshot: Snapshot::default(),
      albums: Vec::new(),
      path_index: HashMap::new(),
      cover_paths: HashMap::new(),
      covers: CoverCache::default(),
      active: None,
      scan: ScanState::Idle,
      pending_scans: 0,
      error: None,
      loading: false,
      revision: 0,
    }
  }

  pub fn tracks(&self) -> &[Track] {
    &self.snapshot.tracks
  }

  /// The catalog grouped into albums, sorted by album title.
  pub fn albums(&self) -> &[Album] {
    &self.albums
  }

  /// One album bucket by its [`Album::key`].
  pub fn album(&self, key: &str) -> Option<&Album> {
    self.albums.iter().find(|album| album.key == key)
  }

  /// The catalog track for one playable path. The queue stores paths rather
  /// than ids, so the queue page uses this to show titles instead of file
  /// names; a path outside the catalog resolves to `None`.
  pub fn track_for_path(&self, path: &Path) -> Option<&Track> {
    self
      .path_index
      .get(path)
      .and_then(|index| self.snapshot.tracks.get(*index))
  }

  /// Rebuilds the album buckets from the current snapshot. Track album tags do
  /// not change between scans of the same file, so this only runs when the
  /// snapshot itself is replaced.
  fn refresh_albums(&mut self) {
    self.revision = self.revision.wrapping_add(1);
    self.albums = group_albums(&self.snapshot.tracks);
    self.path_index = self
      .snapshot
      .tracks
      .iter()
      .enumerate()
      .map(|(index, track)| (track.path.clone(), index))
      .collect();
    let mut index: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for album in &self.albums {
      index.insert(
        album.key.clone(),
        album
          .tracks
          .iter()
          .take(MAX_COVER_PATHS)
          .map(|track| track.path.clone())
          .collect(),
      );
    }
    for track in &self.snapshot.tracks {
      if album_key(track).is_none() {
        index
          .entry(track_cover_key(track))
          .or_default()
          .push(track.path.clone());
      }
    }
    self.cover_paths = index;
  }

  /// Decoded artwork for the pages. The catalog persists the encoded bytes;
  /// this is only the render cache.
  pub fn cover_map(&self) -> CoverMap {
    self.covers.snapshot()
  }

  /// Requests decoded artwork for the keys a page is about to draw.
  ///
  /// Pages ask only for the cards and rows in the visible range, so the cache
  /// holds the working set instead of trying to decode a whole large library.
  pub fn request_covers(&mut self, keys: Vec<String>, cx: &mut Context<Self>) {
    let Some(store) = self.store.clone() else {
      return;
    };
    let candidates: Vec<(String, Vec<PathBuf>)> = keys
      .into_iter()
      .filter_map(|key| {
        self
          .cover_paths
          .get(&key)
          .map(|paths| (key.clone(), paths.clone()))
      })
      .collect();
    let requests: Vec<(String, Vec<PathBuf>)> = candidates
      .into_iter()
      .filter(|(key, _)| self.covers.begin(key))
      .collect();
    spawn_cover_job(store, requests, cx);
  }

  /// Searches the catalog by title, artist, album, and path. An empty query
  /// returns every track in the catalog's stable order.
  pub fn search(&self, query: &str) -> Vec<Track> {
    self.snapshot.search(query)
  }

  /// Looks up one catalog track by id.
  pub fn track(&self, id: u64) -> Option<Track> {
    self.snapshot.track(id).cloned()
  }

  /// Playable paths for `ids`, in the order requested. Unknown ids are skipped,
  /// so a stale selection can still be handed to the player.
  pub fn paths_for_tracks(&self, ids: &[u64]) -> Vec<PathBuf> {
    self
      .snapshot
      .tracks_by_ids(ids)
      .into_iter()
      .map(|track| track.path)
      .collect()
  }

  /// Playable paths for one playlist, in playlist order.
  pub fn playlist_paths(&self, playlist_id: u64) -> Vec<PathBuf> {
    if let Some(active) = self
      .active
      .as_ref()
      .filter(|active| active.id == playlist_id)
    {
      return active
        .tracks
        .iter()
        .map(|track| track.path.clone())
        .collect();
    }
    let Some(store) = self.store.clone() else {
      return Vec::new();
    };
    match store.playlist(playlist_id) {
      Ok(Some(playlist)) => playlist
        .tracks
        .into_iter()
        .map(|track| track.path)
        .collect(),
      Ok(None) => Vec::new(),
      Err(error) => {
        tracing::warn!(%error, playlist = playlist_id, "failed to load playlist paths");
        Vec::new()
      }
    }
  }

  /// The track ids of one playlist, in playback order.
  pub fn playlist_track_ids(&self, playlist_id: u64) -> Vec<u64> {
    if let Some(active) = self
      .active
      .as_ref()
      .filter(|active| active.id == playlist_id)
    {
      return active.tracks.iter().map(|track| track.id).collect();
    }
    let Some(store) = self.store.clone() else {
      return Vec::new();
    };
    match store.playlist_track_ids(playlist_id) {
      Ok(ids) => ids,
      Err(error) => {
        tracing::warn!(%error, playlist = playlist_id, "failed to load playlist ids");
        Vec::new()
      }
    }
  }

  /// Loads one playlist with its ordered tracks, without changing the active
  /// selection.
  pub fn playlist(&self, id: u64) -> Option<PlaylistDetail> {
    if let Some(active) = self.active.as_ref().filter(|active| active.id == id) {
      return Some(active.clone());
    }
    let store = self.store.clone()?;
    match store.playlist(id) {
      Ok(playlist) => playlist,
      Err(error) => {
        tracing::warn!(%error, playlist = id, "failed to load playlist");
        None
      }
    }
  }

  /// Creates a playlist and fills it with `track_ids` in one step.
  pub fn create_playlist_with_tracks(
    &mut self, name: &str, track_ids: &[u64], cx: &mut Context<Self>,
  ) -> Option<u64> {
    let id = self.create_playlist(name, cx)?;
    self.add_tracks_to_playlist(id, track_ids, cx);
    Some(id)
  }

  pub fn playlists(&self) -> &[PlaylistSummary] {
    &self.snapshot.playlists
  }

  pub fn roots(&self) -> &[PathBuf] {
    &self.snapshot.roots
  }

  pub fn active_playlist(&self) -> Option<&PlaylistDetail> {
    self.active.as_ref()
  }

  pub fn scan_state(&self) -> &ScanState {
    &self.scan
  }

  pub fn error(&self) -> Option<&str> {
    self.error.as_deref()
  }

  /// Creates a playlist, adding a numeric suffix if the name is already in
  /// use. Returns the new id.
  pub fn create_playlist(&mut self, name: &str, cx: &mut Context<Self>) -> Option<u64> {
    let store = self.store.clone()?;
    let name = self.unique_playlist_name(name, None);
    match store.create_playlist(&name) {
      Ok(id) => {
        self.reload(cx);
        Some(id)
      }
      Err(error) => {
        tracing::warn!(%error, "failed to create playlist");
        self.error = Some(error.to_string());
        cx.notify();
        None
      }
    }
  }

  pub fn rename_playlist(&mut self, id: u64, name: &str, cx: &mut Context<Self>) {
    let Some(store) = self.store.clone() else {
      return;
    };
    let name = self.unique_playlist_name(name, Some(id));
    if let Err(error) = store.rename_playlist(id, &name) {
      tracing::warn!(%error, playlist = id, "failed to rename playlist");
      self.error = Some(error.to_string());
    }
    self.reload(cx);
  }

  pub fn delete_playlist(&mut self, id: u64, cx: &mut Context<Self>) {
    let Some(store) = self.store.clone() else {
      return;
    };
    if let Err(error) = store.delete_playlist(id) {
      tracing::warn!(%error, playlist = id, "failed to delete playlist");
      self.error = Some(error.to_string());
    }
    if self
      .active
      .as_ref()
      .is_some_and(|playlist| playlist.id == id)
    {
      self.active = None;
    }
    self.reload(cx);
  }

  pub fn select_playlist(&mut self, id: u64, cx: &mut Context<Self>) {
    let Some(store) = self.store.clone() else {
      return;
    };
    match store.playlist(id) {
      Ok(playlist) => self.active = playlist,
      Err(error) => {
        tracing::warn!(%error, playlist = id, "failed to load playlist");
        self.error = Some(error.to_string());
      }
    }
    cx.notify();
  }

  pub fn remove_playlist_entry(&mut self, playlist_id: u64, position: u64, cx: &mut Context<Self>) {
    let Some(store) = self.store.clone() else {
      return;
    };
    if let Err(error) = store.remove_playlist_entry(playlist_id, position) {
      tracing::warn!(%error, playlist = playlist_id, position, "failed to remove playlist entry");
      self.error = Some(error.to_string());
    }
    self.reload_active(cx);
    self.reload(cx);
  }

  /// Appends catalog tracks to a playlist, skipping duplicates and unknown
  /// ids. Returns how many entries were actually added.
  pub fn add_tracks_to_playlist(
    &mut self, playlist_id: u64, track_ids: &[u64], cx: &mut Context<Self>,
  ) -> usize {
    let Some(store) = self.store.clone() else {
      return 0;
    };
    match store.add_tracks_to_playlist(playlist_id, track_ids) {
      Ok(added) => {
        self.reload_active(cx);
        cx.notify();
        added
      }
      Err(error) => {
        tracing::warn!(%error, playlist = playlist_id, "failed to add playlist entries");
        self.error = Some(error.to_string());
        cx.notify();
        0
      }
    }
  }

  /// Removes one catalog track from a playlist wherever it sits.
  pub fn remove_playlist_track(
    &mut self, playlist_id: u64, track_id: u64, cx: &mut Context<Self>,
  ) -> bool {
    let Some(store) = self.store.clone() else {
      return false;
    };
    match store.remove_playlist_track(playlist_id, track_id) {
      Ok(removed) => {
        self.reload_active(cx);
        cx.notify();
        removed
      }
      Err(error) => {
        tracing::warn!(%error, playlist = playlist_id, track = track_id, "failed to remove track");
        self.error = Some(error.to_string());
        cx.notify();
        false
      }
    }
  }

  /// Moves one playlist entry to another position.
  pub fn move_playlist_entry(
    &mut self, playlist_id: u64, from: u64, to: u64, cx: &mut Context<Self>,
  ) -> bool {
    let Some(store) = self.store.clone() else {
      return false;
    };
    match store.move_playlist_entry(playlist_id, from, to) {
      Ok(moved) => {
        self.reload_active(cx);
        cx.notify();
        moved
      }
      Err(error) => {
        tracing::warn!(%error, playlist = playlist_id, from, to, "failed to move playlist entry");
        self.error = Some(error.to_string());
        cx.notify();
        false
      }
    }
  }

  /// Removes every entry from a playlist. Returns how many were removed.
  pub fn clear_playlist(&mut self, playlist_id: u64, cx: &mut Context<Self>) -> usize {
    let Some(store) = self.store.clone() else {
      return 0;
    };
    match store.clear_playlist(playlist_id) {
      Ok(removed) => {
        self.reload_active(cx);
        cx.notify();
        removed
      }
      Err(error) => {
        tracing::warn!(%error, playlist = playlist_id, "failed to clear playlist");
        self.error = Some(error.to_string());
        cx.notify();
        0
      }
    }
  }

  /// Scans one folder immediately in the background and remembers it as a
  /// root for future rescans.
  pub fn scan_folder(&mut self, root: PathBuf, cx: &mut Context<Self>) {
    if self.scan.is_busy() {
      return;
    }
    let Some(store) = self.store.clone() else {
      return;
    };
    let root = match scanner::canonicalize_root(&root) {
      Ok(root) => root,
      Err(error) => {
        tracing::warn!(%error, path = %root.display(), "failed to resolve media folder");
        self.scan = ScanState::Failed {
          message: error.to_string(),
        };
        cx.notify();
        return;
      }
    };
    if let Err(error) = store.add_scan_root(&root) {
      tracing::warn!(%error, path = %root.display(), "failed to remember scan root");
      self.scan = ScanState::Failed {
        message: error.to_string(),
      };
      cx.notify();
      return;
    }
    self.start_scan(vec![root], cx);
  }

  /// Rescans every remembered root, one after another.
  pub fn rescan_all(&mut self, cx: &mut Context<Self>) {
    if self.scan.is_busy() || self.snapshot.roots.is_empty() {
      return;
    }
    let roots = self.snapshot.roots.clone();
    self.start_scan(roots, cx);
  }

  /// Forgets a scan root and removes the tracks indexed under it, cascading
  /// the removal to every playlist. The folder does not have to exist anymore:
  /// a deleted media folder must still be forgettable.
  pub fn remove_root(&mut self, root: &std::path::Path, cx: &mut Context<Self>) {
    if self.scan.is_busy() {
      return;
    }
    let root = scanner::canonicalize_root(root).unwrap_or_else(|error| {
      tracing::debug!(%error, path = %root.display(), "forgetting an unavailable media folder");
      root.to_path_buf()
    });
    let Some(store) = self.store.clone() else {
      return;
    };
    if let Err(error) = store.remove_scan_root(&root) {
      tracing::warn!(%error, path = %root.display(), "failed to forget scan root");
      self.error = Some(error.to_string());
    }
    if let Err(error) = store.remove_tracks_under(&root) {
      tracing::warn!(%error, path = %root.display(), "failed to remove indexed tracks");
      self.error = Some(error.to_string());
    }
    self.reload(cx);
  }

  fn start_scan(&mut self, roots: Vec<PathBuf>, cx: &mut Context<Self>) {
    let Some(store) = self.store.clone() else {
      return;
    };
    self.pending_scans = roots.len();
    self.scan = ScanState::Scanning {
      root: roots.first().cloned().unwrap_or_default(),
      visited: 0,
      total: 0,
      indexed: 0,
    };
    cx.notify();

    let (events, receiver) = async_channel::unbounded();
    cx.background_executor()
      .spawn(async move {
        for root in roots {
          let root_for_event = root.clone();
          if let Err(error) = scanner::canonicalize_root(&root) {
            tracing::warn!(%error, path = %root.display(), "remembered scan root is unavailable");
            let _ = events
              .send(ScanEvent::Finished {
                root: root_for_event,
                indexed: 0,
                removed: 0,
                errors: 1,
                complete: false,
              })
              .await;
            continue;
          }
          scanner::scan_root(store.clone(), root, events.clone());
        }
      })
      .detach();

    cx.spawn(async move |this, cx| {
      while let Ok(event) = receiver.recv().await {
        if this
          .update(cx, |this, cx| this.on_scan_event(event, cx))
          .is_err()
        {
          return;
        }
      }
    })
    .detach();
  }

  fn on_scan_event(&mut self, event: ScanEvent, cx: &mut Context<Self>) {
    match event {
      ScanEvent::Progress {
        root,
        visited,
        total,
        indexed,
      } => {
        self.scan = ScanState::Scanning {
          root,
          visited,
          total,
          indexed,
        };
        cx.notify();
      }
      ScanEvent::Finished {
        root,
        indexed,
        removed,
        errors,
        complete,
      } => {
        tracing::debug!(
          root = %root.display(),
          indexed,
          removed,
          errors,
          complete,
          "media scan finished"
        );
        self.pending_scans = self.pending_scans.saturating_sub(1);
        if self.pending_scans == 0 {
          self.scan = ScanState::Idle;
          self.covers.clear_missing();
          self.reload(cx);
        }
        cx.notify();
      }
    }
  }

  /// Probes, indexes, and appends a user-picked set of files to a playlist.
  pub fn import_into_playlist(
    &mut self, playlist_id: u64, paths: Vec<PathBuf>, cx: &mut Context<Self>,
  ) {
    if self.scan.is_busy() {
      return;
    }
    let Some(store) = self.store.clone() else {
      return;
    };
    let paths: Vec<PathBuf> = paths
      .into_iter()
      .filter(|path| crate::probe::is_media_file(path))
      .collect();
    if paths.is_empty() {
      return;
    }
    self.scan = ScanState::Importing {
      done: 0,
      total: paths.len(),
    };
    cx.notify();

    let generation = scanner::generation();
    let (events, receiver) = async_channel::unbounded::<ImportEvent>();
    cx.background_executor()
      .spawn(async move {
        let total = paths.len();
        let mut ids = Vec::new();
        let mut batch = Vec::with_capacity(16);
        let mut errors = 0;
        for (done, path) in paths.into_iter().enumerate() {
          match scanner::scan_file(&path) {
            Ok(track) => batch.push(track),
            Err(error) => {
              tracing::debug!(%error, path = %path.display(), "skipping media file during import");
              errors += 1;
            }
          }
          if batch.len() >= 16 {
            match store.upsert_tracks(&batch, generation) {
              Ok(mut imported) => ids.append(&mut imported),
              Err(error) => {
                tracing::warn!(%error, "failed to index imported media");
                errors += batch.len();
              }
            }
            batch.clear();
          }
          let _ = events
            .send(ImportEvent::Progress {
              done: done + 1,
              total,
            })
            .await;
        }
        if !batch.is_empty() {
          match store.upsert_tracks(&batch, generation) {
            Ok(mut imported) => ids.append(&mut imported),
            Err(error) => {
              tracing::warn!(%error, "failed to index imported media");
              errors += batch.len();
            }
          }
        }
        let added = match store.add_tracks_to_playlist(playlist_id, &ids) {
          Ok(added) => added,
          Err(error) => {
            tracing::warn!(%error, playlist = playlist_id, "failed to append imported tracks");
            0
          }
        };
        let snapshot = store.snapshot().ok();
        let _ = added;
        let _ = events
          .send(ImportEvent::Finished { errors, snapshot })
          .await;
      })
      .detach();

    cx.spawn(async move |this, cx| {
      while let Ok(event) = receiver.recv().await {
        if this
          .update(cx, |this, cx| this.on_import_event(event, cx))
          .is_err()
        {
          return;
        }
      }
    })
    .detach();
  }

  fn on_import_event(&mut self, event: ImportEvent, cx: &mut Context<Self>) {
    match event {
      ImportEvent::Progress { done, total } => {
        self.scan = ScanState::Importing { done, total };
        cx.notify();
      }
      ImportEvent::Finished { errors, snapshot } => {
        self.scan = if errors == 0 {
          ScanState::Idle
        } else {
          ScanState::Failed {
            message: format!("{errors} file(s) could not be indexed"),
          }
        };
        if let Some(snapshot) = snapshot {
          self.snapshot = snapshot;
          self.refresh_albums();
          self.covers.clear_missing();
        }
        self.reload_active(cx);
        cx.notify();
      }
    }
  }

  fn reload(&mut self, cx: &mut Context<Self>) {
    let Some(store) = self.store.clone() else {
      return;
    };
    match store.snapshot() {
      Ok(snapshot) => {
        self.snapshot = snapshot;
        self.refresh_albums();
        self.error = None;
      }
      Err(error) => {
        tracing::warn!(%error, "failed to reload the media library");
        self.error = Some(error.to_string());
      }
    }
    self.reload_active(cx);
    cx.notify();
  }

  fn reload_active(&mut self, _cx: &mut Context<Self>) {
    let Some(id) = self.active.as_ref().map(|playlist| playlist.id) else {
      return;
    };
    let Some(store) = self.store.clone() else {
      return;
    };
    match store.playlist(id) {
      Ok(playlist) => self.active = playlist,
      Err(error) => {
        tracing::warn!(%error, playlist = id, "failed to refresh the active playlist");
      }
    }
  }

  fn unique_playlist_name(&self, name: &str, except: Option<u64>) -> String {
    let base = name.trim();
    let base = if base.is_empty() { "Playlist" } else { base };
    let taken = |candidate: &str| {
      self.snapshot.playlists.iter().any(|playlist| {
        Some(playlist.id) != except && playlist.name.eq_ignore_ascii_case(candidate)
      })
    };
    if !taken(base) {
      return base.to_owned();
    }
    let mut index = 2;
    loop {
      let candidate = format!("{base} {index}");
      if !taken(&candidate) {
        return candidate;
      }
      index += 1;
    }
  }
}

/// Buckets catalogue tracks by album name. Tracks without an album tag are
/// left out: the library page lists them under songs, where they still get a
/// row.
fn group_albums(tracks: &[Track]) -> Vec<Album> {
  struct Bucket {
    title: String,
    tracks: Vec<Track>,
    /// Track artists in first-seen order with their occurrence counts.
    artists: Vec<(String, usize)>,
  }

  let mut buckets: HashMap<String, Bucket> = HashMap::new();
  for track in tracks {
    let Some(key) = album_key(track) else {
      continue;
    };
    let title = track.album.as_deref().map(str::trim).unwrap_or_default();
    let bucket = buckets.entry(key.clone()).or_insert_with(|| Bucket {
      title: title.to_owned(),
      tracks: Vec::new(),
      artists: Vec::new(),
    });
    if let Some(artist) = track
      .artist
      .as_deref()
      .map(str::trim)
      .filter(|artist| !artist.is_empty())
    {
      match bucket
        .artists
        .iter_mut()
        .find(|(existing, _)| existing.eq_ignore_ascii_case(artist))
      {
        Some((_, count)) => *count += 1,
        None => bucket.artists.push((artist.to_owned(), 1)),
      }
    }
    bucket.tracks.push(track.clone());
  }

  let mut albums: Vec<Album> = buckets
    .into_iter()
    .map(|(key, bucket)| {
      // The most frequent artist wins; ties keep the first seen, so the
      // subtitle of a compilation is stable.
      let mut artist = None;
      let mut best = 0;
      for (name, count) in bucket.artists {
        if count > best {
          best = count;
          artist = Some(name);
        }
      }
      Album {
        key,
        title: bucket.title,
        artist,
        tracks: bucket.tracks,
      }
    })
    .collect();
  albums.sort_by(|left, right| {
    left
      .title
      .to_lowercase()
      .cmp(&right.title.to_lowercase())
      .then_with(|| left.key.cmp(&right.key))
  });
  albums
}

/// Runs one artwork batch on the background executor.
///
/// The cache already marked every key as pending; the job turns each into a
/// decoded image from the cache file or, when that file is gone, from the
/// media file once, and installs it on the library entity.
fn spawn_cover_job(
  store: Arc<store::Store>, requests: Vec<(String, Vec<PathBuf>)>, cx: &mut Context<Library>,
) {
  if requests.is_empty() {
    return;
  }
  let (events, receiver) = async_channel::unbounded();
  cx.background_executor()
    .spawn(async move {
      for (key, paths) in requests {
        let mut known_absent = false;
        let mut bytes = match store.cover(&key) {
          Ok(Some(bytes)) if !bytes.is_empty() => Some(bytes),
          Ok(Some(_)) => {
            known_absent = true;
            None
          }
          Ok(None) => None,
          Err(error) => {
            tracing::warn!(%error, key, "failed to read catalog artwork");
            None
          }
        };
        if bytes.is_none() && !known_absent {
          bytes = paths.iter().find_map(|path| scanner::extract_cover(path));
          match &bytes {
            Some(bytes) => {
              if let Err(error) = store.put_cover(&key, bytes) {
                tracing::warn!(%error, key, "failed to persist catalog artwork");
              }
            }
            None => {
              if let Err(error) = store.mark_cover_absent(&key) {
                tracing::warn!(%error, key, "failed to record missing artwork");
              }
            }
          }
        }
        let image = match bytes {
          Some(bytes) => {
            let decoded = crate::media::decode_artwork_scaled(&bytes, COVER_EDGE);
            if decoded.is_none() {
              tracing::debug!(%key, bytes = bytes.len(), "catalog artwork could not be decoded");
            }
            decoded
          }
          None => None,
        };
        if events.send(CoverEvent { key, image }).await.is_err() {
          return;
        }
      }
    })
    .detach();

  cx.spawn(async move |this, cx| {
    while let Ok(event) = receiver.recv().await {
      if this
        .update(cx, |this, cx| {
          this.covers.finish(event.key, event.image);
          cx.notify();
        })
        .is_err()
      {
        return;
      }
    }
  })
  .detach();
}

/// How many files of one album the legacy artwork backfill may open before it
/// gives up and leaves the placeholder.
const MAX_COVER_PATHS: usize = 6;

/// One finished artwork decode from the background job.
struct CoverEvent {
  key: String,
  image: CoverImage,
}

enum ImportEvent {
  Progress {
    done: usize,
    total: usize,
  },
  Finished {
    errors: usize,
    snapshot: Option<Snapshot>,
  },
}

fn database_path() -> Result<PathBuf> {
  let directory = data_directory().context("no writable data directory is available")?;
  Ok(directory.join("library.redb"))
}

#[cfg(target_os = "windows")]
fn data_directory() -> Option<PathBuf> {
  std::env::var_os("APPDATA").map(|base| PathBuf::from(base).join("Bit Wave"))
}

#[cfg(target_os = "macos")]
fn data_directory() -> Option<PathBuf> {
  std::env::var_os("HOME").map(|base| {
    PathBuf::from(base)
      .join("Library")
      .join("Application Support")
      .join("Bit Wave")
  })
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn data_directory() -> Option<PathBuf> {
  std::env::var_os("XDG_DATA_HOME")
    .map(PathBuf::from)
    .filter(|path| !path.as_os_str().is_empty())
    .or_else(|| {
      std::env::var_os("HOME").map(|base| PathBuf::from(base).join(".local").join("share"))
    })
    .map(|base| base.join("bitwave"))
}

#[cfg(test)]
mod tests {
  use std::path::PathBuf;

  use super::{Track, album_key, group_albums, track_cover_key};

  fn track(id: u64, title: &str, artist: Option<&str>, album: Option<&str>) -> Track {
    Track {
      id,
      path: PathBuf::from(format!("/media/{id}.flac")),
      title: title.to_owned(),
      artist: artist.map(str::to_owned),
      album: album.map(str::to_owned),
      duration_secs: Some(60.0),
    }
  }

  #[test]
  fn groups_tracks_by_album_name() {
    let tracks = [
      track(1, "One", Some("Nova"), Some("First Light")),
      track(2, "Two", Some("Nova"), Some("first light")),
      track(3, "Three", Some("Orbit"), Some("Second Wind")),
      track(4, "Loose", Some("Orbit"), None),
    ];
    let albums = group_albums(&tracks);
    assert_eq!(albums.len(), 2);
    assert_eq!(albums[0].title, "First Light");
    assert_eq!(albums[0].tracks.len(), 2);
    assert_eq!(albums[0].duration_secs(), 120.0);
    assert_eq!(albums[1].title, "Second Wind");
    // A track without an album tag only appears under songs.
    assert!(
      albums
        .iter()
        .all(|album| album.tracks.len() == 1 || album.key == "a:first light")
    );
  }

  #[test]
  fn album_artist_is_the_most_common_track_artist() {
    let tracks = [
      track(1, "One", Some("Guest"), Some("Compilation")),
      track(2, "Two", Some("Host"), Some("Compilation")),
      track(3, "Three", Some("Host"), Some("Compilation")),
    ];
    let albums = group_albums(&tracks);
    assert_eq!(albums[0].artist.as_deref(), Some("Host"));
  }

  #[test]
  fn albums_sort_case_insensitively() {
    let tracks = [
      track(1, "One", None, Some("beta")),
      track(2, "Two", None, Some("Alpha")),
    ];
    let albums = group_albums(&tracks);
    assert_eq!(
      albums
        .iter()
        .map(|album| album.title.as_str())
        .collect::<Vec<_>>(),
      ["Alpha", "beta"]
    );
  }

  #[test]
  fn artwork_keys_are_scoped_by_album_or_file() {
    let tagged = track(1, "One", None, Some("  First Light  "));
    assert_eq!(album_key(&tagged).as_deref(), Some("a:first light"));
    assert_eq!(track_cover_key(&tagged), "a:first light");

    let loose = track(2, "Two", None, None);
    assert_eq!(album_key(&loose), None);
    assert_eq!(track_cover_key(&loose), "t:/media/2.flac");
  }
}
