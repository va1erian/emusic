//! The loaded track's waveform overview (see [`crate::waveform`]), decoded on
//! a short-lived worker thread so neither the UI nor playback waits for it.
//!
//! One job runs at a time: starting a track cancels the previous track's job,
//! and a track that is reopened (repeat-one, a restored session) keeps the
//! overview it already has instead of decoding again.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use crossbeam_channel::{Receiver, TryRecvError, bounded};
use tracing::debug;

use super::Player;

/// The overview for one path: decoded, being decoded, or unavailable.
#[derive(Default)]
pub(super) struct Overview {
    /// The track the overview (or the running job) belongs to.
    path: Option<PathBuf>,
    peaks: Option<Arc<[f32]>>,
    pending: Option<Receiver<Option<Arc<[f32]>>>>,
    /// Set to stop the running job; replaced for every new job.
    cancel: Arc<AtomicBool>,
}

impl Drop for Overview {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Player {
    /// The current track's waveform overview, once decoded: peaks in
    /// `0.0..=1.0`, spread evenly over the track's length. `None` while it is
    /// still decoding, or when the format has none (SID, MIDI) or nothing is
    /// loaded.
    pub fn waveform(&self) -> Option<Arc<[f32]>> {
        let current = self.current_path()?;
        let overview = &self.overview;
        (overview.path.as_deref() == Some(current))
            .then(|| overview.peaks.clone())
            .flatten()
    }

    /// Turns waveform overviews on or off (on by default). Decoding reads each
    /// track a second time, which costs on a slow network share, so it can be
    /// turned off: that cancels a running job and drops the current overview;
    /// turning it back on decodes the loaded track's.
    pub fn set_waveform_enabled(&mut self, enabled: bool) {
        if self.waveform_enabled == enabled {
            return;
        }
        self.waveform_enabled = enabled;
        if enabled {
            if let Some(path) = self.current_path().map(Path::to_path_buf) {
                self.request_overview(&path);
            }
        } else {
            // Dropping the overview cancels its job.
            self.overview = Overview::default();
        }
    }

    /// Starts decoding `path`'s overview unless it is already decoded or
    /// decoding (or overviews are off), cancelling the job of any other track.
    pub(super) fn request_overview(&mut self, path: &Path) {
        if !self.waveform_enabled || self.overview.path.as_deref() == Some(path) {
            return;
        }
        // Replacing the overview drops (and so cancels) the previous job.
        let cancel = Arc::new(AtomicBool::new(false));
        self.overview = Overview {
            path: Some(path.to_path_buf()),
            peaks: None,
            pending: None,
            cancel: Arc::clone(&cancel),
        };

        let (tx, rx) = bounded(1);
        let backend = Arc::clone(&self.backend);
        let waker = self.waker.clone();
        let job_path = path.to_path_buf();
        let spawned = thread::Builder::new()
            .name("emusic-player-waveform".to_string())
            .spawn(move || {
                let peaks = match backend.waveform(&job_path, &cancel) {
                    Ok(peaks) => peaks,
                    Err(error) => {
                        debug!(path = %job_path.display(), "no waveform overview: {error}");
                        None
                    }
                };
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let _ = tx.send(peaks.map(Arc::from));
                if let Some(waker) = waker {
                    waker();
                }
            });
        match spawned {
            Ok(_join_handle) => self.overview.pending = Some(rx),
            Err(error) => debug!("waveform worker failed to start: {error}"),
        }
    }

    /// Picks up a finished overview job, without blocking.
    pub(super) fn process_overview(&mut self) {
        let Some(rx) = &self.overview.pending else {
            return;
        };
        match rx.try_recv() {
            Ok(peaks) => {
                self.overview.peaks = peaks;
                self.overview.pending = None;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => self.overview.pending = None,
        }
    }
}
