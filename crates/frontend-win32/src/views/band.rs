//! The header band over each central view: one shared height and the nominal
//! control heights used to centre every band control vertically, so labels,
//! edits, check boxes and buttons line up on a common midline in every view.
//! Form rows (a label beside a field) centre their labels the same way.

use win32ui::prelude::*;
use win32ui::{Insets, Layout, dip};

/// Height of a central view's header band, in design units.
pub const BAND_HEIGHT: f32 = 32.0;
/// Nominal height of a single-line label.
pub const LABEL_HEIGHT: f32 = 18.0;
/// Nominal height of a single-line edit box.
pub const EDIT_HEIGHT: f32 = 24.0;
/// Nominal height of a check box.
pub const CHECKBOX_HEIGHT: f32 = 20.0;
/// Nominal height of a push button.
pub const BUTTON_HEIGHT: f32 = 26.0;
/// Nominal height of a drop-down combo box.
pub const COMBO_HEIGHT: f32 = 26.0;
/// Nominal height of a trackbar.
pub const SLIDER_HEIGHT: f32 = 28.0;

/// Wraps a band control so it is centred vertically in the [`BAND_HEIGHT`]
/// band: symmetric top/bottom margins shrink its area to `height`, and the
/// control fills that area.
pub fn centered(control: &impl AsControl, height: f32) -> Layout {
    centered_in(control, BAND_HEIGHT, height)
}

/// Wraps a control so it is centred vertically in a row `row_height` tall:
/// symmetric top/bottom margins shrink its area to `height`.
pub fn centered_in(control: &impl AsControl, row_height: f32, height: f32) -> Layout {
    let pad = ((row_height - height) / 2.0).max(0.0);
    Layout::row()
        .item(control.fill(1))
        .margins(Insets::new(dip(0.0), dip(pad), dip(0.0), dip(pad)))
}
