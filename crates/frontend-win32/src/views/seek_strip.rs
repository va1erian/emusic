//! The transport bar's waveform seek strip: the loaded track's whole-length
//! overview drawn as one mirrored bar per pixel column, the played part in the
//! accent colour, clicked or dragged to jump anywhere in the track.
//!
//! It replaces the plain seek slider for every seekable track of known length.
//! Until the player has decoded the overview (see [`TopBar::waveform`]), and
//! for formats with none (MIDI), it draws a flat line that seeks all the same,
//! so the bar doesn't swap controls on every track change. The geometry
//! (column reduction, pointer to track fraction) is shared in [`emusic_ui::panels::waveform`]; this view only
//! paints it with GDI and maps the pointer to [`Msg::SeekStrip`].

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use emusic_ui::panels::top_bar::TopBar;
use emusic_ui::panels::waveform::{column_heights, fraction_at, played_columns};
use win32ui::accessibility::{AccessCx, Action, Node, Role};
use win32ui::gdi::Canvas;
use win32ui::prelude::*;
use win32ui::{Custom, CustomWidget, Input, MouseButton, Rect, Size, Theme, WidgetCx};

use crate::app::Msg;

/// The strip's height, in design units: most of the 40-DIP band, so the
/// waveform's shape is readable.
pub const HEIGHT: f32 = 28.0;
/// The strip's natural width before the bar stretches it, in design units.
const MIN_WIDTH: f32 = 120.0;
/// How far the unplayed bars fade from the secondary text colour towards the
/// strip background (`0.0` = full contrast).
const UNPLAYED_FADE: f32 = 0.45;

/// The strip's corner radius, as a fraction of its height: slightly rounded.
const CORNER_RADIUS_DIVISOR: i32 = 7;
/// How far the border fades from the secondary text colour towards the field
/// (`0.0` = full contrast): a subtle outline, as on the search box.
const BORDER_FADE: f32 = 0.7;

/// The rectangle the waveform is drawn in and pointer positions map onto:
/// `bounds` inset clear of the rounded corners and the 1px border.
fn waveform_area(bounds: Rect) -> Rect {
    let inset_x = corner_radius(bounds) + 1;
    Rect::new(
        bounds.left + inset_x,
        bounds.top + 2,
        (bounds.right - inset_x).max(bounds.left + inset_x),
        (bounds.bottom - 2).max(bounds.top + 2),
    )
}

/// The corner radius for a strip of `bounds`' height.
fn corner_radius(bounds: Rect) -> i32 {
    (bounds.height() / CORNER_RADIUS_DIVISOR).max(3)
}

/// The overview reduced to one height per pixel column, cached per width.
#[derive(Default)]
struct Columns {
    width: i32,
    heights: Vec<f32>,
}

/// The owner-drawn strip.
struct SeekStrip {
    peaks: RefCell<Option<Arc<[f32]>>>,
    columns: RefCell<Columns>,
    /// Played fraction of the track, from the transport snapshot.
    played: Cell<f64>,
    /// The width the strip last painted at, so a position update repaints
    /// only when the playhead moves a whole column.
    width: Cell<i32>,
    /// The pointer's column while it hovers the strip.
    hover: Cell<Option<i32>>,
    /// While a drag runs: the fraction under the pointer, shown in place of
    /// the playback position so the playhead tracks the pointer.
    dragging: Cell<Option<f64>>,
}

impl SeekStrip {
    /// The fraction the playhead is drawn at.
    fn shown_fraction(&self) -> f64 {
        self.dragging.get().unwrap_or(self.played.get())
    }

    /// Moves the dragged playhead to the pointer, without seeking yet: the
    /// seek happens once, on release, so a drag doesn't flood the player
    /// with seeks (each one re-buffers, which stutters on network shares).
    fn drag_to(&self, x: i32, cx: &WidgetCx<f64>) {
        let area = waveform_area(cx.bounds());
        let fraction = fraction_at(x - area.left, area.width());
        if self.dragging.replace(Some(fraction)) != Some(fraction) {
            cx.invalidate();
        }
    }

    /// Ends the drag; when `commit` is set, seeks to where it was released.
    fn end_drag(&self, commit: bool, cx: &mut WidgetCx<f64>) {
        if let Some(fraction) = self.dragging.take()
            && commit
        {
            // Show the target right away rather than flashing back to the
            // old position until the next transport snapshot catches up.
            self.played.set(fraction);
            cx.emit(fraction);
        }
        cx.invalidate();
    }
}

impl CustomWidget for SeekStrip {
    type Event = f64;

    fn paint(&self, canvas: &Canvas, bounds: Rect, theme: &Theme) {
        // The strip is an opaque child over the band: its corners take the
        // band's colour, so only the rounded field shows.
        canvas.fill_rect(bounds, theme.background);
        let border = theme
            .text_secondary
            .lerp(theme.input_background, BORDER_FADE);
        canvas.round_rect(
            bounds,
            corner_radius(bounds),
            theme.input_background,
            Some(border),
        );
        let bounds = waveform_area(bounds);
        let width = bounds.width();
        self.width.set(width);
        let mut columns = self.columns.borrow_mut();
        if columns.width != width || columns.heights.is_empty() {
            let count = usize::try_from(width).unwrap_or(0);
            // Until the overview arrives (or for a format with none) every
            // column is silent: a flat line that still seeks.
            let heights = match self.peaks.borrow().as_deref() {
                Some(peaks) => column_heights(peaks, count),
                None => vec![0.0; count],
            };
            *columns = Columns { width, heights };
        }

        let played = played_columns(self.shown_fraction(), columns.heights.len());
        let unplayed = theme
            .text_secondary
            .lerp(theme.input_background, UNPLAYED_FADE);
        let mid = (bounds.top + bounds.bottom) / 2;
        let half = (bounds.height() / 2).max(1) as f32;
        for (index, height) in columns.heights.iter().enumerate() {
            let x = bounds.left + index as i32;
            let reach = ((height * half).round() as i32).max(1);
            let color = if index < played {
                theme.accent
            } else {
                unplayed
            };
            canvas.fill_rect(Rect::new(x, mid - reach, x + 1, mid + reach), color);
        }

        if let Some(x) = self.hover.get() {
            let x = bounds.left + x;
            canvas.fill_rect(
                Rect::new(x, bounds.top, x + 1, bounds.bottom),
                theme.text_secondary,
            );
        }
        let playhead = (bounds.left + played as i32).min(bounds.right - 1);
        canvas.fill_rect(
            Rect::new(playhead, bounds.top, playhead + 1, bounds.bottom),
            theme.text,
        );
    }

    fn input(&self, input: Input, cx: &mut WidgetCx<f64>) {
        match input {
            Input::MouseDown {
                x,
                button: MouseButton::Left,
                ..
            } => {
                cx.capture();
                self.drag_to(x, cx);
            }
            Input::MouseMove { x, .. } => {
                if self.dragging.get().is_some() {
                    self.drag_to(x, cx);
                }
                let area = waveform_area(cx.bounds());
                let column = (x - area.left).clamp(0, (area.width() - 1).max(0));
                if self.hover.replace(Some(column)) != Some(column) {
                    cx.invalidate();
                }
            }
            Input::MouseUp {
                x,
                button: MouseButton::Left,
                ..
            } if self.dragging.get().is_some() => {
                self.drag_to(x, cx);
                // Commit before releasing capture: the release raises
                // `CaptureChanged`, which would otherwise cancel the drag.
                self.end_drag(true, cx);
                cx.release_capture();
            }
            // Capture taken away mid-drag (Alt+Tab, a dialog): cancel.
            Input::CaptureChanged if self.dragging.get().is_some() => self.end_drag(false, cx),
            Input::MouseLeave if self.hover.take().is_some() => cx.invalidate(),
            _ => {}
        }
    }

    fn accessibility(&self, cx: &AccessCx) -> Option<Node> {
        Some(
            Node::new(Role::Slider, "Seek")
                .id("seek-waveform")
                .range(0.0, 100.0, self.shown_fraction() * 100.0, 1.0)
                .help("Click or drag the waveform to seek")
                .bounds(cx.bounds()),
        )
    }

    fn accessibility_action(
        &self,
        _path: &[usize],
        action: Action,
        cx: &mut WidgetCx<f64>,
    ) -> bool {
        match action {
            Action::SetRange(percent) => {
                cx.emit((percent / 100.0).clamp(0.0, 1.0));
                true
            }
            _ => false,
        }
    }

    fn preferred_size(&self, dpi: u32) -> Option<Size> {
        Some(Size::new(
            dip(MIN_WIDTH).to_px(dpi).value(),
            dip(HEIGHT).to_px(dpi).value(),
        ))
    }
}

/// The waveform strip hosted in the transport bar's seek slot.
pub struct SeekStripView {
    custom: Custom<SeekStrip, Msg>,
}

impl SeekStripView {
    /// Creates the (empty) strip; a click or drag raises
    /// [`Msg::SeekStrip`] with the track fraction under the pointer.
    pub fn new(ui: &mut Ui<Msg>) -> win32ui::Result<Self> {
        let widget = SeekStrip {
            peaks: RefCell::new(None),
            columns: RefCell::new(Columns::default()),
            played: Cell::new(0.0),
            width: Cell::new(0),
            hover: Cell::new(None),
            dragging: Cell::new(None),
        };
        let custom = Custom::new(ui, widget)?.on_event(|fraction| Some(Msg::SeekStrip(fraction)));
        Ok(Self { custom })
    }

    /// Mirrors the transport snapshot: a new overview repaints the whole
    /// strip, a position change only once the playhead crosses a column.
    pub fn sync(&self, top_bar: &TopBar) {
        let widget = self.custom.widget();
        let widget = widget.borrow();
        let peaks = top_bar.waveform();
        let mut dirty = {
            let mut current = widget.peaks.borrow_mut();
            let same = match (current.as_ref(), peaks) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            };
            if !same {
                *current = peaks.cloned();
                *widget.columns.borrow_mut() = Columns::default();
            }
            !same
        };

        let width = usize::try_from(widget.width.get()).unwrap_or(0);
        let before = played_columns(widget.played.get(), width);
        let played = top_bar.played_fraction();
        widget.played.set(played);
        dirty |= played_columns(played, width) != before;
        drop(widget);
        if dirty {
            self.custom.invalidate();
        }
    }
}

impl AsControl for SeekStripView {
    fn control(&self) -> &Control {
        self.custom.control()
    }
}
