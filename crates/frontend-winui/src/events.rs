//! What the controls report, queued for the next tick.
//!
//! XAML event handlers must be `Send` closures, so they cannot hold the
//! UI-thread model. They run on the UI thread all the same, so they push a
//! [`UiEvent`] into a thread-local inbox and ask for a tick; the model drains
//! the inbox at the start of [`Model::tick`](crate::model::Model). This also
//! keeps a handler raised synchronously from inside a tick from re-entering
//! the model.

use std::cell::RefCell;

use emusic_winui::Microsoft::UI::Xaml::Controls::{ItemClickEventHandler, ListView};
use windows_collections::IVectorView;
use windows_core::IInspectable;

/// One user intent from the WinUI controls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiEvent {
    PlayPause,
    Next,
    Previous,
    /// A track-list row was clicked; its index in display order.
    RowActivated(usize),
    /// The search box text changed through typing.
    Search(String),
    /// The main window is closing.
    Closed,
}

thread_local! {
    static INBOX: RefCell<Vec<UiEvent>> = const { RefCell::new(Vec::new()) };
    /// The rows currently bound to the track list, to map a clicked item back
    /// to its index.
    static ROWS: RefCell<Option<IVectorView<IInspectable>>> = const { RefCell::new(None) };
}

/// Queues `event` and asks for a tick.
pub fn post(event: UiEvent) {
    INBOX.with(|inbox| inbox.borrow_mut().push(event));
    crate::model::request_tick();
}

/// Takes every queued event, oldest first.
pub fn drain() -> Vec<UiEvent> {
    INBOX.with(|inbox| std::mem::take(&mut *inbox.borrow_mut()))
}

/// Records the rows just bound to the track list.
pub fn set_rows(rows: IVectorView<IInspectable>) {
    ROWS.with(|slot| *slot.borrow_mut() = Some(rows));
}

/// Reports clicks on `list` as [`UiEvent::RowActivated`].
pub fn on_row_click(list: &ListView) -> windows_core::Result<()> {
    list.ItemClick(&ItemClickEventHandler::new(|_, args| {
        let item = args.ok()?.ClickedItem()?;
        if let Some(row) = row_index(&item) {
            post(UiEvent::RowActivated(row));
        }
        Ok(())
    }))?;
    Ok(())
}

fn row_index(item: &IInspectable) -> Option<usize> {
    ROWS.with(|slot| {
        let rows = slot.borrow();
        let rows = rows.as_ref()?;
        let mut index = 0u32;
        // The list hands back the very object it was given, so identity
        // (`IndexOf`) is enough.
        let found = rows.IndexOf(item, &mut index).ok()?;
        found.then_some(index as usize)
    })
}
