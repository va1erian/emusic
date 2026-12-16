//! UI-facing player trait.
//!
//! Real audio backends (built on `crates/player` / `crates/bass`) and the
//! mock backend from #32 both implement [`PlayerApi`]. The shell only talks
//! to this trait, so it can be wired to a real player later without
//! touching panel/view code.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use emusic_player::QueueSnapshot;
use emusic_player::tracker::TrackerSettings;
use serde::{Deserialize, Serialize};

/// Repeat behaviour for the queue.
///
/// Serialized (lowercase, e.g. `off`) for the config file (#8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

impl RepeatMode {
    /// Cycles to the next mode, for a single "repeat" toolbar button.
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }
}

/// Coarse transport state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaybackStatus {
    #[default]
    Stopped,
    Playing,
    Paused,
}

/// Minimal description of the track currently loaded in the player.
///
/// This intentionally does not depend on `emusic-core::Track` (not merged
/// yet); it is small and local, and can be replaced with a reference/handle
/// to a real track once the `core` crate lands.
#[derive(Debug, Clone, Default)]
pub struct NowPlayingInfo {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Full path to the source file, used to look up richer metadata in the
    /// library and to load artwork.
    pub path: String,
    pub duration: Duration,
}

/// Live tracker-module metadata, returned by [`PlayerApi::module_info`].
///
/// Only tracker formats (MOD/XM/IT/S3M and friends) expose this; streamed
/// audio returns `None`.
#[derive(Debug, Clone, Default)]
pub struct ModuleInfo {
    pub name: String,
    pub format: String,
    pub channels: u32,
    pub orders: u32,
    pub current_order: u32,
    pub current_row: u32,
    pub message: String,
    pub instruments: Vec<String>,
    pub samples: Vec<String>,
}

/// A track's subsong/subtune selector state, returned by
/// [`PlayerApi::subsong`].
///
/// Only formats that carry more than one tune in a file expose this; the
/// now-playing panel shows the selector only when `count > 1`. Formats that
/// carry a single tune may still report `count == 1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubsongInfo {
    /// The subsong/subtune currently playing (`1`-based).
    pub current: u16,
    /// How many the track contains (`>= 1`).
    pub count: u16,
}

/// One entry in the upcoming queue, shown in the right panel.
#[derive(Debug, Clone, Default)]
pub struct QueueEntry {
    pub title: String,
    pub artist: String,
}

/// Read+command trait the app shell uses to drive playback.
///
/// Implementations are expected to be cheap to poll every frame (`tick`,
/// the getters); no I/O should happen on the UI thread.
pub trait PlayerApi {
    /// Advance any time-based internal state (mock position, fake spectrum
    /// animation, ...). Called once per frame before the UI reads state.
    fn tick(&mut self, dt: Duration);

    fn status(&self) -> PlaybackStatus;
    fn now_playing(&self) -> Option<&NowPlayingInfo>;
    fn position(&self) -> Duration;
    fn duration(&self) -> Option<Duration>;
    fn volume(&self) -> f32;
    fn repeat_mode(&self) -> RepeatMode;
    fn shuffle(&self) -> bool;
    /// Label of the active scoped shuffle (see [`PlayerApi::play_shuffled`]),
    /// or `None` for ordinary playback.
    fn shuffle_scope(&self) -> Option<&str>;
    /// A transient status line from the player (e.g. an unreadable file was
    /// skipped), shown in the status bar until the next track starts.
    fn status_message(&self) -> Option<&str>;
    fn queue(&self) -> &[QueueEntry];

    /// Live tracker-module metadata, if the current track is a module.
    fn module_info(&self) -> Option<&ModuleInfo>;

    /// The current subsong/subtune of the loaded track and how many it has,
    /// or `None` when the format has no such concept. Drives the now-playing
    /// subtune selector (#65).
    fn subsong(&self) -> Option<SubsongInfo>;

    /// Switches the loaded track to `subsong` (`1`-based), restarting it. A
    /// no-op when nothing is loaded or the format has no subsongs.
    fn select_subsong(&mut self, subsong: u16);

    /// Raw FFT magnitude bins (positive frequencies) for the current track,
    /// for the visualizer's spectrum mode (#25); empty when nothing is
    /// playing. Called only while a visualizer is on, so implementations
    /// don't need to touch the audio engine on every frame.
    fn fft(&self) -> Vec<f32>;

    /// Raw decoded float samples for the current track, for the visualizer's
    /// oscilloscope mode (#25); empty when nothing is playing. Called only
    /// while the oscilloscope is on.
    fn samples(&self) -> Vec<f32>;

    /// The loaded track's whole-length waveform overview: peaks in
    /// `0.0..=1.0`, spread evenly over its duration, which the transport bar
    /// draws as a seek strip. `None` while it is still being decoded (off the
    /// UI thread), for formats with none (SID, MIDI), or when nothing is
    /// loaded. The default has none.
    fn waveform(&self) -> Option<Arc<[f32]>> {
        None
    }

    /// Turns the waveform overview on or off (see [`Self::waveform`]); off,
    /// tracks aren't decoded a second time. The default does nothing.
    fn set_waveform_enabled(&mut self, _enabled: bool) {}

    fn play_pause(&mut self);
    fn stop(&mut self);
    fn next(&mut self);
    fn previous(&mut self);
    fn seek(&mut self, position: Duration);
    fn set_volume(&mut self, volume: f32);
    fn set_repeat_mode(&mut self, mode: RepeatMode);
    fn set_shuffle(&mut self, enabled: bool);

    /// Whether the current track can be seeked (#192). When `false` (e.g. a
    /// SID tune) the transport bar disables its slider instead of letting a
    /// drag be silently ignored.
    fn seek_supported(&self) -> bool;

    /// Points the SID decoder at an HVSC Songlengths database — the
    /// `Songlengths.md5` file itself or an HVSC root folder to auto-detect it
    /// in — or clears it (`None`). The player loads it lazily off the UI
    /// thread; a missing or malformed file just falls back to unknown SID
    /// lengths (#192).
    fn set_songlengths_path(&mut self, path: Option<&Path>);

    /// Sets the fallback play length for SID tunes with no Songlengths entry,
    /// so an unknown-length tune still stops and the queue advances (#192).
    fn set_sid_fallback_length(&mut self, length: Duration);

    /// Applies tracker module playback settings (interpolation, ramping,
    /// emulation, ...) live to the current channel, if it's a module; a
    /// no-op otherwise (e.g. the mock backend, or a plain audio stream).
    fn set_tracker_settings(&mut self, settings: &TrackerSettings);

    /// Sets the soundfont MIDI files are rendered with (`None` = use one
    /// found next to the BASS DLLs). Applies to a MIDI track that is already
    /// playing; a no-op for the mock backend.
    fn set_midi_soundfont(&mut self, path: Option<&Path>);

    /// Jump to a queue entry by its current index and start playback.
    fn queue_jump(&mut self, index: usize);
    /// Remove a queue entry by its current index.
    fn queue_remove(&mut self, index: usize);

    /// Stops whatever is playing, replaces the whole queue with `paths`, and
    /// starts playing the item at `start_index`.
    ///
    /// Used both by the track table's "Play" action (a single-item queue)
    /// and by CLI/IPC-supplied files (#11): opening a file, or a second
    /// `emusic.exe` invocation forwarding one, replaces playback the same
    /// way.
    fn replace_and_play(&mut self, paths: &[PathBuf], start_index: usize);

    /// Snapshots the whole queue — explicit list (with its shuffle
    /// permutation) or scoped shuffle (scope, history and remaining bag) —
    /// for the session saved on exit (#214).
    fn queue_snapshot(&self) -> QueueSnapshot;

    /// Replaces the queue with `snapshot` and loads its current track at
    /// `position`, playing when `play` is true and leaving it paused
    /// otherwise.
    ///
    /// Used to reopen the previous session on startup (#190, #214): the seek
    /// and play/pause intent are applied once the (off-thread) open
    /// completes, and a track that can no longer be opened is simply
    /// ignored.
    fn restore_queue(&mut self, snapshot: &QueueSnapshot, position: Duration, play: bool);

    /// Starts a lazy shuffled playback over `paths`, showing `label` as the
    /// active scope (e.g. `"Album — Purple Motion"`). The player pulls tracks
    /// from the scope on demand and skips unreadable ones instead of
    /// stopping; only a short preview reaches the queue panel.
    fn play_shuffled(&mut self, paths: &[PathBuf], label: &str);

    /// Inserts `path` immediately after the currently playing track, without
    /// interrupting playback.
    fn play_next(&mut self, path: &Path);

    /// Appends `path` to the end of the queue, without interrupting
    /// playback.
    fn enqueue(&mut self, path: &Path);
}
