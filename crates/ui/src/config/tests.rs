//! Unit tests for config round-trips and the recovery policy from #8
//! (missing/unknown fields tolerated, bad file backed up).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use emusic_player::tracker::{
    Emulation, EndBehavior, Interpolation, Ramping, Surround, TrackerSettings,
};
use emusic_player::{ExplicitQueueSnapshot, QueueSnapshot, RepeatMode as PlayerRepeatMode};

use crate::config::{Config, PlaybackSession, UiState, load, save};
use crate::mock::MockPlayer;
use crate::player_api::{PlaybackStatus, PlayerApi, RepeatMode};
use crate::state::projectm::{ProjectMSettings, VizDock, VizLayout};
use crate::state::{
    Accent, AppState, Appearance, DEFAULT_ACCENT_TINT_STRENGTH, Density, FontSize, PanelVisibility,
    Rgb, Theme, View, VisualizerMode, WindowGeometry,
};

/// A single-track explicit queue snapshot, for session tests.
fn one_track_queue(path: &str) -> QueueSnapshot {
    QueueSnapshot::Explicit(ExplicitQueueSnapshot {
        items: vec![PathBuf::from(path)],
        order: vec![0],
        pos: Some(0),
        shuffle: false,
        repeat: PlayerRepeatMode::Off,
    })
}

/// A player with `path` loaded at `position`, playing when `play` is true.
fn player_with_session(path: &str, position: Duration, play: bool) -> MockPlayer {
    let mut player = MockPlayer::default();
    player.restore_queue(&one_track_queue(path), position, play);
    player
}

/// Unique scratch directory per test, so parallel tests never collide and
/// nothing is written to the real `%APPDATA%`.
fn scratch_dir(name: &str) -> PathBuf {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "emusic-config-test-{}-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed),
        name
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn config_file(dir: &Path) -> PathBuf {
    dir.join("config.toml")
}

/// A config with every field moved away from its default, so round-trip
/// tests catch fields silently reset to defaults.
fn non_default_config() -> Config {
    Config {
        volume: 0.35,
        repeat_mode: RepeatMode::One,
        shuffle: true,
        theme: Theme::Light,
        follow_system: Some(false),
        accent: Accent::Blue,
        accent_tint: true,
        accent_tint_strength: 0xC8,
        appearance: Appearance {
            font_size: FontSize::Larger,
            density: Density::Spacious,
            zebra: false,
        },
        panels: PanelVisibility {
            navigator: false,
            right_panel: true,
            next_tracks: false,
            status_bar: false,
        },
        column_browser_visible: false,
        column_browser_height: 222.0,
        navigator_width: 198.0,
        right_panel_width: 321.0,
        queue_height: 333.0,
        last_view: View::Playlist,
        last_playlist: Some(7),
        resume_playback: false,
        autoplay_on_restore: true,
        last_session: Some(PlaybackSession {
            queue: one_track_queue(r"C:\music\song.flac"),
            position_secs: 42.5,
        }),
        ui: UiState {
            window: WindowGeometry {
                size: Some([1000.0, 700.0]),
                position: Some([10.0, 20.0]),
                maximized: true,
            },
            search_query: "ambient".to_string(),
            music_selection: vec![1, 2, 3],
            ..UiState::default()
        },
        visualizer_enabled: true,
        visualizer: VisualizerMode::Oscilloscope,
        projectm_layout: VizLayout {
            visible: true,
            dock: VizDock::Window,
        },
        projectm: ProjectMSettings {
            preset_duration_secs: 45.0,
            hard_cuts: true,
            shuffle: false,
            preset_locked: true,
            fps_cap: 30,
            disabled_packs: vec!["projectm-classic".to_string()],
            user_preset_dir: Some(PathBuf::from(r"D:\presets")),
            last_preset: Some(PathBuf::from(r"cream-of-the-crop\Dancer\a.milk")),
            ..ProjectMSettings::default()
        },
        library_folders: vec![PathBuf::from(r"C:\music"), PathBuf::from(r"Z:\music")],
        remote_servers: vec![crate::remote::RemoteServer {
            id: "0123456789abcdef".to_string(),
            name: "Homelab".to_string(),
            url: "https://music.example.com".to_string(),
        }],
        server_only: true,
        tracker_settings: TrackerSettings {
            interpolation: Interpolation::Sinc,
            ramping: Ramping::Sensitive,
            stereo_separation: 42,
            amplify: 77,
            surround: Surround::Mode2,
            emulation: Emulation::Pt1,
            ft2_pan: true,
            end: EndBehavior::LoopTimes(3),
            resampling_quality: 4,
        },
        midi_soundfont: Some(PathBuf::from(r"C:onts\gm.sf2")),
        recent_soundfonts: vec![
            PathBuf::from(r"C:onts\gm.sf2"),
            PathBuf::from(r"C:onts\other.sf2"),
        ],
        songlengths_path: Some(PathBuf::from(r"C:\hvsc\DOCUMENTS\Songlengths.md5")),
        sid_fallback_secs: 240,
        waveform_seek: false,
    }
}

#[test]
fn round_trip_preserves_all_fields() {
    let dir = scratch_dir("round-trip");
    let path = config_file(&dir);
    let config = non_default_config();

    save(&path, &config).expect("save config");
    assert_eq!(load(&path), config);

    fs::remove_dir_all(&dir).expect("clean up scratch dir");
}

#[test]
fn apply_to_state_restores_column_browser() {
    let config = Config {
        column_browser_visible: false,
        column_browser_height: 222.0,
        navigator_width: 198.0,
        right_panel_width: 321.0,
        ..Config::default()
    };
    let mut state = AppState::default();
    config.apply_to_state(&mut state);

    assert!(!state.music.browser.visible);
    assert_eq!(state.music.browser.height, 222.0);
    assert_eq!(state.navigator_width, 198.0);
    assert_eq!(state.right_panel_width, 321.0);
}

#[test]
fn queue_height_round_trips_through_state() {
    let config = Config {
        queue_height: 333.0,
        ..Config::default()
    };
    let mut state = AppState::default();
    config.apply_to_state(&mut state);
    assert_eq!(state.queue_height, 333.0);
    let player = MockPlayer::default();
    assert_eq!(Config::capture(&state, &player).queue_height, 333.0);
}

#[test]
fn a_missing_queue_height_keeps_the_default_layout() {
    let config: Config = toml::from_str("volume = 0.5").expect("parse config");
    assert_eq!(config.queue_height, crate::state::DEFAULT_QUEUE_HEIGHT);
}

#[test]
fn a_hand_edited_queue_height_is_sanitized_on_load() {
    let mut state = AppState::default();
    for (stored, expected) in [
        (1.0, crate::state::MIN_QUEUE_HEIGHT),
        (1.0e9, crate::state::MAX_QUEUE_HEIGHT),
        (f32::NAN, crate::state::DEFAULT_QUEUE_HEIGHT),
    ] {
        let config = Config {
            queue_height: stored,
            ..Config::default()
        };
        config.apply_to_state(&mut state);
        assert_eq!(state.queue_height, expected);
    }
}

#[test]
fn apply_to_state_restores_appearance() {
    let config = Config {
        appearance: Appearance {
            font_size: FontSize::Small,
            density: Density::Spacious,
            zebra: false,
        },
        ..Config::default()
    };
    let mut state = AppState::default();
    config.apply_to_state(&mut state);

    assert_eq!(state.appearance, config.appearance);
}

#[test]
fn missing_file_yields_defaults() {
    let dir = scratch_dir("missing");
    assert_eq!(load(&config_file(&dir)), Config::default());

    fs::remove_dir_all(&dir).expect("clean up scratch dir");
}

#[test]
fn missing_fields_fall_back_to_defaults() {
    let dir = scratch_dir("missing-fields");
    let path = config_file(&dir);
    fs::write(&path, "volume = 0.5\nshuffle = true\n").expect("write partial config");

    let config = load(&path);
    assert_eq!(config.volume, 0.5);
    assert!(config.shuffle);
    // Everything absent keeps its default.
    assert_eq!(config.theme, Theme::default());
    assert_eq!(config.accent, Accent::default());
    // An accent tint is opt-in (#355), but its strength keeps its default.
    assert!(!config.accent_tint);
    assert_eq!(config.accent_tint_strength, DEFAULT_ACCENT_TINT_STRENGTH);
    // A config written before #309 has no appearance section: size/density
    // fall back to the defaults and zebra stays on.
    assert_eq!(config.appearance, Appearance::default());
    assert!(config.appearance.zebra);
    assert_eq!(config.panels, PanelVisibility::default());
    assert_eq!(
        config.column_browser_visible,
        Config::default().column_browser_visible
    );
    assert_eq!(
        config.column_browser_height,
        Config::default().column_browser_height
    );
    assert_eq!(config.last_view, View::default());
    // Resuming is on by default, autoplay is off, and an older config has no
    // session to restore.
    assert!(config.resume_playback);
    assert!(!config.autoplay_on_restore);
    assert_eq!(config.last_session, None);
    assert_eq!(config.ui, UiState::default());
    // The visualizer is opt-in, so an older config without the field keeps it
    // off (and thus keeps the app from repainting continuously while playing).
    assert!(!config.visualizer_enabled);

    fs::remove_dir_all(&dir).expect("clean up scratch dir");
}

#[test]
fn unknown_fields_are_ignored() {
    let dir = scratch_dir("unknown-fields");
    let path = config_file(&dir);
    fs::write(&path, "volume = 0.5\nfuture_option = \"x\"\n").expect("write config");

    let config = load(&path);
    assert_eq!(config.volume, 0.5);
    let defaults = Config::default();
    assert_eq!(config.repeat_mode, defaults.repeat_mode);
    assert_eq!(config.theme, defaults.theme);
    assert_eq!(config.accent, defaults.accent);
    assert_eq!(config.accent_tint, defaults.accent_tint);
    assert_eq!(config.accent_tint_strength, defaults.accent_tint_strength);
    assert_eq!(config.appearance, defaults.appearance);
    assert_eq!(config.panels, defaults.panels);
    assert_eq!(
        config.column_browser_visible,
        defaults.column_browser_visible
    );
    assert_eq!(config.column_browser_height, defaults.column_browser_height);
    assert_eq!(config.last_view, defaults.last_view);

    fs::remove_dir_all(&dir).expect("clean up scratch dir");
}

#[test]
fn custom_accent_round_trips_as_hex() {
    let dir = scratch_dir("accent-hex");
    let path = config_file(&dir);
    let config = Config {
        accent: Accent::Custom(Rgb::from_rgb(0xCA, 0xFE, 0xBA)),
        ..Config::default()
    };

    save(&path, &config).expect("save config");
    assert_eq!(load(&path), config);

    // Custom accents land in the file as an editable `#rrggbb` string.
    let text = fs::read_to_string(&path).expect("read config");
    assert!(text.contains("accent = \"#cafeba\""), "toml was: {text}");

    fs::remove_dir_all(&dir).expect("clean up scratch dir");
}

#[test]
fn preset_accent_stored_by_name() {
    let dir = scratch_dir("accent-preset");
    let path = config_file(&dir);
    let config = Config {
        accent: Accent::Teal,
        ..Config::default()
    };

    save(&path, &config).expect("save config");
    let text = fs::read_to_string(&path).expect("read config");
    assert!(text.contains("accent = \"teal\""), "toml was: {text}");
    assert_eq!(load(&path), config);

    fs::remove_dir_all(&dir).expect("clean up scratch dir");
}

#[test]
fn appearance_round_trips_as_lowercase_names() {
    let dir = scratch_dir("appearance");
    let path = config_file(&dir);
    let config = Config {
        appearance: Appearance {
            font_size: FontSize::Large,
            density: Density::Compact,
            zebra: false,
        },
        ..Config::default()
    };

    save(&path, &config).expect("save config");
    assert_eq!(load(&path), config);
    // Human-editable spellings the same enums accept from the config file.
    let text = fs::read_to_string(&path).expect("read config");
    assert!(text.contains("font_size = \"large\""), "toml was: {text}");
    assert!(text.contains("density = \"compact\""), "toml was: {text}");
    assert!(text.contains("zebra = false"), "toml was: {text}");

    fs::remove_dir_all(&dir).expect("clean up scratch dir");
}

#[test]
fn unparsable_file_falls_back_and_is_backed_up() {
    let dir = scratch_dir("bad-file");
    let path = config_file(&dir);
    fs::write(&path, "volume = not a number").expect("write bad config");

    assert_eq!(load(&path), Config::default());
    assert!(!path.exists(), "bad file should have been renamed");
    assert!(
        path.with_extension("toml.bak").exists(),
        "bad file should be kept as config.toml.bak"
    );

    fs::remove_dir_all(&dir).expect("clean up scratch dir");
}

#[test]
fn save_creates_missing_directories() {
    let dir = scratch_dir("nested");
    let path = dir.join("emusic").join("config.toml");

    save(&path, &Config::default()).expect("save config");
    assert_eq!(load(&path), Config::default());

    fs::remove_dir_all(&dir).expect("clean up scratch dir");
}

#[test]
fn capture_leaves_the_volatile_session_out_of_the_settings_snapshot() {
    let player = player_with_session(r"C:\music\song.flac", Duration::from_secs(12), true);

    let config = Config::capture(&AppState::default(), &player);

    // The session position changes every frame, so it must not take part in
    // the per-frame dirty check.
    assert_eq!(config.last_session, None);
    assert!(config.resume_playback);
}

#[test]
fn session_capture_reads_the_whole_queue() {
    let player = player_with_session(r"C:\music\song.flac", Duration::from_secs(7), false);

    let session = PlaybackSession::capture(&player).expect("a loaded track is a session");

    assert_eq!(session.position(), Duration::from_secs(7));
    assert!(!session.queue.is_empty());
    // Nothing loaded and an empty queue means nothing to resume.
    assert_eq!(PlaybackSession::capture(&MockPlayer::default()), None);
}

#[test]
fn apply_to_player_restores_the_saved_session_and_autoplays() {
    let config = Config {
        autoplay_on_restore: true,
        last_session: Some(PlaybackSession {
            queue: one_track_queue(r"C:\music\song.flac"),
            position_secs: 12.0,
        }),
        ..Config::default()
    };
    let mut player = MockPlayer::default();

    config.apply_to_player(&mut player);

    assert_eq!(player.status(), PlaybackStatus::Playing);
    assert_eq!(player.position(), Duration::from_secs(12));
    assert_eq!(
        player.now_playing().map(|np| np.path.as_str()),
        Some(r"C:\music\song.flac")
    );
}

#[test]
fn apply_to_player_restores_the_saved_session_paused_without_autoplay() {
    let config = Config {
        autoplay_on_restore: false,
        last_session: Some(PlaybackSession {
            queue: one_track_queue(r"C:\music\song.flac"),
            position_secs: 12.0,
        }),
        ..Config::default()
    };
    let mut player = MockPlayer::default();

    config.apply_to_player(&mut player);

    assert_eq!(player.status(), PlaybackStatus::Paused);
    assert_eq!(player.position(), Duration::from_secs(12));
}

#[test]
fn apply_to_player_skips_the_session_when_resuming_is_off() {
    let config = Config {
        resume_playback: false,
        last_session: Some(PlaybackSession {
            queue: one_track_queue(r"C:\music\song.flac"),
            position_secs: 12.0,
        }),
        ..Config::default()
    };
    let mut player = MockPlayer::default();

    config.apply_to_player(&mut player);

    assert!(player.now_playing().is_none());
}

#[test]
fn saved_milkdrop_strip_mode_loads_as_spectrum() {
    let dir = scratch_dir("milkdrop-migration");
    let path = config_file(&dir);
    fs::write(
        &path,
        "visualizer_enabled = true\nvisualizer = \"milkdrop\"\n",
    )
    .expect("write old config");

    let config = load(&path);
    assert!(
        config.visualizer_enabled,
        "the rest of the file still loads"
    );
    assert_eq!(config.visualizer, VisualizerMode::Spectrum);

    fs::remove_dir_all(&dir).expect("clean up scratch dir");
}

#[test]
fn old_fullscreen_projectm_layout_loads_as_window_mode() {
    let config: Config = toml::from_str(
        r#"
            [projectm_layout]
            visible = true
            dock = "panel"
            fullscreen = true

            [projectm_layout.fullscreen_monitor]
            device = '\\.\DISPLAY2'
            name = "DELL U2720Q"
        "#,
    )
    .expect("a config from before #515 still loads");
    assert_eq!(
        config.projectm_layout,
        VizLayout {
            visible: true,
            dock: VizDock::Window,
        }
    );
    let saved = toml::to_string(&config).expect("serializes");
    assert!(!saved.contains("fullscreen"), "{saved}");
}

#[test]
fn apply_to_state_restores_and_sanitizes_projectm() {
    let config = Config {
        projectm_layout: VizLayout {
            visible: true,
            dock: VizDock::Window,
        },
        projectm: ProjectMSettings {
            fps_cap: 0,
            ..ProjectMSettings::default()
        },
        ..Config::default()
    };
    let mut state = AppState::default();
    config.apply_to_state(&mut state);

    assert!(state.projectm.layout.visible);
    assert_eq!(state.projectm.layout.dock, VizDock::Window);
    assert_eq!(state.projectm.settings.fps_cap, 10);
}
