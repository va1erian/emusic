#![cfg(windows)]
#![forbid(unsafe_code)]

//! emusic's WinUI 3 frontend: a time-boxed **spike** (see
//! `docs/winui3-frontend.md`), not a supported frontend.
//!
//! It exists to answer what WinUI 3 costs emusic in binary size, memory and
//! code: a Mica window with a `NavigationView`, the Music view's track list,
//! transport buttons, search and a status line, all driven by the shared
//! [`Shell`](emusic_ui::shell::Shell) exactly like the other frontends. The
//! WinUI projection, runtime bootstrap and the `unsafe` they need live in
//! `emusic-winui`; this crate forbids `unsafe`.
//!
//! - [`run`] bootstraps the runtime and starts XAML.
//! - `ui` builds the control tree in code (there is no XAML compiler for
//!   Rust) and wires its events into `events`.
//! - `model` owns the `Shell` on the UI thread and applies each tick's
//!   [`Changes`](emusic_ui::shell::Changes) to the controls.
//! - `waker` wakes the UI thread from workers through its `DispatcherQueue`.

mod events;
mod model;
mod run;
mod ui;
mod waker;

pub use run::run;
