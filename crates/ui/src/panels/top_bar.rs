//! Top transport bar model (#104): the live transport snapshot plus the
//! intents of the prev/play-pause/stop/next buttons, the repeat and shuffle
//! toggles, the seek slider (or the waveform seek strip a frontend draws from
//! the track's overview), the volume slider, and the search box.
//!
//! All state and display logic live here; the app owns the widgets and
//! maps their events to [`TopBarMsg`]. The search *text* stays in
//! [`AppState::search_query`](crate::state::AppState::search_query) — it is
//! shared with the views and the global search popup — so the search box only
//! emits [`TopBarMsg::SetSearchQuery`].

use std::sync::Arc;
use std::time::Duration;

use crate::player_api::{PlaybackStatus, PlayerApi, RepeatMode};
use crate::state::Command;
use crate::views::Commands;

/// A user intent on the top bar.
#[derive(Debug, Clone, PartialEq)]
pub enum TopBarMsg {
    Previous,
    PlayPause,
    Stop,
    Next,
    /// Seek to an absolute position. Ignored when the player cannot seek, so a
    /// frontend needn't check [`TopBar::seek_supported`] first.
    Seek(Duration),
    /// Seek to a fraction (`0.0..=1.0`, clamped) of the track's length, from
    /// a click or drag on the waveform strip. Ignored when the player cannot
    /// seek or the length is unknown.
    SeekFraction(f64),
    /// Set the playback volume (clamped to `0.0 ..= 1.0`), e.g. while the
    /// volume slider is dragged.
    SetVolume(f32),
    /// The volume slider settled on a value (end of a drag, or a keyboard
    /// step). Settling at zero mutes: unmuting then returns to the volume the
    /// drag started from rather than the last value passed on the way down.
    CommitVolume(f32),
    /// Mute, or unmute back to the latest non-zero volume.
    ToggleMute,
    ToggleRepeat,
    ToggleShuffle,
    SetSearchQuery(String),
}

/// The top bar's transport snapshot and display helpers.
///
/// The frontend calls [`sync`](TopBar::sync) once per frame with the live
/// [`PlayerApi`], draws from the read-only accessors, and feeds its widget
/// events to [`update`](TopBar::update).
#[derive(Debug, Clone, PartialEq)]
pub struct TopBar {
    status: PlaybackStatus,
    position: Duration,
    duration: Option<Duration>,
    volume: f32,
    repeat: RepeatMode,
    shuffle: bool,
    seek_supported: bool,
    /// The loaded track's waveform overview, once decoded.
    waveform: Option<Arc<[f32]>>,
    /// The volume [`TopBarMsg::ToggleMute`] unmutes to: the latest non-zero
    /// volume the bar settled on.
    restore_volume: f32,
    /// The volume when the current slider drag began, while one is running.
    drag_start: Option<f32>,
    revision: u64,
}

impl Default for TopBar {
    fn default() -> Self {
        Self {
            status: PlaybackStatus::Stopped,
            position: Duration::ZERO,
            duration: None,
            volume: 1.0,
            repeat: RepeatMode::Off,
            shuffle: false,
            seek_supported: false,
            waveform: None,
            restore_volume: 1.0,
            drag_start: None,
            revision: 0,
        }
    }
}

impl TopBar {
    /// Reads the player's live transport state, bumping [`revision`] only when
    /// something the bar displays changed.
    ///
    /// [`revision`]: TopBar::revision
    pub fn sync(&mut self, player: &dyn PlayerApi) {
        let status = player.status();
        let position = player.position();
        let duration = player.duration();
        let volume = player.volume();
        let repeat = player.repeat_mode();
        let shuffle = player.shuffle();
        let seek_supported = player.seek_supported();
        let waveform = player.waveform();
        // Volume changes from elsewhere (shortcuts, config) become the unmute
        // target; a running drag records its own on commit.
        if volume > 0.0 && self.drag_start.is_none() {
            self.restore_volume = volume;
        }
        if self.status == status
            && self.position == position
            && self.duration == duration
            && self.volume == volume
            && self.repeat == repeat
            && self.shuffle == shuffle
            && self.seek_supported == seek_supported
            && same_waveform(self.waveform.as_ref(), waveform.as_ref())
        {
            return;
        }
        self.status = status;
        self.position = position;
        self.duration = duration;
        self.volume = volume;
        self.repeat = repeat;
        self.shuffle = shuffle;
        self.seek_supported = seek_supported;
        self.waveform = waveform;
        self.revision += 1;
    }

    /// Applies one intent, queueing the shell [`Command`]s it produces.
    pub fn update(&mut self, msg: TopBarMsg, out: &mut Commands) {
        match msg {
            TopBarMsg::Previous => out.push(Command::PlayerPrevious),
            TopBarMsg::PlayPause => out.push(Command::PlayerPlayPause),
            TopBarMsg::Stop => out.push(Command::PlayerStop),
            TopBarMsg::Next => out.push(Command::PlayerNext),
            TopBarMsg::Seek(position) => {
                if self.seek_supported {
                    out.push(Command::PlayerSeek(position));
                }
            }
            TopBarMsg::SeekFraction(fraction) => {
                if self.seek_supported
                    && let Some(duration) = self.duration
                {
                    out.push(Command::PlayerSeek(
                        duration.mul_f64(fraction.clamp(0.0, 1.0)),
                    ));
                }
            }
            TopBarMsg::SetVolume(volume) => {
                self.drag_start.get_or_insert(self.volume);
                self.set_volume(volume, out);
            }
            TopBarMsg::CommitVolume(volume) => {
                let start = self.drag_start.take().unwrap_or(self.volume);
                let volume = self.set_volume(volume, out);
                if volume > 0.0 {
                    self.restore_volume = volume;
                } else if start > 0.0 {
                    self.restore_volume = start;
                }
            }
            TopBarMsg::ToggleMute => {
                self.drag_start = None;
                if self.is_muted() {
                    self.set_volume(self.restore_volume, out);
                } else {
                    self.restore_volume = self.volume;
                    self.set_volume(0.0, out);
                }
            }
            TopBarMsg::ToggleRepeat => out.push(Command::PlayerToggleRepeat),
            TopBarMsg::ToggleShuffle => out.push(Command::PlayerToggleShuffle),
            TopBarMsg::SetSearchQuery(query) => out.push(Command::SetSearchQuery(query)),
        }
    }

    /// Clamps `volume`, applies it to the snapshot right away (so a second
    /// intent before the next [`sync`](TopBar::sync) sees it) and queues the
    /// player command. Returns the clamped value.
    fn set_volume(&mut self, volume: f32, out: &mut Commands) -> f32 {
        let volume = volume.clamp(0.0, 1.0);
        self.volume = volume;
        out.push(Command::PlayerSetVolume(volume));
        volume
    }

    /// The revision counter, bumped whenever the displayed transport changes.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn status(&self) -> PlaybackStatus {
        self.status
    }

    /// Whether playback is running, so the frontend draws pause instead of
    /// play.
    pub fn is_playing(&self) -> bool {
        self.status == PlaybackStatus::Playing
    }

    pub fn repeat(&self) -> RepeatMode {
        self.repeat
    }

    /// Whether repeat is on in any mode (the toggle reads as active).
    pub fn repeat_active(&self) -> bool {
        self.repeat != RepeatMode::Off
    }

    pub fn shuffle(&self) -> bool {
        self.shuffle
    }

    /// The current position in seconds, for the seek slider.
    pub fn position_secs(&self) -> f64 {
        self.position.as_secs_f64()
    }

    /// The track's total length in seconds, when known.
    pub fn duration_secs(&self) -> Option<f64> {
        self.duration.map(|duration| duration.as_secs_f64())
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    /// Whether the volume is at zero, so the frontend draws the mute glyph.
    pub fn is_muted(&self) -> bool {
        self.volume <= 0.0
    }

    /// Whether the current track can be seeked; when false the seek slider is
    /// drawn disabled.
    pub fn seek_supported(&self) -> bool {
        self.seek_supported
    }

    /// The loaded track's waveform overview (see
    /// [`PlayerApi::waveform`]), once decoded, for the waveform seek strip.
    pub fn waveform(&self) -> Option<&Arc<[f32]>> {
        self.waveform.as_ref()
    }

    /// How far through the track playback is (`0.0..=1.0`), for the
    /// waveform strip's played highlight; `0.0` when the length is unknown.
    pub fn played_fraction(&self) -> f64 {
        match self.duration_secs() {
            Some(total) if total > 0.0 => (self.position_secs() / total).clamp(0.0, 1.0),
            _ => 0.0,
        }
    }

    /// The elapsed-time label (`m:ss`).
    pub fn elapsed_text(&self) -> String {
        format_time(self.position_secs())
    }

    /// The total-time label (`m:ss`), or `None` when the length is unknown.
    pub fn total_text(&self) -> Option<String> {
        self.duration_secs().map(format_time)
    }
}

/// Whether two overview snapshots are the same decoded overview. Compared by
/// pointer: the player hands out one shared buffer per decode, so this stays
/// cheap on every frame.
fn same_waveform(a: Option<&Arc<[f32]>>, b: Option<&Arc<[f32]>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

/// Formats a duration in seconds as `m:ss`, matching the other labels.
pub fn format_time(seconds: f64) -> String {
    let seconds = seconds.max(0.0) as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::MockPlayer;

    fn commands(msg: TopBarMsg, top_bar: &mut TopBar) -> Vec<Command> {
        let mut out = Commands::new();
        top_bar.update(msg, &mut out);
        out.into_vec()
    }

    #[test]
    fn sync_reads_the_player_and_tracks_revision() {
        let player = MockPlayer::default();
        let mut top_bar = TopBar::default();
        top_bar.sync(&player);
        let after_first = top_bar.revision();
        top_bar.sync(&player);
        assert_eq!(top_bar.revision(), after_first, "stable state doesn't bump");
        assert_eq!(top_bar.status(), player.status());
        assert_eq!(top_bar.volume(), player.volume());
        assert_eq!(top_bar.seek_supported(), player.seek_supported());
    }

    #[test]
    fn transport_messages_emit_their_commands() {
        let mut top_bar = TopBar::default();
        assert_eq!(
            commands(TopBarMsg::Previous, &mut top_bar),
            vec![Command::PlayerPrevious]
        );
        assert_eq!(
            commands(TopBarMsg::PlayPause, &mut top_bar),
            vec![Command::PlayerPlayPause]
        );
        assert_eq!(
            commands(TopBarMsg::Stop, &mut top_bar),
            vec![Command::PlayerStop]
        );
        assert_eq!(
            commands(TopBarMsg::Next, &mut top_bar),
            vec![Command::PlayerNext]
        );
        assert_eq!(
            commands(TopBarMsg::ToggleRepeat, &mut top_bar),
            vec![Command::PlayerToggleRepeat]
        );
        assert_eq!(
            commands(TopBarMsg::ToggleShuffle, &mut top_bar),
            vec![Command::PlayerToggleShuffle]
        );
        assert_eq!(
            commands(TopBarMsg::SetSearchQuery("a".into()), &mut top_bar),
            vec![Command::SetSearchQuery("a".into())]
        );
    }

    #[test]
    fn seek_is_ignored_when_unsupported() {
        let mut top_bar = TopBar::default();
        assert!(!top_bar.seek_supported());
        assert!(commands(TopBarMsg::Seek(Duration::from_secs(5)), &mut top_bar).is_empty());

        let mut out = Commands::new();
        top_bar.seek_supported = true;
        top_bar.update(TopBarMsg::Seek(Duration::from_secs(5)), &mut out);
        assert_eq!(
            out.into_vec(),
            vec![Command::PlayerSeek(Duration::from_secs(5))]
        );
    }

    #[test]
    fn seek_fraction_scales_the_track_length() {
        let mut top_bar = TopBar {
            seek_supported: true,
            duration: Some(Duration::from_secs(200)),
            ..TopBar::default()
        };
        assert_eq!(
            commands(TopBarMsg::SeekFraction(0.25), &mut top_bar),
            vec![Command::PlayerSeek(Duration::from_secs(50))]
        );
        assert_eq!(
            commands(TopBarMsg::SeekFraction(1.5), &mut top_bar),
            vec![Command::PlayerSeek(Duration::from_secs(200))]
        );

        top_bar.duration = None;
        assert!(commands(TopBarMsg::SeekFraction(0.5), &mut top_bar).is_empty());
        top_bar.duration = Some(Duration::from_secs(200));
        top_bar.seek_supported = false;
        assert!(commands(TopBarMsg::SeekFraction(0.5), &mut top_bar).is_empty());
    }

    #[test]
    fn waveform_and_played_fraction_follow_the_player() {
        let track = crate::library_api::TrackInfo {
            path: "demo.flac".into(),
            duration: Duration::from_secs(152),
            ..Default::default()
        };
        let player = MockPlayer::playing_demo(&track);
        let mut top_bar = TopBar::default();
        assert!(top_bar.waveform().is_none());
        assert_eq!(top_bar.played_fraction(), 0.0);
        top_bar.sync(&player);
        let revision = top_bar.revision();
        assert!(top_bar.waveform().is_some());
        assert_eq!(top_bar.played_fraction(), 0.5);
        top_bar.sync(&player);
        assert_eq!(
            top_bar.revision(),
            revision,
            "the same overview doesn't bump"
        );
    }

    #[test]
    fn volume_is_clamped() {
        let mut top_bar = TopBar::default();
        assert_eq!(
            commands(TopBarMsg::SetVolume(2.0), &mut top_bar),
            vec![Command::PlayerSetVolume(1.0)]
        );
        assert_eq!(
            commands(TopBarMsg::SetVolume(-0.5), &mut top_bar),
            vec![Command::PlayerSetVolume(0.0)]
        );
    }

    #[test]
    fn mute_toggles_back_to_the_latest_volume() {
        let mut top_bar = TopBar {
            volume: 0.6,
            ..TopBar::default()
        };
        assert_eq!(
            commands(TopBarMsg::ToggleMute, &mut top_bar),
            vec![Command::PlayerSetVolume(0.0)]
        );
        assert!(top_bar.is_muted());
        assert_eq!(
            commands(TopBarMsg::ToggleMute, &mut top_bar),
            vec![Command::PlayerSetVolume(0.6)]
        );
        assert!(!top_bar.is_muted());
    }

    #[test]
    fn sliding_to_zero_mutes_and_unmutes_to_the_drag_start() {
        let mut top_bar = TopBar {
            volume: 0.7,
            ..TopBar::default()
        };
        for step in [0.5, 0.2, 0.01] {
            commands(TopBarMsg::SetVolume(step), &mut top_bar);
        }
        commands(TopBarMsg::CommitVolume(0.0), &mut top_bar);
        assert!(top_bar.is_muted());
        assert_eq!(
            commands(TopBarMsg::ToggleMute, &mut top_bar),
            vec![Command::PlayerSetVolume(0.7)]
        );
    }

    #[test]
    fn a_settled_volume_becomes_the_unmute_target() {
        let mut top_bar = TopBar {
            volume: 0.9,
            ..TopBar::default()
        };
        commands(TopBarMsg::SetVolume(0.3), &mut top_bar);
        commands(TopBarMsg::CommitVolume(0.3), &mut top_bar);
        commands(TopBarMsg::ToggleMute, &mut top_bar);
        assert_eq!(
            commands(TopBarMsg::ToggleMute, &mut top_bar),
            vec![Command::PlayerSetVolume(0.3)]
        );
    }

    #[test]
    fn external_volume_changes_become_the_unmute_target() {
        let mut player = MockPlayer::default();
        let mut top_bar = TopBar::default();
        player.set_volume(0.4);
        top_bar.sync(&player);
        player.set_volume(0.0);
        top_bar.sync(&player);
        assert!(top_bar.is_muted());
        assert_eq!(
            commands(TopBarMsg::ToggleMute, &mut top_bar),
            vec![Command::PlayerSetVolume(0.4)]
        );
    }

    #[test]
    fn labels_format_like_the_ui() {
        assert_eq!(format_time(0.0), "0:00");
        assert_eq!(format_time(83.9), "1:23");
        assert_eq!(format_time(-4.0), "0:00");

        let mut top_bar = TopBar::default();
        assert_eq!(top_bar.elapsed_text(), "0:00");
        assert_eq!(top_bar.total_text(), None);
        top_bar.position = Duration::from_secs(5);
        top_bar.duration = Some(Duration::from_secs(125));
        assert_eq!(top_bar.elapsed_text(), "0:05");
        assert_eq!(top_bar.total_text().as_deref(), Some("2:05"));
    }
}
