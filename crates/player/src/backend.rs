//! Abstraction over the audio engine, so [`crate::Player`]'s queue/transport
//! logic can be unit-tested with a mock instead of a real BASS device.

use std::any::Any;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bass::{Attribute, Channel, FftSize, MusicFlags, PositionMode, StreamFlags};
use emusic_sid::{SongLengths, resolve_database_path};
use tracing::warn;

use crate::error::PlayerError;
use crate::midi::{is_midi_file, resolve_soundfont};
use crate::sid::DEFAULT_TUNE_LENGTH;
#[cfg(feature = "sid")]
use crate::sid::SidChannel;
use crate::tracker::TrackerSettings;

/// How well a channel can seek to a requested position (#192).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeekSupport {
    /// Seeking lands on the requested position.
    Exact,
    /// Seeking is available but lands nearby — a tracker module seeks by
    /// order/row, not by time.
    Approximate,
    /// Seeking isn't available at all; the transport bar must disable its
    /// slider instead of letting a drag be silently ignored.
    Unsupported,
}

/// What a channel can do, so the transport bar never promises more than the
/// backend can deliver (#192).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelCapabilities {
    /// Whether [`BackendChannel::duration`] returns a meaningful total.
    pub duration_known: bool,
    /// How well [`BackendChannel::seek`] is honoured.
    pub seek: SeekSupport,
}

impl Default for ChannelCapabilities {
    /// Plain audio streams: a known, exactly-seekable length.
    fn default() -> Self {
        Self {
            duration_known: true,
            seek: SeekSupport::Exact,
        }
    }
}

/// A track's subsong/subtune selection state, when its format carries more
/// than one tune in a single file (SID subtunes, multi-song tracker modules,
/// ...). `1`-based, matching both BASS's music order and the SID header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Subsong {
    /// The subsong currently loaded/playing.
    pub current: u16,
    /// How many subsongs the track contains (`>= 1`).
    pub count: u16,
}

/// Something that can open a playable channel for a file path.
///
/// Implemented by [`BassBackend`] for real playback; tests use a mock.
/// `Send + Sync` because [`crate::Player`] opens tracks on a worker thread
/// (see the module docs on [`crate::Player`] for why) while keeping a
/// shared handle to the backend.
pub trait AudioBackend: Send + Sync {
    /// Opens `path` as a playable channel, choosing a decoder based on the
    /// file extension (tracker modules vs. plain audio streams).
    fn open(&self, path: &Path) -> Result<Box<dyn BackendChannel>, PlayerError>;

    /// Sets the global `BASS_CONFIG_SRC` resampler quality (`0..=4`).
    fn set_tracker_resampling_quality(&self, quality: u8) -> Result<(), PlayerError>;

    /// Chooses the soundfont MIDI files are rendered with: `configured`
    /// when usable, else one discovered by the backend. Applies to MIDI
    /// channels that are already open as well as new ones. The default does
    /// nothing, for backends without MIDI support.
    fn set_midi_soundfont(&self, _configured: Option<&Path>) -> Result<(), PlayerError> {
        Ok(())
    }

    /// Points the SID decoder at an HVSC Songlengths database — either the
    /// `Songlengths.md5` file itself or an HVSC root folder to auto-detect it
    /// in — or clears it (`None`). Loaded lazily, off the UI thread, when the
    /// next SID tune opens (#192). The default does nothing.
    fn set_songlengths_path(&self, _path: Option<&Path>) {}

    /// Sets the fallback play length used for SID tunes with no database
    /// entry, so they still stop and the queue advances (#192). The default
    /// does nothing.
    fn set_sid_fallback_length(&self, _length: Duration) {}
    /// Decodes `path` into a whole-track waveform overview (see
    /// [`crate::waveform`]) on the caller's (worker) thread, giving up early
    /// once `cancel` is set. `Ok(None)` when the format has no overview; the
    /// default never makes one.
    fn waveform(
        &self,
        _path: &Path,
        _cancel: &AtomicBool,
    ) -> Result<Option<Vec<f32>>, PlayerError> {
        Ok(None)
    }
}

/// A single open, playable audio channel.
pub trait BackendChannel: Send {
    fn play(&self, restart: bool) -> Result<(), PlayerError>;
    fn pause(&self) -> Result<(), PlayerError>;
    fn stop(&self) -> Result<(), PlayerError>;
    /// Whether the channel is still playing/paused/stalled (not stopped).
    fn is_active(&self) -> bool;
    fn position(&self) -> Result<Duration, PlayerError>;
    fn duration(&self) -> Result<Duration, PlayerError>;
    fn seek(&self, position: Duration) -> Result<(), PlayerError>;
    /// Sets the channel's output gain, already curved (see
    /// [`crate::volume::perceptual_to_gain`]) — pass linear amplitude, not a
    /// raw UI slider value.
    fn set_volume(&self, gain: f32) -> Result<(), PlayerError>;
    /// Applies tracker-module-specific flags/attributes when `self` is a
    /// music channel. Plain stream channels ignore this.
    fn apply_tracker_settings(&self, settings: &TrackerSettings) -> Result<(), PlayerError>;
    /// Registers a callback that fires once when the channel reaches its
    /// end. The returned guard must be kept alive for as long as the
    /// callback should stay registered.
    fn on_end(&self, callback: Box<dyn Fn() + Send>) -> Result<Box<dyn Any + Send>, PlayerError>;

    /// Reads the channel's recent output as FFT magnitude bins (positive
    /// frequencies only), or `None` when the backend has no live channel /
    /// no FFT data to offer (e.g. a mock backend).
    fn fft(&self) -> Option<Vec<f32>> {
        None
    }

    /// Reads the channel's recent decoded float samples, or `None` when the
    /// backend has no live channel / can't supply samples.
    fn samples(&self) -> Option<Vec<f32>> {
        None
    }

    /// Live tracker-module metadata (name, message, instrument/sample names,
    /// current order/row), or `None` when `self` isn't a tracker module
    /// channel.
    fn module_info(&self) -> Option<crate::tracker::ModuleInfo> {
        None
    }

    /// The current subsong/subtune and how many the loaded track has, or
    /// `None` when the format has no such concept. Formats that only ever
    /// carry one tune still report `Some` (with `count == 1`) so the caller
    /// needn't special-case them; the selector only appears when `count > 1`.
    fn subsong(&self) -> Option<Subsong> {
        None
    }

    /// Switches to `subsong` (`1`-based, clamped to the valid range) and
    /// restarts playback at its start. A format without subsongs ignores
    /// this; the default is a no-op.
    fn select_subsong(&self, _subsong: u16) -> Result<(), PlayerError> {
        Ok(())
    }

    /// What this channel can do with duration and seeking (#192). Defaults to
    /// a fully seekable channel with a known length, matching plain streams.
    fn capabilities(&self) -> ChannelCapabilities {
        ChannelCapabilities::default()
    }
}

/// File extensions BASS decodes as tracker modules (`BASS_MusicLoad`) rather
/// than plain streams (`BASS_StreamCreateFile`), per the issue's list.
const TRACKER_EXTENSIONS: &[&str] = &["mod", "s3m", "xm", "it", "mtm", "umx", "mo3"];

/// Whether `path`'s extension names a tracker module format.
pub fn is_tracker_module(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            TRACKER_EXTENSIONS
                .iter()
                .any(|t| t.eq_ignore_ascii_case(ext))
        })
}

/// File extensions handled by the SID decoder rather than BASS.
const SID_EXTENSIONS: &[&str] = &["sid", "psid", "rsid"];

/// Whether `path`'s extension names a Commodore 64 SID tune.
pub fn is_sid_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            SID_EXTENSIONS
                .iter()
                .any(|sid| sid.eq_ignore_ascii_case(ext))
        })
}

/// Live per-channel MIDI soundfont state (#XXX): which `bassmidi.dll`
/// channel-control API is available, the font currently applied, and the
/// raw handle of whichever MIDI channel is open, so a soundfont switch can
/// reach it without restarting the track.
#[derive(Default)]
struct MidiState {
    /// `bassmidi.dll`'s own exports, loaded lazily on first use. `None`
    /// after a failed attempt means "don't retry", not "not tried yet" —
    /// see `lib_load_attempted`.
    lib: Option<bass::Midi>,
    lib_load_attempted: bool,
    font: Option<bass::SoundFont>,
    active_channel: Option<u32>,
}

/// HVSC Songlengths state: the configured path, the loaded database and the
/// path it was loaded from, so changing the setting reloads and a failed load
/// isn't retried on every tune.
#[derive(Default)]
struct SongLengthsState {
    configured: Option<PathBuf>,
    #[cfg_attr(not(feature = "sid"), allow(dead_code))]
    loaded: Option<Arc<SongLengths>>,
    loaded_from: Option<PathBuf>,
    failed_for: Option<PathBuf>,
    fallback: Duration,
}

/// Real playback backend, built on the `bass` crate.
pub struct BassBackend {
    bass: Arc<bass::Bass>,
    soundfont_dirs: Vec<PathBuf>,
    midi: Mutex<MidiState>,
    songlengths: Mutex<SongLengthsState>,
}

impl BassBackend {
    /// Wraps an already-initialized [`bass::Bass`] instance, shared with the
    /// library scanner (which uses it to read tracker module tags). The
    /// caller owns `Bass::init`/plugin loading/device selection; this just
    /// opens channels through it.
    ///
    /// BASS's own documentation states the library is thread-safe (its
    /// functions may be called from any thread once initialized), which is
    /// what makes sharing one instance between the player and background
    /// scanner threads sound — see the `SAFETY` comment on
    /// `bass::ffi::BassLib`'s `Send`/`Sync` impls.
    pub fn new(bass: Arc<bass::Bass>) -> Self {
        Self {
            bass,
            soundfont_dirs: Vec::new(),
            midi: Mutex::new(MidiState::default()),
            songlengths: Mutex::new(SongLengthsState {
                fallback: DEFAULT_TUNE_LENGTH,
                ..SongLengthsState::default()
            }),
        }
    }

    /// Sets the directories searched for a soundfont when none is
    /// configured (see [`crate::midi::resolve_soundfont`]).
    pub fn with_soundfont_dirs(mut self, dirs: Vec<PathBuf>) -> Self {
        self.soundfont_dirs = dirs;
        self
    }
}

impl AudioBackend for BassBackend {
    fn open(&self, path: &Path) -> Result<Box<dyn BackendChannel>, PlayerError> {
        // SID tunes aren't decodable by BASS: the SID engine renders PCM into
        // a push stream instead (see `crate::sid`).
        #[cfg(feature = "sid")]
        if is_sid_file(path) {
            self.clear_active_midi_channel();
            let lengths = self.songlengths();
            let fallback = self.lock_songlengths().fallback;
            return Ok(Box::new(SidChannel::open(
                &self.bass,
                path,
                lengths.as_deref(),
                fallback,
            )?));
        }

        // FLOAT decodes to `f32`, which the visualizer (#25) needs for its
        // oscilloscope; `get_data_fft` works regardless.
        let channel = if is_tracker_module(path) {
            self.clear_active_midi_channel();
            // PRESCAN computes an accurate length and seek table, without
            // which BASS can neither report a module's duration nor seek it
            // (the transport bar's total and slider would stay dead, #362).
            // POSRESET stops sounding notes when a seek moves the position,
            // so a jump doesn't leave a note hanging. STOPBACK makes BASS
            // stop when the module hits a backward jump: without it a looping
            // module follows its own loop forever, `BASS_SYNC_END` never
            // fires and the queue never advances (#403). The default
            // `EndBehavior::StopAtEnd` relies on this; `Player` re-applies
            // the user's resolved settings once the channel is open.
            let flags = MusicFlags::FLOAT
                | MusicFlags::PRESCAN
                | MusicFlags::POSRESET
                | MusicFlags::STOPBACK;
            BassChannel::Music(self.bass.open_music(path, flags, 0)?)
        } else if is_midi_file(path) {
            let stream = self.bass.open_stream(path, StreamFlags::FLOAT)?;
            self.register_midi_channel(stream.handle());
            BassChannel::Stream(stream)
        } else {
            self.clear_active_midi_channel();
            BassChannel::Stream(self.bass.open_stream(path, StreamFlags::FLOAT)?)
        };
        Ok(Box::new(channel))
    }

    fn set_tracker_resampling_quality(&self, quality: u8) -> Result<(), PlayerError> {
        self.bass
            .config()
            .set_resampling_quality(u32::from(quality))
            .map_err(PlayerError::Bass)
    }

    fn set_midi_soundfont(&self, configured: Option<&Path>) -> Result<(), PlayerError> {
        // BASS can't clear the default soundfont once set, so with nothing
        // to resolve the previous one (if any) stays until restart.
        let Some(resolved) = resolve_soundfont(configured, &self.soundfont_dirs) else {
            return Ok(());
        };
        // Keeps the config-based default for any stream opened before
        // `bassmidi.dll`'s own exports (below) are available.
        self.bass
            .config()
            .set_midi_default_font(&resolved)
            .map_err(PlayerError::Bass)?;

        let mut midi = self.lock_midi();
        if midi.lib.is_none() && !midi.lib_load_attempted {
            midi.lib_load_attempted = true;
            midi.lib = self
                .soundfont_dirs
                .iter()
                .find_map(|dir| self.bass.load_midi(dir));
        }
        let Some(lib) = midi.lib.clone() else {
            // No live per-channel switching available (e.g. `bassmidi.dll`
            // missing): new tracks still pick up the default set above.
            return Ok(());
        };
        drop(midi);

        let font = lib.load_soundfont(&resolved).map_err(PlayerError::Bass)?;
        // Registering it as channel `0`'s font sets the default for streams
        // BASSMIDI opens before `open` below gets to register them.
        lib.set_channel_font(0, &font).map_err(PlayerError::Bass)?;

        let mut midi = self.lock_midi();
        if let Some(handle) = midi.active_channel {
            // Applies live to the channel already open/playing, so the
            // track doesn't need to restart.
            lib.set_channel_font(handle, &font)
                .map_err(PlayerError::Bass)?;
        }
        midi.font = Some(font);
        Ok(())
    }

    fn set_songlengths_path(&self, path: Option<&Path>) {
        let mut state = self.lock_songlengths();
        let path = path.map(Path::to_path_buf);
        if state.configured != path {
            // Force a reload on the next SID open (see `songlengths`).
            state.loaded_from = None;
            state.failed_for = None;
        }
        state.configured = path;
    }

    fn set_sid_fallback_length(&self, length: Duration) {
        self.lock_songlengths().fallback = length;
    }

    fn waveform(&self, path: &Path, cancel: &AtomicBool) -> Result<Option<Vec<f32>>, PlayerError> {
        crate::waveform::decode_waveform(&self.bass, path, cancel)
    }
}

impl BassBackend {
    fn lock_midi(&self) -> std::sync::MutexGuard<'_, MidiState> {
        self.midi
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn lock_songlengths(&self) -> std::sync::MutexGuard<'_, SongLengthsState> {
        self.songlengths
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The configured Songlengths database, loaded on first use and cached for
    /// the session. Reloads when the configured path changes; a missing or
    /// malformed file is logged once and treated as "no database" rather than
    /// failing playback (#192). Runs on the caller's (worker) thread.
    #[cfg_attr(not(feature = "sid"), allow(dead_code))]
    fn songlengths(&self) -> Option<Arc<SongLengths>> {
        let mut state = self.lock_songlengths();
        let configured = state.configured.clone()?;

        if state.loaded_from.as_ref() != Some(&configured) {
            state.loaded = None;
            state.loaded_from = Some(configured.clone());
            state.failed_for = None;
        }
        if let Some(loaded) = &state.loaded {
            return Some(Arc::clone(loaded));
        }
        if state.failed_for.as_ref() == Some(&configured) {
            return None;
        }

        let resolved = resolve_database_path(&configured);
        let result = resolved
            .as_deref()
            .ok_or_else(|| "no Songlengths.md5 found".to_string())
            .and_then(|path| SongLengths::load(path).map_err(|error| error.to_string()));
        match result {
            Ok(lengths) => {
                let lengths = Arc::new(lengths);
                state.loaded = Some(Arc::clone(&lengths));
                Some(lengths)
            }
            Err(error) => {
                warn!(
                    path = %configured.display(),
                    "Songlengths database unavailable: {error}"
                );
                state.failed_for = Some(configured);
                None
            }
        }
    }

    /// Records `handle` as the channel a soundfont switch should reach live,
    /// and applies the currently configured one to it right away (so a
    /// freshly opened MIDI track doesn't wait for the next switch).
    fn register_midi_channel(&self, handle: u32) {
        let mut midi = self.lock_midi();
        midi.active_channel = Some(handle);
        if let (Some(lib), Some(font)) = (midi.lib.clone(), &midi.font) {
            let _ = lib.set_channel_font(handle, font);
        }
    }

    /// Forgets the live channel a soundfont switch would reach: called
    /// whenever a non-MIDI channel opens, so a stale handle (possibly
    /// reused by BASS for an unrelated channel) never receives one.
    fn clear_active_midi_channel(&self) {
        self.lock_midi().active_channel = None;
    }
}

/// Either kind of BASS channel we can play, unified behind
/// [`BackendChannel`].
enum BassChannel {
    Stream(bass::Stream),
    Music(bass::Music),
}

impl BassChannel {
    /// The underlying channel's format info via the [`bass::Channel`] trait,
    /// which isn't object-safe enough to call through an enum directly.
    fn channel_info(&self) -> Result<bass::ChannelInfo, bass::BassError> {
        match self {
            Self::Stream(s) => s.info(),
            Self::Music(m) => m.info(),
        }
    }
}

impl BackendChannel for BassChannel {
    fn play(&self, restart: bool) -> Result<(), PlayerError> {
        match self {
            Self::Stream(s) => s.play(restart)?,
            Self::Music(m) => m.play(restart)?,
        }
        Ok(())
    }

    fn pause(&self) -> Result<(), PlayerError> {
        match self {
            Self::Stream(s) => s.pause()?,
            Self::Music(m) => m.pause()?,
        }
        Ok(())
    }

    fn stop(&self) -> Result<(), PlayerError> {
        match self {
            Self::Stream(s) => s.stop()?,
            Self::Music(m) => m.stop()?,
        }
        Ok(())
    }

    fn is_active(&self) -> bool {
        match self {
            Self::Stream(s) => s.is_active(),
            Self::Music(m) => m.is_active(),
        }
    }

    fn position(&self) -> Result<Duration, PlayerError> {
        let seconds = match self {
            Self::Stream(s) => s.position_seconds()?,
            Self::Music(m) => m.position_seconds()?,
        };
        Ok(Duration::from_secs_f64(seconds.max(0.0)))
    }

    fn duration(&self) -> Result<Duration, PlayerError> {
        let seconds = match self {
            Self::Stream(s) => s.length_seconds()?,
            Self::Music(m) => m.length_seconds()?,
        };
        Ok(Duration::from_secs_f64(seconds.max(0.0)))
    }

    fn seek(&self, position: Duration) -> Result<(), PlayerError> {
        match self {
            Self::Stream(s) => s.seek(position.as_secs_f64())?,
            Self::Music(m) => m.seek(position.as_secs_f64())?,
        }
        Ok(())
    }

    fn set_volume(&self, gain: f32) -> Result<(), PlayerError> {
        match self {
            Self::Stream(s) => s.set_attribute(Attribute::Volume, gain)?,
            Self::Music(m) => m.set_attribute(Attribute::Volume, gain)?,
        }
        Ok(())
    }

    fn apply_tracker_settings(&self, settings: &TrackerSettings) -> Result<(), PlayerError> {
        match self {
            Self::Stream(_) => Ok(()),
            Self::Music(m) => settings.apply_to_music(m).map_err(PlayerError::Bass),
        }
    }

    fn on_end(&self, callback: Box<dyn Fn() + Send>) -> Result<Box<dyn Any + Send>, PlayerError> {
        let guard = match self {
            Self::Stream(s) => s.on_end(callback)?,
            Self::Music(m) => m.on_end(callback)?,
        };
        Ok(Box::new(guard))
    }

    fn fft(&self) -> Option<Vec<f32>> {
        let bins = match self {
            Self::Stream(s) => s.get_data_fft(FftSize::Fft1024),
            Self::Music(m) => m.get_data_fft(FftSize::Fft1024),
        };
        bins.ok()
    }

    fn samples(&self) -> Option<Vec<f32>> {
        // Read one interleaved FFT-sized frame and downmix to mono, so the
        // oscilloscope's single trace doesn't zig-zag between L and R.
        let mut raw = vec![0f32; FftSize::Fft1024.output_len() * MAX_SAMPLE_CHANNELS];
        let read = match self {
            Self::Stream(s) => s.get_data_f32(&mut raw),
            Self::Music(m) => m.get_data_f32(&mut raw),
        }
        .ok()?;
        if read == 0 {
            return None;
        }
        let channels = match self.channel_info() {
            Ok(info) => info.channels.clamp(1, MAX_SAMPLE_CHANNELS as u32) as usize,
            Err(_) => 1,
        };
        Some(downmix_mono(&raw[..read], channels))
    }

    fn module_info(&self) -> Option<crate::tracker::ModuleInfo> {
        let Self::Music(m) = self else {
            return None;
        };
        let info = m.info().ok()?;
        let tags = m.tags();

        // `BASS_POS_MUSIC_ORDER` packs the current order into the low word
        // and the current row into the high word of the returned value (see
        // BASS's docs for `BASS_ChannelGetPosition`); `length` in the same
        // mode gives the module's total order count.
        let raw_position = m.position(PositionMode::MusicOrder).unwrap_or(0);
        let current_order = (raw_position & 0xFFFF) as u32;
        let current_row = ((raw_position >> 16) & 0xFFFF) as u32;
        let orders = m.length(PositionMode::MusicOrder).unwrap_or(0) as u32;

        Some(crate::tracker::ModuleInfo {
            name: tags.name.unwrap_or_default(),
            format: info.format_name,
            channels: info.channels,
            orders,
            current_order,
            current_row,
            message: tags.message.unwrap_or_default(),
            instruments: tags.instruments,
            samples: tags.samples,
        })
    }

    fn capabilities(&self) -> ChannelCapabilities {
        match self {
            // A stream's length/position are exact.
            Self::Stream(_) => ChannelCapabilities::default(),
            // BASS estimates a module's length and seeks by order/row, so the
            // total can differ slightly from where playback actually stops
            // (#192). Marking it approximate keeps the UI from treating a
            // snapped position as a bug.
            Self::Music(_) => ChannelCapabilities {
                duration_known: true,
                seek: SeekSupport::Approximate,
            },
        }
    }
}

/// Upper bound on interleaved channels the oscilloscope buffer reserves for.
const MAX_SAMPLE_CHANNELS: usize = 2;

/// Averages each frame of `interleaved` (with `channels` samples per frame)
/// down to a single mono sample, so a stereo channel yields one clean trace.
fn downmix_mono(interleaved: &[f32], channels: usize) -> Vec<f32> {
    let channels = channels.max(1);
    interleaved
        .chunks(channels)
        .map(|frame| frame.iter().sum::<f32>() / frame.len() as f32)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_extensions_are_recognized_case_insensitively() {
        for ext in ["mod", "S3M", "Xm", "it", "MTM", "umx", "mo3"] {
            assert!(is_tracker_module(Path::new(&format!("song.{ext}"))));
        }
    }

    #[test]
    fn plain_audio_extensions_are_not_tracker_modules() {
        for ext in ["mp3", "flac", "wav", "ogg"] {
            assert!(!is_tracker_module(Path::new(&format!("song.{ext}"))));
        }
    }

    #[test]
    fn no_extension_is_not_a_tracker_module() {
        assert!(!is_tracker_module(Path::new("no_extension")));
    }

    #[test]
    fn sid_extensions_are_recognized_case_insensitively() {
        for ext in ["sid", "SID", "Psid", "rSiD"] {
            assert!(is_sid_file(Path::new(&format!("tune.{ext}"))));
        }
    }

    #[test]
    fn other_extensions_are_not_sid_files() {
        for ext in ["mp3", "mod", "xm"] {
            assert!(!is_sid_file(Path::new(&format!("tune.{ext}"))));
        }
        assert!(!is_sid_file(Path::new("no_extension")));
    }

    #[test]
    fn downmix_averages_each_stereo_frame() {
        let mono = downmix_mono(&[1.0, -1.0, 0.5, 0.5], 2);
        assert_eq!(mono, vec![0.0, 0.5]);
    }

    #[test]
    fn downmix_passes_mono_through() {
        let mono = downmix_mono(&[0.25, -0.5], 1);
        assert_eq!(mono, vec![0.25, -0.5]);
    }

    #[test]
    fn downmix_averages_a_partial_trailing_frame() {
        // A 3rd sample with no matching frame partner still contributes its
        // own (single-value) average rather than panicking.
        let mono = downmix_mono(&[1.0, 1.0, 0.0], 2);
        assert_eq!(mono, vec![1.0, 0.0]);
    }
}
