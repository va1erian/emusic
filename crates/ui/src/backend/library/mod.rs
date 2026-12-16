//! Real library backend: SQLite store + in-memory index + scanner + watcher
//! + stats, all behind the app's [`LibraryDataSource`] trait.
//!
//! All file I/O and database work happens on background threads (opening the
//! store is a small local-disk operation done once at startup); the UI thread
//! only swaps in completed snapshots and applies in-memory play records. This
//! keeps the app responsive even when the library lives on a mapped network
//! drive, where directory walks and tag reads are slow.

pub(crate) mod auto_tag;
pub(crate) mod folders;
pub(crate) mod loader;
pub(crate) mod playlists;
pub(crate) mod remote;
pub(crate) mod scan;
pub(crate) mod source;
pub(crate) mod star_sync;
pub(crate) mod stats;
pub(crate) mod tag_edit;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

use emusic_library::stats::StatsRecorder;
use emusic_library::tags::{EditOutcome, EditRequest};
use emusic_library::watch::{WatchEvent, Watcher};
use emusic_library::{Folder, Store, TrackId};
use emusic_metadata::MusicBrainzProvider;
use tracing::{info, warn};

use crate::backend::PlayMessage;
use crate::library_api::{
    AlbumInfo, ArtistInfo, AutoTagOutcome, AutoTagRequest, AutoTagStatus, DatabaseInfo,
    DirNodeInfo, FolderInfo, GenreInfo, HistoryEntry, LibraryDataSource, PlaylistInfo,
    PlaylistItem, StatsWindow, TrackInfo,
};
use crate::waker::{Waker as _, WakerHandle};

use scan::ScanHandle;
use source::Snapshot;

/// Sends an [`Update`] to the UI thread and wakes the frontend, so a message
/// posted by a background worker is drained on the next tick instead of
/// waiting for the user to interact with the window (#284).
#[derive(Clone)]
pub(crate) struct Updates {
    tx: Sender<Update>,
    waker: WakerHandle,
}

impl Updates {
    /// Wraps `tx`, waking `waker` after each successful send.
    fn new(tx: Sender<Update>, waker: WakerHandle) -> Self {
        Self { tx, waker }
    }

    /// An `Updates` that wakes nothing, for tests outside this module.
    #[cfg(test)]
    pub(crate) fn for_tests(tx: Sender<Update>) -> Self {
        Self::new(tx, WakerHandle::default())
    }

    /// Sends `update` and wakes the UI. Mirrors [`Sender::send`].
    pub(crate) fn send(&self, update: Update) -> Result<(), std::sync::mpsc::SendError<Update>> {
        let result = self.tx.send(update);
        if result.is_ok() {
            self.waker.wake();
        }
        result
    }
}

/// Messages sent from background threads to the UI-owning backend.
pub(crate) enum Update {
    /// A freshly built, UI-ready snapshot to swap in. Boxed to keep this
    /// small, frequently-created channel message compact.
    Snapshot(Box<Snapshot>),
    /// A progress line for the status bar; empty clears it.
    Status(String),
    /// The remote network indicator (#391): a status line kept separately from
    /// the scan/auto-tag progress so a scan finishing cannot clear it.
    Network(Option<String>),
    /// A scan with this id finished; clears the scanning state if it is still
    /// the current one (an older scan's completion is ignored).
    ScanFinished(u64),
    /// The outcomes of one completed tag-edit batch, held for the UI to drain
    /// via [`LibraryDataSource::take_tag_edit_results`].
    TagEdits(Vec<EditOutcome>),
    /// One completed online auto-tag lookup, held for the UI to drain via
    /// [`LibraryDataSource::take_auto_tag_results`].
    AutoTag(AutoTagOutcome),
    /// The debounce after a star change elapsed: sync the remote servers so
    /// the change is pushed (#516).
    StarSyncDue,
}

/// [`LibraryDataSource`] implementation backed by `emusic-library`.
pub struct LibraryBackend {
    /// Shared with the scanner writer thread and the stats recorder.
    store: Arc<Mutex<Store>>,
    snapshot: Snapshot,
    folders: Vec<Folder>,
    /// Enabled roots the last scan covered, so adding a folder later triggers
    /// a scan without rescanning the whole library on every settings tick.
    scanned_roots: Vec<PathBuf>,
    updates: Receiver<Update>,
    update_tx: Updates,
    watch_events: Receiver<WatchEvent>,
    play_messages: Receiver<PlayMessage>,
    play_message_tx: Sender<PlayMessage>,
    stats_recorder: StatsRecorder,
    watcher: Option<Watcher>,
    status: Option<String>,
    /// Remote network indicator text (#391), independent of `status`.
    network: Option<String>,
    loader_started: bool,
    /// Id handed to the next scan; makes stale `ScanFinished` messages
    /// detectable.
    next_scan_id: u64,
    /// The scan currently running (cancel handle + id), if any.
    active_scan: Option<ScanHandle>,
    /// Completed tag-edit outcomes waiting for the UI to drain them.
    tag_edit_results: Vec<EditOutcome>,
    /// The online metadata provider, the lookup in flight and its outcomes
    /// (#208).
    auto_tag: auto_tag::AutoTagState,
    /// Shared with the player backend; used to read tracker module tags
    /// during scans. `None` when BASS failed to initialize, in which case
    /// modules are counted but skipped (see [`emusic_library::scanner`]).
    bass: Option<Arc<bass::Bass>>,
    /// Remote-server sync state and worker (#391).
    remote: remote::RemoteState,
    /// Live server list shared with the playback backend so a remote cache
    /// path can be resolved to its server URL (#391).
    remote_registry: crate::remote::RemoteRegistry,
    /// When set, snapshots include only tracks under the remote cache root
    /// (#391), so the local library is hidden without deleting it.
    server_only: bool,
    /// The database file, cached at construction so the Database info dialog
    /// never needs the store lock.
    db_path: Option<PathBuf>,
    /// When the last scan finished in this session.
    last_scan: Option<std::time::SystemTime>,
    /// Cheap change signal exposed through [`LibraryDataSource::revision`]
    /// (#104), bumped whenever the snapshot or one of its in-memory mirrors
    /// changes.
    revision: u64,
    /// The user playlists, mirrored from the store (#473).
    playlists: playlists::PlaylistCache,
    /// Schedules a remote sync shortly after a star change (#516).
    star_sync: star_sync::debounce::StarSyncDebouncer,
}

impl Default for LibraryBackend {
    fn default() -> Self {
        Self::new(None, WakerHandle::default())
    }
}

impl LibraryBackend {
    /// Opens the default store (`%LOCALAPPDATA%\emusic\library.db`), falling
    /// back to an in-memory store if the default path is unavailable.
    ///
    /// `bass` is the instance shared with the player, used to read tracker
    /// module tags during scans; pass `None` when BASS is unavailable.
    /// `waker` wakes the frontend when background work posts an update.
    pub fn new(bass: Option<Arc<bass::Bass>>, waker: WakerHandle) -> Self {
        let store = match Store::open_default() {
            Ok(store) => {
                info!("opened library store");
                store
            }
            Err(err) => {
                warn!(%err, "could not open library store; using an in-memory store");
                Store::open_in_memory().expect("in-memory store always opens")
            }
        };
        Self::with_store(store, bass, waker)
    }

    /// Creates a backend around an existing store. Useful in tests.
    pub fn with_store(store: Store, bass: Option<Arc<bass::Bass>>, waker: WakerHandle) -> Self {
        let db_path = store.path().map(Path::to_path_buf);
        let playlists = playlists::PlaylistCache::load(&store);
        let store = Arc::new(Mutex::new(store));
        let stats_recorder = StatsRecorder::spawn(store.clone());

        let (update_tx, updates) = std::sync::mpsc::channel();
        let update_tx = Updates::new(update_tx, waker);
        let (watch_tx, watch_events) = std::sync::mpsc::channel();
        let (play_message_tx, play_messages) = std::sync::mpsc::channel();

        let watcher = match Watcher::new(Default::default(), watch_tx) {
            Ok(watcher) => Some(watcher),
            Err(err) => {
                warn!(%err, "folder watcher failed to start; file changes will not be detected");
                None
            }
        };

        Self {
            store,
            snapshot: Snapshot::default(),
            folders: Vec::new(),
            scanned_roots: Vec::new(),
            updates,
            update_tx,
            watch_events,
            play_messages,
            play_message_tx,
            stats_recorder,
            watcher,
            status: None,
            network: None,
            loader_started: false,
            next_scan_id: 0,
            active_scan: None,
            tag_edit_results: Vec::new(),
            auto_tag: auto_tag::AutoTagState::new(Arc::new(MusicBrainzProvider::new())),
            bass,
            remote: remote::RemoteState::new(),
            remote_registry: crate::remote::RemoteRegistry::new(),
            server_only: false,
            db_path,
            last_scan: None,
            revision: 0,
            playlists,
            star_sync: star_sync::debounce::StarSyncDebouncer::new(
                star_sync::debounce::STAR_SYNC_DELAY,
            ),
        }
    }

    /// Signals that the data exposed through [`LibraryDataSource`] changed, so
    /// views caching derived lists rebuild (#104).
    fn mark_changed(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    /// Sender the player adapter uses to report track starts and finishes.
    pub(crate) fn play_message_tx(&self) -> Sender<PlayMessage> {
        self.play_message_tx.clone()
    }

    /// The live remote-server registry, shared with the playback backend so a
    /// remote cache path can be resolved to its server URL (#391).
    pub(crate) fn remote_registry(&self) -> crate::remote::RemoteRegistry {
        self.remote_registry.clone()
    }

    /// A handle the playback decorator can use to post status lines (the
    /// network indicator) to the same channel the scanner uses (#391).
    pub(crate) fn updates_handle(&self) -> Updates {
        self.update_tx.clone()
    }

    /// The path filter applied when building snapshots in server-only mode:
    /// the remote cache root, or `None` to include everything.
    pub(crate) fn only_root(&self) -> Option<PathBuf> {
        if self.server_only {
            self.remote.cache_root()
        } else {
            None
        }
    }

    /// Deletes every remote row stored for `server_ids`, used when a server is
    /// unpaired (#391).
    fn forget_servers(&self, server_ids: &[String]) -> emusic_library::Result<()> {
        match private_store(&self.store) {
            Some(mut store) => forget_servers_in(&mut store, server_ids),
            None => {
                let mut guard = self
                    .store
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                forget_servers_in(&mut guard, server_ids)
            }
        }
    }

    /// Replaces the metadata provider, so tests can drive the worker without a
    /// network.
    #[cfg(test)]
    pub(crate) fn set_auto_tag_provider(&mut self, provider: Arc<dyn emusic_metadata::Provider>) {
        self.auto_tag.set_provider(provider);
    }

    /// Writes a just-started play's history row and mirrors it into the
    /// snapshot, so the History view shows the track immediately.
    ///
    /// The store write is synchronous (an indexed lookup plus one insert,
    /// like the other user-action store calls) because the snapshot needs
    /// the assigned row id right away for "remove entry".
    fn begin_play(&mut self, path: &Path, started_at: i64) {
        let assigned = {
            let mut store = self
                .store
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let track_id = match store.resolve_track_id(path) {
                Ok(Some(track_id)) => track_id,
                Ok(None) => {
                    warn!(path = %path.display(), "no library track for started path, dropping record");
                    return;
                }
                Err(err) => {
                    warn!(%err, "failed to resolve started path");
                    return;
                }
            };
            match store.begin_play(track_id, started_at) {
                Ok(play_id) => Some((track_id.0 as u64, play_id)),
                Err(err) => {
                    warn!(%err, "failed to record started play");
                    None
                }
            }
        };
        if let Some((track_id, play_id)) = assigned {
            self.snapshot
                .record_play_started(track_id, play_id, started_at);
            self.mark_changed();
        }
    }
}

impl LibraryDataSource for LibraryBackend {
    fn tracks(&self) -> &[TrackInfo] {
        &self.snapshot.tracks
    }

    fn albums(&self) -> &[AlbumInfo] {
        &self.snapshot.albums
    }

    fn artists(&self) -> &[ArtistInfo] {
        &self.snapshot.artists
    }

    fn genres(&self) -> &[GenreInfo] {
        &self.snapshot.genres
    }

    fn folders(&self) -> &[FolderInfo] {
        &self.snapshot.folders
    }

    fn dir_tree(&self) -> &[DirNodeInfo] {
        &self.snapshot.dirs
    }

    fn history(&self) -> &[HistoryEntry] {
        &self.snapshot.history
    }

    fn most_played(&self, window: StatsWindow) -> &[TrackInfo] {
        self.snapshot.most_played(window)
    }

    fn revision(&self) -> Option<u64> {
        Some(self.revision)
    }

    fn remove_history_entry(&mut self, id: i64) {
        {
            let store = self
                .store
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Err(err) = store.delete_play(id) {
                warn!(%err, "failed to remove history entry");
            }
        }
        self.snapshot.remove_history(id);
        self.mark_changed();
    }

    fn clear_history(&mut self) {
        {
            let store = self
                .store
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Err(err) = store.clear_plays() {
                warn!(%err, "failed to clear history");
            }
        }
        self.snapshot.clear_history();
        self.mark_changed();
    }

    fn set_starred(&mut self, id: u64, starred: bool) {
        {
            let store = self
                .store
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Err(err) = store.set_starred(TrackId(id as i64), starred) {
                warn!(%err, "failed to update starred state");
            }
        }
        self.snapshot.set_starred(id, starred);
        self.mark_changed();
        if !self.remote.servers().is_empty() {
            self.star_sync.poke(&self.update_tx);
        }
    }

    fn remote_cache_root(&self) -> Option<PathBuf> {
        self.remote.cache_root()
    }

    fn playlists(&self) -> &[PlaylistInfo] {
        self.playlists.infos()
    }

    fn playlist_items(&self, id: u64) -> &[PlaylistItem] {
        self.playlists.items(id)
    }

    fn create_playlist(&mut self, name: &str) -> Option<u64> {
        let created_at = source::unix_now();
        self.write_playlists("create playlist", |store| {
            store.create_playlist(name, created_at)
        })
        .map(|id| id.0 as u64)
    }

    fn rename_playlist(&mut self, id: u64, name: &str) {
        self.write_playlists("rename playlist", |store| {
            store.rename_playlist(playlists::playlist_id(id), name)
        });
    }

    fn delete_playlist(&mut self, id: u64) {
        self.write_playlists("delete playlist", |store| {
            store.delete_playlist(playlists::playlist_id(id))
        });
    }

    fn add_to_playlist(&mut self, id: u64, tracks: &[u64]) {
        let tracks = playlists::track_ids(tracks);
        self.write_playlists("add to playlist", |store| {
            store.add_to_playlist(playlists::playlist_id(id), &tracks)
        });
    }

    fn remove_from_playlist(&mut self, id: u64, entries: &[i64]) {
        self.write_playlists("remove from playlist", |store| {
            store.remove_playlist_entries(playlists::playlist_id(id), entries)
        });
    }

    fn move_in_playlist(&mut self, id: u64, entries: &[i64], to: usize) {
        self.write_playlists("reorder playlist", |store| {
            store.move_playlist_entries(playlists::playlist_id(id), entries, to)
        });
    }

    fn request_tag_edits(&mut self, requests: Vec<EditRequest>) {
        if requests.is_empty() {
            return;
        }
        info!(count = requests.len(), "tag edit batch requested");
        tag_edit::spawn(
            self.store.clone(),
            self.folders.clone(),
            requests,
            self.update_tx.clone(),
            self.only_root(),
        );
    }

    fn take_tag_edit_results(&mut self) -> Vec<EditOutcome> {
        std::mem::take(&mut self.tag_edit_results)
    }

    fn request_auto_tag(&mut self, request: AutoTagRequest) {
        self.auto_tag.request(request, self.update_tx.clone());
    }

    fn take_auto_tag_results(&mut self) -> Vec<AutoTagOutcome> {
        self.auto_tag.take_results()
    }

    fn auto_tag_status(&self) -> Option<AutoTagStatus> {
        self.auto_tag.status()
    }

    fn cancel_auto_tag(&mut self) {
        self.auto_tag.cancel();
    }

    fn tick(&mut self) {
        while let Ok(update) = self.updates.try_recv() {
            match update {
                Update::Snapshot(snapshot) => {
                    self.snapshot = *snapshot;
                    self.reload_playlists();
                    self.mark_changed();
                }
                Update::Status(text) => {
                    self.status = if text.is_empty() { None } else { Some(text) };
                }
                Update::Network(text) => {
                    self.network = text.filter(|text| !text.is_empty());
                }
                Update::ScanFinished(id) => {
                    if self.active_scan.as_ref().is_some_and(|scan| scan.id == id) {
                        self.active_scan = None;
                        self.last_scan = Some(std::time::SystemTime::now());
                    }
                }
                Update::TagEdits(outcomes) => self.tag_edit_results.extend(outcomes),
                Update::AutoTag(outcome) => self.auto_tag.handle_outcome(outcome),
                Update::StarSyncDue => self.sync_remote(),
            }
        }

        while let Ok(event) = self.watch_events.try_recv() {
            match event {
                WatchEvent::ScanRequested { paths } => {
                    info!(count = paths.len(), "library watch triggered rescan");
                    let handle = self.begin_scan();
                    scan::spawn(
                        self.store.clone(),
                        self.folders.clone(),
                        paths,
                        self.update_tx.clone(),
                        handle,
                        Vec::new(),
                        self.bass.clone(),
                        self.only_root(),
                        scan::Refresh::IfChanged,
                    );
                }
            }
        }

        while let Ok(message) = self.play_messages.try_recv() {
            match message {
                PlayMessage::Started { path, started_at } => {
                    self.begin_play(&path, started_at);
                }
                PlayMessage::Finished(record) => {
                    self.stats_recorder.record(record.clone());
                    self.snapshot.record_play_finished(&record);
                    self.mark_changed();
                }
            }
        }

        while let Some(path) = crate::folder_picker::try_recv() {
            info!(path = %path.display(), "folder chosen via picker");
            let mut folders: Vec<PathBuf> = self
                .folders
                .iter()
                .map(|folder| folder.path.clone())
                .collect();
            if !folders.contains(&path) {
                folders.push(path);
            }
            self.apply_folders(&folders);
        }
    }

    fn set_folders(&mut self, folders: &[PathBuf]) {
        self.apply_folders(folders);
    }

    fn set_remote_servers(&mut self, servers: &[crate::remote::RemoteServer]) {
        let removed: Vec<String> = self
            .remote
            .servers()
            .iter()
            .map(|server| server.id.clone())
            .filter(|id| !servers.iter().any(|server| &server.id == id))
            .collect();
        self.remote.set_servers(servers);
        self.remote_registry.replace(servers);
        if !removed.is_empty() {
            if let Err(err) = self.forget_servers(&removed) {
                warn!(%err, "failed to remove unpaired server tracks");
            }
            self.remote.forget(&removed);
        }
        self.remote.spawn_sync(
            self.store.clone(),
            self.folders.clone(),
            self.update_tx.clone(),
            self.only_root(),
        );
    }

    fn sync_remote(&mut self) {
        self.remote.spawn_sync(
            self.store.clone(),
            self.folders.clone(),
            self.update_tx.clone(),
            self.only_root(),
        );
    }

    fn set_server_only(&mut self, on: bool) {
        if self.server_only == on {
            return;
        }
        self.server_only = on;
        // Rebuild the snapshot with (or without) the remote-cache filter,
        // without rescanning or touching the store's rows.
        if self.loader_started {
            loader::spawn(
                self.store.clone(),
                self.folders.clone(),
                self.update_tx.clone(),
                None,
                self.bass.clone(),
                self.only_root(),
            );
        }
    }

    fn remote_status(&self) -> Option<String> {
        self.remote.status()
    }

    fn network_activity(&self) -> Option<String> {
        self.network.clone()
    }

    fn rescan(&mut self) {
        let roots = enabled_roots(&self.folders);
        if roots.is_empty() {
            info!("rescan skipped: no enabled library folders");
            return;
        }
        info!(folders = roots.len(), "on-demand library rescan requested");
        let handle = self.begin_scan();
        scan::spawn(
            self.store.clone(),
            self.folders.clone(),
            roots,
            self.update_tx.clone(),
            handle,
            Vec::new(),
            self.bass.clone(),
            self.only_root(),
            scan::Refresh::IfChanged,
        );
    }

    fn database_info(&self) -> DatabaseInfo {
        DatabaseInfo {
            size_bytes: self
                .db_path
                .as_ref()
                .and_then(|path| std::fs::metadata(path).ok())
                .map(|meta| meta.len()),
            path: self.db_path.clone(),
            last_scan: self.last_scan,
        }
    }

    fn cancel_scan(&mut self) {
        if let Some(handle) = &self.active_scan {
            info!("library scan cancellation requested");
            handle.cancel.cancel();
        }
    }

    fn is_scanning(&self) -> bool {
        self.active_scan.is_some()
    }

    fn status_text(&self) -> Option<String> {
        self.status.clone()
    }
}

impl Drop for LibraryBackend {
    fn drop(&mut self) {
        if let Some(watcher) = self.watcher.take()
            && let Err(err) = watcher.shutdown()
        {
            warn!(%err, "folder watcher did not shut down cleanly");
        }
        // Ensure queued play records are written before the recorder's
        // writer thread is joined by dropping the field.
        self.stats_recorder.flush();
    }
}

/// Roots that should be scanned and watched: enabled folders.
///
/// The settings UI (#19) adds and removes whole folders; per-folder
/// enable/watch toggles are not exposed yet, so every enabled folder is
/// watched and changes on a mapped drive are picked up, including by the
/// watcher's remote-root polling.
pub(crate) fn enabled_roots(folders: &[Folder]) -> Vec<PathBuf> {
    folders
        .iter()
        .filter(|folder| folder.enabled)
        .map(|folder| folder.path.clone())
        .collect()
}

/// Scanner options reused for startup and watch-driven scans.
///
/// `bass` is the instance shared with the player backend
/// ([`emusic_player::BassBackend`] holds a clone too); when `None` (BASS
/// failed to initialize) module files are still counted but skipped during
/// scanning, while streamed formats keep getting their tags read by lofty.
pub(crate) fn scan_options(bass: Option<Arc<bass::Bass>>) -> emusic_library::scanner::ScanOptions {
    emusic_library::scanner::ScanOptions {
        bass,
        ..Default::default()
    }
}

/// Deletes every remote row stored for each server id and its starred-sync
/// base (unpair, #391, #516).
fn forget_servers_in(store: &mut Store, server_ids: &[String]) -> emusic_library::Result<()> {
    for id in server_ids {
        let tracks: Vec<String> = store.remote_track_ids(id)?.into_iter().collect();
        store.delete_remote_tracks(id, &tracks)?;
        store.forget_starred_base(id)?;
    }
    Ok(())
}

/// Opens a private connection to the same database file as the shared store,
/// if there is one.
///
/// The shared lock is held only for the `open_second` call itself, never
/// while a background worker reads or writes, so UI reads never wait behind
/// it. Returns `None` for an in-memory store (there is no file to reopen),
/// which callers handle by falling back to the shared connection.
pub(crate) fn private_store(store: &Arc<Mutex<Store>>) -> Option<Store> {
    let shared = store
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    shared.open_second().ok()
}

#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
