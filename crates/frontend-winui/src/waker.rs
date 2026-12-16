//! The frontend's [`Waker`]: schedules a tick on the UI thread's
//! `DispatcherQueue`.
//!
//! Workers (search, library scans, the player) call [`Waker::wake`] from any
//! thread. A burst of wakes is coalesced into one queued tick by the
//! `pending` flag, the same way `frontend-win32`'s posted message coalesces.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use emusic_ui::waker::Waker;
use emusic_winui::Microsoft::UI::Dispatching::{DispatcherQueue, DispatcherQueueHandler};

/// Wakes the UI by queueing a tick on its dispatcher.
#[derive(Clone)]
pub struct XamlWaker {
    queue: DispatcherQueue,
    pending: Arc<AtomicBool>,
}

impl XamlWaker {
    /// Binds to the calling (UI) thread's dispatcher queue.
    pub fn for_current_thread() -> windows_core::Result<Self> {
        Ok(Self {
            queue: DispatcherQueue::GetForCurrentThread()?,
            pending: Arc::default(),
        })
    }
}

impl Waker for XamlWaker {
    fn wake(&self) {
        if self.pending.swap(true, Ordering::AcqRel) {
            return;
        }
        let pending = Arc::clone(&self.pending);
        let handler = DispatcherQueueHandler::new(move || {
            pending.store(false, Ordering::Release);
            crate::model::tick_now();
            Ok(())
        });
        // A queue that is shutting down refuses work; the app is exiting.
        if !matches!(self.queue.TryEnqueue(&handler), Ok(true)) {
            self.pending.store(false, Ordering::Release);
        }
    }
}
