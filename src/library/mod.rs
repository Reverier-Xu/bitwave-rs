//! Persistent media catalog, scan roots, and playlists.
//!
//! The catalog lives in a `redb` database under the platform data directory.
//! Scans, imports, and metadata probing run on the background executor; the
//! entity keeps a materialized [`Snapshot`] for rendering and swaps it in after
//! each completed operation. Playlist order is stored as `(playlist, position)`
//! rows, so it is stable across restarts and independent of the order in which
//! tracks were discovered.

mod scanner;
mod store;

use std::{path::PathBuf, sync::Arc};

use anyhow::{Context as _, Result};
pub use scanner::MEDIA_EXTENSIONS;
use scanner::ScanEvent;
pub use store::{PlaylistDetail, PlaylistSummary, Snapshot, Track};
use woocraft::gpui::{App, AppContext as _, Context, Entity};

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
  active: Option<PlaylistDetail>,
  scan: ScanState,
  pending_scans: usize,
  error: Option<String>,
}

impl Library {
  pub fn new(cx: &mut App) -> Entity<Self> {
    cx.new(|_| {
      let mut library = Self::empty();
      match database_path().and_then(|path| {
        let store = store::Store::open(&path)?;
        let snapshot = store.snapshot()?;
        Ok((store, snapshot))
      }) {
        Ok((store, snapshot)) => {
          library.store = Some(Arc::new(store));
          library.snapshot = snapshot;
        }
        Err(error) => {
          tracing::warn!(%error, "failed to open the media library");
          library.error = Some(error.to_string());
        }
      }
      library
    })
  }

  fn empty() -> Self {
    Self {
      store: None,
      snapshot: Snapshot::default(),
      active: None,
      scan: ScanState::Idle,
      pending_scans: 0,
      error: None,
    }
  }

  pub fn tracks(&self) -> &[Track] {
    &self.snapshot.tracks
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
      .filter(|path| scanner::is_media_file(path))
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
