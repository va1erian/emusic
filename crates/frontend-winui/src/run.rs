//! The WinUI entry point: bootstrap the runtime, start XAML, build the
//! window and hand the shell to the model.

use std::path::PathBuf;

use anyhow::Context as _;
use emusic_ui::backend::ipc::IpcMessage;
use emusic_ui::shell::Shell;
use emusic_ui::startup::Startup;
use emusic_winui::bootstrap::{RUNTIME_2_FAMILY, RuntimeGuard};

use crate::waker::XamlWaker;

/// Opens the main window with WinUI 3 and runs until it closes.
pub fn run(startup: Startup) -> anyhow::Result<()> {
    let runtime = RuntimeGuard::initialize(RUNTIME_2_FAMILY)
        .context("WinUI needs the Windows App Runtime 2.x installed")?;
    tracing::info!(package = %runtime.package_full_name, "Windows App Runtime bootstrapped");
    emusic_winui::init_sta().context("RoInitialize")?;

    // `Application::Start` takes a re-callable closure; the startup is
    // consumed by the one launch.
    let startup = std::cell::RefCell::new(Some(startup));
    emusic_winui::app::run(move || {
        let Some(startup) = startup.borrow_mut().take() else {
            return Ok(());
        };
        launch(startup)
    })
    .context("XAML application")?;
    drop(runtime);
    Ok(())
}

/// Builds the backends, the shell and the window, the same way the other
/// frontends do.
fn launch(startup: Startup) -> windows_core::Result<()> {
    let Startup {
        config,
        config_path,
        ipc,
        files,
        enqueue,
        waker,
        mock,
    } = startup;

    let backends = emusic_ui::backend::build(mock, waker.handle());
    let mut shell = Shell::new(
        backends.library,
        backends.player,
        config,
        config_path,
        waker.clone(),
    );
    if let Some(notice) = backends.notice {
        shell.set_backend_notice(notice);
    }
    if let Some(ipc) = ipc {
        shell.attach_ipc(ipc);
    }
    if !files.is_empty() {
        shell.handle_ipc_message(IpcMessage {
            enqueue,
            files,
            cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        });
    }

    let ui = crate::ui::build(1100, 720)?;
    let xaml_waker = XamlWaker::for_current_thread()?;
    waker.bind(xaml_waker.clone());
    crate::model::install(shell, ui, xaml_waker)
}
