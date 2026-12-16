//! Shared UI state (#94, #97): the toolkit-agnostic [`AppState`] shell plus
//! the smaller state types it is built from — appearance ([`Accent`],
//! [`Theme`], [`Palette`]), [`Command`] messages, [`View`] routing, panel
//! visibility, search popup, settings tabs, visualizer mode, the central
//! keyboard-shortcut table and the projectM visualization.

mod appearance;
mod command;
mod metrics;
mod palette;
mod panels;
pub mod projectm;
mod queue_split;
mod search;
mod settings;
mod shortcuts;
mod view;
mod visualizer;
mod window;

pub use appearance::{Accent, DEFAULT_ACCENT, DEFAULT_ACCENT_TINT_STRENGTH, Rgb, Theme};
pub use command::Command;
pub use metrics::{Appearance, Density, FontSize, Metrics};
pub use palette::{Palette, Rgba};
pub use panels::{PanelKind, PanelVisibility};
pub use projectm::{ProjectMState, VizCommand};
pub use queue_split::{
    DEFAULT_QUEUE_HEIGHT, MAX_QUEUE_HEIGHT, MIN_QUEUE_HEIGHT, MIN_SUMMARY_HEIGHT,
    clamp_queue_height, displayed_queue_height, drag_queue_height, sanitize_queue_height,
};
pub use search::{SearchPopupItem, SearchPopupState};
pub use settings::SettingsTab;
pub use shortcuts::{
    SEEK_STEP_SECS, SHORTCUTS, Shortcut, ShortcutAction, ShortcutKey, VOLUME_STEP, shortcut_command,
};
pub use view::View;
pub use visualizer::VisualizerMode;
pub use window::WindowGeometry;

use std::path::PathBuf;

use emusic_player::tracker::TrackerSettings;

use crate::panels::navigator::Navigator;
use crate::panels::status_bar::StatusBar as StatusBarModel;
use crate::panels::top_bar::TopBar;
use crate::state::projectm::VizSurface;
use crate::views::album_grid::AlbumGrid;
use crate::views::artists::ArtistsView;
use crate::views::folders::FoldersView;
use crate::views::genres::GenresView;
use crate::views::history::HistoryState;
use crate::views::most_played::MostPlayedState;
use crate::views::music::MusicView;
use crate::views::playlist::PlaylistView;
use crate::views::starred::StarredView;

#[cfg(test)]
mod tests;

/// Default navigator (left panel) width, in DIP.
pub const DEFAULT_NAVIGATOR_WIDTH: f32 = 220.0;
/// Default now-playing (right panel) width, in DIP.
pub const DEFAULT_RIGHT_PANEL_WIDTH: f32 = 280.0;
/// Bounds a dragged navigator width is clamped to, in DIP.
pub const MIN_NAVIGATOR_WIDTH: f32 = 140.0;
pub const MAX_NAVIGATOR_WIDTH: f32 = 480.0;
/// Bounds a dragged right-panel width is clamped to, in DIP.
pub const MIN_RIGHT_PANEL_WIDTH: f32 = 200.0;
pub const MAX_RIGHT_PANEL_WIDTH: f32 = 560.0;

/// Everything the shell needs beyond the player/library data itself.
pub struct AppState {
    pub view: View,
    /// The playlist the Playlist view shows (#473); `None` when no playlist
    /// is selected.
    pub selected_playlist: Option<u64>,
    pub theme: Theme,
    /// Follow the host's colour scheme and accent; `None` is the host's
    /// choice (see [`Config::follow_system`](crate::config::Config)).
    pub follow_system: Option<bool>,
    pub accent: Accent,
    /// Whether the win32 window's acrylic bands are tinted with the accent
    /// (#355).
    pub accent_tint: bool,
    /// The accent tint's strength, `0..=255` (#355); ignored when
    /// [`AppState::accent_tint`] is off.
    pub accent_tint_strength: u8,
    /// Font size, list density and zebra striping (#309).
    pub appearance: Appearance,
    pub panels: PanelVisibility,
    /// Navigator (left panel) width, in DIP; dragged by its splitter (#342).
    pub navigator_width: f32,
    /// Now-playing (right panel) width, in DIP; dragged by its splitter (#342).
    pub right_panel_width: f32,
    /// Preferred height of the now-playing panel's queue list, in DIP; set by
    /// dragging the splitter above it (#514). The frontend lays out
    /// [`displayed_queue_height`] of it, which fits the current panel.
    pub queue_height: f32,
    pub search_query: String,
    /// Number of tracks the Music view's search box currently matches;
    /// `None` when no query is active. Set by the Music view each frame,
    /// read by the status bar.
    pub search_result_count: Option<usize>,
    /// The global search popup (#22).
    pub search_popup: crate::views::search_popup::SearchPopup,
    /// The left navigator's selection state (#104).
    pub navigator: Navigator,
    /// The bottom status bar's part texts (#104).
    pub status_bar: StatusBarModel,
    /// The top transport bar model (#104): the live transport snapshot and its
    /// display helpers, synced from the player each frame.
    pub top_bar: TopBar,
    /// Library folders mirrored from [`crate::config::Config`] so the
    /// persisted list survives round-trips through [`Config::capture`].
    ///
    /// [`Config::capture`]: crate::config::Config::capture
    pub library_folders: Vec<PathBuf>,
    /// Remote `emusic-server` servers mirrored from [`crate::config::Config`]
    /// so the persisted list survives round-trips (#391).
    ///
    /// [`Config::capture`]: crate::config::Config::capture
    pub remote_servers: Vec<crate::remote::RemoteServer>,
    /// When set, ignore the local library folders and show only remote tracks
    /// (#391). Mirrored from [`crate::config::Config`] so it round-trips.
    pub server_only: bool,
    /// Settings sub-page shown while [`View::Settings`] is active (#137).
    /// Transient UI state, not persisted.
    ///
    /// [`View::Settings`]: crate::state::View
    pub settings_tab: SettingsTab,
    /// Whether closing and reopening the app should restore the last played
    /// track and position (#190). Mirrored from [`crate::config::Config`] so
    /// the setting round-trips through [`Config::capture`].
    ///
    /// [`Config::capture`]: crate::config::Config::capture
    pub resume_playback: bool,
    /// Whether a restored session (#214) starts playing instead of coming
    /// back paused. Off by default; mirrored from [`crate::config::Config`]
    /// so it round-trips.
    ///
    /// [`Config::capture`]: crate::config::Config::capture
    pub autoplay_on_restore: bool,
    /// Whether the transport bar shows the waveform seek strip (on by
    /// default); off, it shows the plain slider and the player skips the
    /// second decode. Mirrored from [`crate::config::Config`].
    pub waveform_seek: bool,
    /// Last known window geometry (#214), recorded by the frontend and
    /// applied when it builds the window on the next launch.
    pub window: WindowGeometry,
    /// Last known geometry of the independent visualization window (#303),
    /// recorded while it is open and applied when it is next opened.
    pub viz_window: WindowGeometry,
    /// Whether the status-bar visualizer strip (#25) is shown at all. Off by
    /// default: an animated strip needs a continuous repaint while playing,
    /// which costs CPU even when the user is not looking at it.
    pub visualizer_enabled: bool,
    /// Visualizer strip mode (#25), cycled by clicking the strip.
    pub visualizer: VisualizerMode,
    /// Transient visualizer rendering state (peak-hold caps), not persisted.
    pub visualizer_state: crate::panels::visualizer::VisualizerState,
    /// The projectM visualization (#295): placement, settings and the
    /// frontend-reported engine status.
    pub projectm: ProjectMState,
    /// The Music view (#99): its column browser and track table, composed.
    pub music: MusicView,
    /// The Albums view's grid, sort and thumbnail cache (#17).
    pub album_grid: AlbumGrid,
    /// The Folders view (#101): its directory tree and track table.
    pub folders: FoldersView,
    /// The Artists view's name-sorted artist list (#104).
    pub artists: ArtistsView,
    /// The Genres view's name-sorted genre list (#104).
    pub genres: GenresView,
    /// The Starred view (#104, #131): its track table and count.
    pub starred: StarredView,
    /// The Playlist view model (#473).
    pub playlist: PlaylistView,
    /// The Most Played view's window selector + track table (#24).
    pub most_played: MostPlayedState,
    /// The History view's confirmation flag (#24).
    pub history: HistoryState,
    /// Commands queued during this frame's `ui()`, drained at the end.
    pub pending: Vec<Command>,
    /// The open single-track tag editor dialog (#172), if any. Owned by the
    /// shell (not a track table) because the shell drains the backend's
    /// tag-edit results into it.
    pub tag_editor: Option<crate::tag_editor::TagEditorState>,
    /// Whether the File -> Database info dialog is open. Transient, not
    /// persisted.
    pub database_info_open: bool,
    /// Persistent state for the right-hand now-playing panel (artwork cache,
    /// collapsible section flags, ...).
    pub now_playing: crate::views::now_playing::NowPlayingView,
    /// Tracker module playback settings (Settings → Tracker playback),
    /// applied live to the player and persisted.
    pub tracker_settings: TrackerSettings,
    /// Soundfont (`.sf2`/`.sf3`/`.sfz`) MIDI files are rendered with
    /// (Settings > Playback); `None` falls back to one next to the BASS DLLs.
    pub midi_soundfont: Option<PathBuf>,
    /// Most recently used soundfonts, newest first, for quick switching
    /// (Settings > Playback). Capped at [`RECENT_SOUNDFONTS_LIMIT`].
    pub recent_soundfonts: Vec<PathBuf>,
    /// HVSC Songlengths database path (#192): the `Songlengths.md5` file or an
    /// HVSC root to auto-detect it in; `None` leaves SID lengths unknown.
    /// Mirrored from [`crate::config::Config`] so it round-trips.
    ///
    /// [`Config`]: crate::config::Config
    pub songlengths_path: Option<PathBuf>,
    /// Fallback play length, in seconds, for SID tunes with no Songlengths
    /// entry (#192).
    pub sid_fallback_secs: u32,
}

/// Maximum number of entries kept in [`AppState::recent_soundfonts`].
pub const RECENT_SOUNDFONTS_LIMIT: usize = 8;

impl Default for AppState {
    fn default() -> Self {
        Self {
            view: View::Music,
            selected_playlist: None,
            theme: Theme::Dark,
            follow_system: None,
            accent: Accent::default(),
            accent_tint: false,
            accent_tint_strength: DEFAULT_ACCENT_TINT_STRENGTH,
            appearance: Appearance::default(),
            panels: PanelVisibility::default(),
            navigator_width: DEFAULT_NAVIGATOR_WIDTH,
            right_panel_width: DEFAULT_RIGHT_PANEL_WIDTH,
            queue_height: DEFAULT_QUEUE_HEIGHT,
            search_query: String::new(),
            search_result_count: None,
            search_popup: crate::views::search_popup::SearchPopup::default(),
            navigator: Navigator::default(),
            status_bar: StatusBarModel::default(),
            top_bar: TopBar::default(),
            library_folders: Vec::new(),
            remote_servers: Vec::new(),
            server_only: false,
            settings_tab: SettingsTab::default(),
            resume_playback: true,
            autoplay_on_restore: false,
            waveform_seek: true,
            window: WindowGeometry::default(),
            viz_window: WindowGeometry::default(),
            visualizer_enabled: false,
            visualizer: VisualizerMode::default(),
            visualizer_state: crate::panels::visualizer::VisualizerState::default(),
            projectm: ProjectMState::default(),
            music: MusicView::default(),
            album_grid: AlbumGrid::default(),
            folders: FoldersView::default(),
            artists: ArtistsView::default(),
            genres: GenresView::default(),
            starred: StarredView::default(),
            playlist: PlaylistView::default(),
            most_played: MostPlayedState::default(),
            history: HistoryState::default(),
            pending: Vec::new(),
            tag_editor: None,
            database_info_open: false,
            now_playing: crate::views::now_playing::NowPlayingView::default(),
            tracker_settings: TrackerSettings::default(),
            midi_soundfont: None,
            recent_soundfonts: Vec::new(),
            songlengths_path: None,
            sid_fallback_secs: emusic_player::sid::DEFAULT_TUNE_LENGTH.as_secs() as u32,
        }
    }
}

impl AppState {
    pub fn push(&mut self, cmd: Command) {
        self.pending.push(cmd);
    }

    /// Applies every queued command to the local (non-player, non-library)
    /// bits of state. Player/library commands are applied by the caller,
    /// which owns those trait objects.
    pub fn apply_local(&mut self, cmd: &Command) {
        match cmd {
            Command::SetView(view) => self.view = *view,
            Command::SelectPlaylist(id) => {
                self.view = View::Playlist;
                self.selected_playlist = Some(*id);
            }
            Command::OpenSettings(tab) => {
                self.view = View::Settings;
                self.settings_tab = *tab;
            }
            // Choosing a scheme by hand leaves the host's.
            Command::ToggleTheme => {
                self.theme = self.theme.toggled();
                self.follow_system = Some(false);
            }
            Command::SetFollowSystem(on) => self.follow_system = Some(*on),
            Command::SetAccent(accent) => self.accent = *accent,
            Command::SetAccentTint(on) => self.accent_tint = *on,
            Command::SetAccentTintStrength(strength) => self.accent_tint_strength = *strength,
            Command::CycleVisualizer => self.visualizer = self.visualizer.next(),
            Command::Viz(cmd) => {
                let before = self.projectm.surface();
                self.projectm.apply(cmd);
                // Docking (or showing) the visualization in the panel must put
                // it on screen: reveal a hidden right panel, or it would vanish
                // (#515).
                if before != Some(VizSurface::Panel)
                    && self.projectm.surface() == Some(VizSurface::Panel)
                {
                    self.panels.right_panel = true;
                }
            }
            Command::TogglePanel(kind) => match kind {
                PanelKind::Navigator => self.panels.navigator = !self.panels.navigator,
                PanelKind::RightPanel => self.panels.right_panel = !self.panels.right_panel,
                PanelKind::NextTracks => self.panels.next_tracks = !self.panels.next_tracks,
                PanelKind::StatusBar => self.panels.status_bar = !self.panels.status_bar,
            },
            Command::SetSearchQuery(query) => self.search_query = query.clone(),
            Command::GoToArtist(name) => {
                self.view = View::Artists;
                self.search_query = name.clone();
            }
            Command::GoToAlbum { name, artist } => {
                self.view = View::Albums;
                self.album_grid.select_album(name, artist);
            }
            Command::ToggleColumnBrowser => {
                self.music.browser.visible = !self.music.browser.visible;
            }
            Command::LibraryAddFolder(path) => {
                if !self.library_folders.contains(path) {
                    self.library_folders.push(path.clone());
                }
            }
            Command::LibraryRemoveFolder(path) => {
                self.library_folders.retain(|folder| folder != path);
            }
            Command::AddRemoteServer(server) => {
                if !self.remote_servers.iter().any(|s| s.id == server.id) {
                    self.remote_servers.push(server.clone());
                }
            }
            Command::RemoveRemoteServer(id) => {
                self.remote_servers.retain(|server| server.id != *id);
            }
            Command::SetServerOnly(on) => self.server_only = *on,
            Command::SetTrackerSettings(settings) => self.tracker_settings = *settings,
            Command::SetMidiSoundfont(path) => {
                if let Some(path) = path {
                    self.recent_soundfonts.retain(|recent| recent != path);
                    self.recent_soundfonts.insert(0, path.clone());
                    self.recent_soundfonts.truncate(RECENT_SOUNDFONTS_LIMIT);
                }
                self.midi_soundfont = path.clone();
            }
            Command::SetSonglengthsPath(path) => self.songlengths_path = path.clone(),
            Command::SetSidFallbackSecs(secs) => self.sid_fallback_secs = (*secs).max(1),
            Command::SetWaveformSeek(on) => self.waveform_seek = *on,
            _ => {}
        }
    }
}
