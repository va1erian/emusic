//! Click hit-testing and input handling for the now-playing summary (#110).
//!
//! The clickable regions are recorded by [`super::draw`] on each paint; input
//! looks them up and raises the matching [`SummaryEvent`].

use win32ui::prelude::*;

use super::{SummaryEvent, SummaryWidget};

/// A clickable region of the summary, as laid out by the last paint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Hit {
    Star,
    Artist,
    Album,
    Path,
    Properties,
    EditTags,
    SubsongPrev,
    SubsongNext,
}

impl Hit {
    fn event(self) -> SummaryEvent {
        match self {
            Hit::Star => SummaryEvent::ToggleStar,
            Hit::Artist => SummaryEvent::GoToArtist,
            Hit::Album => SummaryEvent::GoToAlbum,
            Hit::Path => SummaryEvent::OpenFolder,
            Hit::Properties => SummaryEvent::ShowProperties,
            Hit::EditTags => SummaryEvent::EditTags,
            Hit::SubsongPrev => SummaryEvent::SubsongPrev,
            Hit::SubsongNext => SummaryEvent::SubsongNext,
        }
    }
}

/// The clickable region under a client point, if any. The regions are stored
/// in document coordinates, so the scroll host's live offset (`scroll_px`, zero
/// without a scrollbar) is added to the viewport point before the lookup.
fn hit(widget: &SummaryWidget, x: i32, y: i32, scroll_px: i32) -> Option<Hit> {
    let point = Point::new(x, y + scroll_px);
    widget
        .hits
        .borrow()
        .iter()
        .find(|(rect, _)| rect.contains(point))
        .map(|(_, hit)| *hit)
}

/// Handles one input event, emitting a [`SummaryEvent`] on a completed click.
pub(super) fn handle(widget: &SummaryWidget, input: Input, cx: &mut WidgetCx<SummaryEvent>) {
    let scroll_px = cx.scroll_offset_px();
    match input {
        Input::MouseMove { x, y, .. } => {
            let hit = hit(widget, x, y, scroll_px);
            if hit != widget.hot.get() {
                widget.hot.set(hit);
                cx.invalidate();
            }
        }
        Input::MouseLeave => {
            if widget.hot.take().is_some() {
                cx.invalidate();
            }
        }
        Input::MouseDown {
            x,
            y,
            button: MouseButton::Left,
            ..
        } => widget.pressed.set(hit(widget, x, y, scroll_px)),
        Input::MouseUp {
            x,
            y,
            button: MouseButton::Left,
            ..
        } => {
            let hit = hit(widget, x, y, scroll_px);
            if hit.is_some()
                && hit == widget.pressed.take()
                && let Some(hit) = hit
            {
                cx.emit(hit.event());
            }
        }
        _ => {}
    }
}
