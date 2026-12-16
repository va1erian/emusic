//! The UI-thread model: owns the [`Shell`] and maps each tick's
//! [`Changes`] onto the WinUI controls.
//!
//! The model lives in a thread-local because every entry point (the
//! dispatcher tick, the timer, event handlers) arrives as a `Send` closure on
//! the UI thread and cannot capture it.

use std::cell::RefCell;
use std::time::Instant;

use emusic_ui::library_api::TrackInfo;
use emusic_ui::player_api::PlaybackStatus;
use emusic_ui::shell::{Changes, Shell};
use emusic_ui::views::music::MusicMsg;
use emusic_ui::views::track_table::TrackTableMsg;
use emusic_ui::views::{Commands, Ctx};
use emusic_ui::waker::Waker as _;
use emusic_winui::Microsoft::UI::Dispatching::DispatcherQueueTimer;
use windows::Foundation::{PropertyValue, TimeSpan, TypedEventHandler};
use windows_collections::IVectorView;
use windows_core::{HSTRING, IInspectable, Result};

use crate::events::{self, UiEvent};
use crate::ui::Ui;
use crate::waker::XamlWaker;

/// The shell plus the controls it drives.
pub struct Model {
    shell: Shell,
    ui: Ui,
    /// One-shot timer re-armed from each tick's `next_wake`.
    timer: DispatcherQueueTimer,
    /// What the track list shows: (view revision, row count).
    bound: Option<(u64, usize)>,
    started: bool,
}

thread_local! {
    static MODEL: RefCell<Option<Model>> = const { RefCell::new(None) };
    static WAKER: RefCell<Option<XamlWaker>> = const { RefCell::new(None) };
}

/// Installs the model on the UI thread and runs its first tick.
pub fn install(shell: Shell, ui: Ui, waker: XamlWaker) -> Result<()> {
    let timer = waker_queue_timer()?;
    timer.SetIsRepeating(false)?;
    timer.Tick(
        &TypedEventHandler::<DispatcherQueueTimer, IInspectable>::new(|_, _| {
            tick_now();
            Ok(())
        }),
    )?;
    WAKER.with(|slot| *slot.borrow_mut() = Some(waker));
    MODEL.with(|slot| {
        *slot.borrow_mut() = Some(Model {
            shell,
            ui,
            timer,
            bound: None,
            started: false,
        });
    });
    tick_now();
    Ok(())
}

fn waker_queue_timer() -> Result<DispatcherQueueTimer> {
    emusic_winui::Microsoft::UI::Dispatching::DispatcherQueue::GetForCurrentThread()?.CreateTimer()
}

/// Asks for a tick on the UI thread soon (coalesced).
pub fn request_tick() {
    WAKER.with(|slot| {
        if let Some(waker) = slot.borrow().as_ref() {
            waker.wake();
        }
    });
}

/// Runs one tick now. A tick already in progress (a handler raised from
/// inside it) is not re-entered; the request is queued instead.
pub fn tick_now() {
    MODEL.with(|slot| {
        let Ok(mut model) = slot.try_borrow_mut() else {
            request_tick();
            return;
        };
        if let Some(model) = model.as_mut()
            && let Err(err) = model.tick()
        {
            tracing::warn!(%err, "WinUI tick failed");
        }
    });
}

impl Model {
    fn tick(&mut self) -> Result<()> {
        for event in events::drain() {
            self.apply(event);
        }
        let tick = self.shell.tick(Instant::now());
        let first = !std::mem::replace(&mut self.started, true);
        let all = if first { Changes::all() } else { tick.changes };

        if all.intersects(Changes::LIBRARY | Changes::SEARCH) {
            self.refresh_tracks()?;
        }
        if all.intersects(Changes::NOW_PLAYING | Changes::POSITION) {
            self.refresh_now_playing()?;
        }
        if all.intersects(Changes::LIBRARY | Changes::SEARCH | Changes::NOW_PLAYING) {
            self.refresh_status()?;
        }

        self.timer.Stop()?;
        if let Some(delay) = tick.next_wake {
            self.timer.SetInterval(TimeSpan::from(delay))?;
            self.timer.Start()?;
        }
        Ok(())
    }

    fn apply(&mut self, event: UiEvent) {
        use emusic_ui::state::Command;
        match event {
            UiEvent::PlayPause => self.shell.dispatch(Command::PlayerPlayPause),
            UiEvent::Next => self.shell.dispatch(Command::PlayerNext),
            UiEvent::Previous => self.shell.dispatch(Command::PlayerPrevious),
            UiEvent::Search(query) => self.shell.dispatch(Command::SetSearchQuery(query)),
            UiEvent::RowActivated(row) => self.activate_row(row),
            UiEvent::Closed => self.shell.save_on_exit(),
        }
    }

    fn activate_row(&mut self, row: usize) {
        let tracks: Vec<&TrackInfo> = self.shell.library.tracks().iter().collect();
        let music = &mut self.shell.state.music;
        let visible = music.visible_tracks(&tracks);
        let cx = Ctx::new(&visible, None);
        let mut out = Commands::new();
        music.update(
            MusicMsg::Table(TrackTableMsg::RowActivated(row)),
            &cx,
            &mut out,
        );
        for command in out.into_vec() {
            self.shell.state.push(command);
        }
    }

    /// Rebinds the track list when the Music view's rows changed.
    fn refresh_tracks(&mut self) -> Result<()> {
        let tracks: Vec<&TrackInfo> = self.shell.library.tracks().iter().collect();
        let music = &mut self.shell.state.music;
        music.refresh(&tracks, &self.shell.search);
        let visible = music.visible_tracks(&tracks);
        let cx = Ctx::new(&visible, None);
        music.table.refresh(&cx);

        let key = (music.revision(), music.table.len());
        if self.bound == Some(key) {
            return Ok(());
        }
        let rows = (0..music.table.len())
            .filter_map(|i| music.table.row(i, &cx))
            .map(|row| PropertyValue::CreateString(&HSTRING::from(row_text(row.track))).map(Some))
            .collect::<Result<Vec<_>>>()?;
        let rows = IVectorView::<IInspectable>::from(rows);
        self.ui.list.SetItemsSource(&rows)?;
        events::set_rows(rows);
        self.bound = Some(key);
        Ok(())
    }

    fn refresh_now_playing(&self) -> Result<()> {
        let player = self.shell.player.as_ref();
        let text = match player.now_playing() {
            Some(info) if !info.artist.is_empty() => format!("{} — {}", info.title, info.artist),
            Some(info) => info.title.clone(),
            None => String::new(),
        };
        let title = if text.is_empty() {
            "emusic (WinUI spike)".to_owned()
        } else {
            format!("{text} - emusic")
        };
        self.ui.window.SetTitle(&HSTRING::from(title))?;
        self.ui.now_playing.SetText(&HSTRING::from(text))?;
        let duration = player.duration().unwrap_or_default().as_secs_f64();
        self.ui.position.SetMaximum(duration.max(1.0))?;
        self.ui
            .position
            .SetValue(player.position().as_secs_f64().min(duration))?;
        Ok(())
    }

    fn refresh_status(&self) -> Result<()> {
        let music = &self.shell.state.music;
        let state = match self.shell.player.status() {
            PlaybackStatus::Playing => "Playing",
            PlaybackStatus::Paused => "Paused",
            PlaybackStatus::Stopped => "Stopped",
        };
        let text = match music.search_result_count() {
            Some(found) => format!("{found} of {} tracks · {state}", music.total()),
            None => format!("{} tracks · {state}", music.total()),
        };
        self.ui.status.SetText(&HSTRING::from(text))
    }
}

/// One list row: `title — artist · album   m:ss`.
fn row_text(track: &TrackInfo) -> String {
    let secs = track.duration.as_secs();
    format!(
        "{} — {} · {}   {}:{:02}",
        track.title,
        track.artist,
        track.album,
        secs / 60,
        secs % 60
    )
}
