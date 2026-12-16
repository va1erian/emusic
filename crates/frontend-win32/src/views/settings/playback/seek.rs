//! Playback page → waveform seek bar: whether the transport bar shows the
//! track's waveform to seek on, which has the player decode every track a
//! second time (worth turning off for a library on a slow network share).

use emusic_ui::state::{AppState, Command};
use emusic_ui::views::Commands;
use win32ui::CheckBox;
use win32ui::prelude::*;

use crate::app::Msg;

use super::super::{FormRow, ROW_HEIGHT, SettingsMsg};

/// The waveform seek bar checkbox.
pub(super) struct SeekSection {
    waveform: CheckBox<Msg>,
}

impl SeekSection {
    /// Builds the checkbox.
    pub(super) fn new(ui: &mut Ui<Msg>) -> win32ui::Result<Self> {
        Ok(Self {
            waveform: CheckBox::new(
                ui,
                "Show the waveform in the seek bar (reads each track twice)",
            )?
            .on_toggle(|on| Some(Msg::Settings(SettingsMsg::WaveformSeek(on)))),
        })
    }

    /// The section's controls as form rows.
    pub(super) fn rows(&self) -> Vec<FormRow> {
        vec![(self.waveform.height(dip(ROW_HEIGHT)), ROW_HEIGHT)]
    }

    /// Mirrors the shared state onto the checkbox.
    pub(super) fn sync(&self, state: &AppState) {
        self.waveform.set_checked(state.waveform_seek);
    }

    /// Handles the waveform seek bar message.
    pub(super) fn update(&self, msg: &SettingsMsg, out: &mut Commands) -> bool {
        match msg {
            SettingsMsg::WaveformSeek(on) => out.push(Command::SetWaveformSeek(*on)),
            _ => return false,
        }
        true
    }
}
