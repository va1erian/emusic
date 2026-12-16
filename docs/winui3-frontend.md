# Exploration: a WinUI 3 frontend

Status: **spike done** (see [Spike results](#spike-results)). This note
weighs whether a third frontend, built on WinUI 3 (Windows App SDK), is worth
pursuing, and how it plugs into the existing split (see
[frontends.md](frontends.md)). The spike lives in `crates/winui` and
`crates/frontend-winui`, behind `--features emusic/winui`.

## TL;DR

- **Spike measured:** WinUI builds a 5.9 MiB exe (native: 7.3 MiB), uses
  103 MiB working set and 50 MiB private bytes on `--mock` (native: 63 and
  45 MiB), and needs the 120 MiB Windows App Runtime installed. Details and
  caveats under [Spike results](#spike-results).

- **Architecturally it fits.** `emusic-ui` is already toolkit-agnostic and
  retained-mode friendly: `Shell::tick` returns coarse `Changes` bitflags and a
  `next_wake`, view models expose `len()`/`row(i)`/`revision()`, and workers
  wake the UI through the late-bound `WakerSlot`. A WinUI frontend would be
  another `pub fn run(Startup) -> anyhow::Result<()>` crate, exactly like
  `frontend-win32`.
- **The toolkit side is the risk.** There is no official Rust projection of
  `Microsoft.UI.Xaml`. It works from Rust (the community crate
  `winio-winui3` proves it), but without the XAML compiler, `x:Bind`, the
  designer or hot reload. You build the tree in code or load loose XAML at
  runtime.
- **Two parts are hard:** the projectM visualizer, which is OpenGL with no GL
  surface in WinUI, and deployment, which adds a Windows App Runtime dependency
  next to a 5.8 MiB `release-small` exe.
- **Recommendation:** only pursue it as a **time-boxed, pure-Rust spike**
  (Route A below) with explicit go/no-go criteria. If the spike fails, drop
  the idea rather than switching to a C# shell. Weigh it against the open xui
  migration (#369): a third renderer is a third copy of every view.

## What emusic already gives a new frontend

| Seam | Where | Why it suits WinUI |
|---|---|---|
| `RunFn` contract | `crates/ui/src/startup.rs` | A new crate plugs in via `crates/app`'s cfg/feature ladder (e.g. `--features emusic/winui`). |
| `Shell` + `AppState` | `crates/ui/src/shell/` | Logic, config persistence, IPC and search are already done. The frontend only renders and dispatches `Command`s. |
| `Tick { changes, next_wake }` | `shell/tick.rs` | Maps 1:1 onto a `DispatcherQueueTimer` (one-shot, re-armed from `next_wake`) plus targeted updates per `Changes` flag. This is the retained-mode path XAML needs. |
| `Waker` | `crates/ui/src/waker.rs` | Implement as `DispatcherQueue::TryEnqueue(|| tick())`. It is `Send + Sync`, so it matches the trait. |
| View models (`TrackTable::row(i)`, `revision()`) | `crates/ui/src/views/` | Index-addressed rows let a virtualized list fetch on demand. `revision` tells it when to reset. |
| `ShellIntegration` / `winshell` | `crates/platform`, `crates/winshell` | SMTC, thumb-bar and taskbar preview all take an HWND. A WinUI `Window` exposes one (`IWindowNative::WindowHandle` / `AppWindow`), so these carry over unchanged. |
| Screenshot tool | `win32ui` WGC capture | `Windows.Graphics.Capture` works on any HWND, so an `emusic-winui-shot` can reuse the approach. |

What a WinUI frontend would get for free: Fluent controls (NavigationView,
ListView/ItemsView, GridView, MenuFlyout, ContentDialog, InfoBar, Slider,
AutoSuggestBox), Mica/Acrylic via `SystemBackdrop`, high-contrast and theme
resources, UI Automation peers, IME, touch and pen. Much of this the Win32
frontend currently re-implements by hand: Mica, dark mode and accent tint
(#117), the owner-drawn band and status bar, and the D2D text.

## Three routes

### Route A: pure Rust, WinRT bindings (recommended for a spike)

A crate `frontend-winui` that bootstraps the Windows App Runtime, builds the
tree in Rust and drives `Shell`.

- **Bindings:** generate our own with `windows-bindgen` from the Windows App
  SDK `.winmd` files (NuGet `Microsoft.WindowsAppSDK`), restricted to the
  namespaces we use. `winio-winui3` (compio-rs/winui3-rs, 0.7.0-alpha.8,
  Oct 2026) is a useful reference: it ships a dynamic-dependency bootstrap,
  `Application` overrides, `IXamlMetadataProvider`, `XamlControlsResources`,
  `XamlReader` and `SwapChainPanel`. It is a *subset*, though: it has no
  `ListView`, `NavigationView` or `ItemsRepeater`. It also pins its own
  `windows-core` line (0.100) and a forked `windows` crate, while the
  workspace is on 0.62 through win32ui. So depend on it only for ideas, not
  as a crate.
- **App object:** subclass `Application` through COM aggregation
  (`#[implement(IApplicationOverrides, IXamlMetadataProvider)]`). In
  `OnLaunched`, add `XamlControlsResources` to the app resources, or the
  Fluent styles are missing. Route the metadata provider to
  `XamlControlsXamlMetaDataProvider` so loose XAML can resolve WinUI controls.
- **Bootstrap (unpackaged):** call `MddBootstrapInitialize2`, or the
  dynamic-dependency APIs as winio does. The alternative is self-contained
  deployment with the runtime DLLs next to the exe.
- **UI construction:** no XAML compiler for Rust. Either build controls in
  code, or `XamlReader::Load` embedded `.xaml` strings for layout and
  templates and look elements up by `x:Name`. `{Binding}` needs
  `ICustomPropertyProvider`/`INotifyPropertyChanged` objects implemented in
  Rust. The simpler option is to skip binding and set properties imperatively
  from `Changes`, which matches how `frontend-win32` already works.
- **Lists:** implement `IObservableVector<IInspectable>` (or an
  `ItemsRepeater` data source) over `TrackTable::row(i)`, firing a reset when
  `revision()` changes. This is the core of the spike, because the library
  view must stay smooth at tens of thousands of rows.
- **Unsafe policy:** WinRT calls through `windows-rs` are mostly safe, but
  the bootstrap, `IWindowNative`/`ISwapChainPanelNative` interop and aggregation
  need `unsafe`. Following AGENTS.md, that belongs in a small dedicated
  module, or a separate `winui-sys`-style crate added to the allowlist next to
  `bass`/`winshell`/`sid`/`projectm`. The frontend crate itself keeps
  `#![forbid(unsafe_code)]`.

Pros: keeps the `RunFn` contract, one toolchain, Rust-to-Rust with no FFI
facade, works with `cargo`, CI and the existing checks.
Cons: no designer or hot reload, hand-maintained bindings, and you are
exposed to Windows App SDK changes that C#/C++ users never see.

### Route B: C# (or C++/WinRT) shell over a Rust cdylib

WinUI in its native habitat (XAML compiler, `x:Bind`, designer, Community
Toolkit). Rust becomes a library. `uniffi` is already used for Android
(`crates/mobile`), and there is a third-party C# generator.

The catch is that `Shell`/`AppState` are a wide, borrow-heavy Rust API
(`&mut` view models, `Ctx<'a>`, `RowView<'a>`). Exposing them means writing
a new FFI facade crate with owned snapshots, callbacks and a threading
contract, which is a second `emusic-ui` API to maintain. It also inverts
the `RunFn` contract (C# owns `main`, the CLI and single-instance handling
move or get duplicated) and adds .NET/MSBuild to CI and the installer.
Worth it only if WinUI becomes *the* Windows frontend and the team wants
C# tooling. Not for an experiment.

### Route C: XAML Islands inside the existing Win32 frontend

Host WinUI content (`DesktopWindowXamlSource`) in specific panels of
`frontend-win32`, for example a WinUI settings page. It is low commitment,
but the island still needs the Windows App Runtime and an initialized XAML
thread. Focus and keyboard routing across the island boundary is a known
source of bugs, and it would clash with win32ui's own message loop. It
mixes two look-and-feels. Not recommended.

## The hard problems

1. **projectM (OpenGL).** WinUI has no GL surface. Options, in order of
   preference:
   - a child HWND with the existing WGL path, positioned over a placeholder
     element. This is the smallest change, but airspace rules mean nothing
     XAML can draw over it, so the visualizer's hover overlay must become
     its own child HWND or move out of the surface;
   - `SwapChainPanel` + ANGLE (GLES on D3D11). projectM 4 supports GLES,
     but it is a different build of the DLLs (#298) and a new runtime
     dependency;
   - a GPU readback into a `WriteableBitmap`, which is too slow at 60 FPS.
   The fallback plasma (`emusic-milkdrop` `PlaceholderEngine`) is CPU-rendered and
   can go straight into a `WriteableBitmap`.
2. **Deployment and size.** Unpackaged plus framework-dependent means the
   installer (`installer/emusic.iss`) must chain the Windows App Runtime
   redistributable. Self-contained means shipping the runtime DLLs. Microsoft's
   guidance is that both significantly increase the footprint. The current
   size budget (`docs/perf-baseline.md`: 5.8 MiB `release-small`) would no
   longer be the meaningful number. Measure it in the spike; do not guess.
3. **`windows` crate version skew.** AGENTS.md already warns that
   re-resolving the shared `windows` crates breaks the build. Generated
   bindings must target the same `windows-core` as win32ui (0.62 today), or
   live behind an HWND/raw-pointer boundary.
4. **Startup and memory.** XAML plus the runtime costs more than win32ui at
   startup and idle. The spike should record both against the baseline
   table.
5. **Testing.** UIA comes for free (WinUI peers), so `scripts/win32-uia.ps1`
   should mostly work. The Windows Sandbox runner needs the Windows App
   Runtime installed in the sandbox. Nothing of this can be checked on the
   Linux/macOS CI legs: the crate must be `#![cfg(windows)]` and compile to an
   empty library elsewhere, as `frontend-win32` does.
6. **Toolchain.** The bootstrap and WinRT activation are plain DLL exports and
   COM, so both `*-msvc` and `*-gnu` targets should work. Confirm on the
   target CI actually ships.
7. **Maintenance.** `frontend-win32` is about 20k lines and
   `frontend-portable` about 14k. Every new feature (playlists #476/#478,
   shortcuts #509...) already lands twice. A WinUI frontend is a third
   landing unless it *replaces* one of them.

## Proposed spike (time-boxed)

One issue, one branch, a `frontend-winui` crate behind
`--features emusic/winui`, Windows-only:

1. Bootstrap the runtime unpackaged, open a `Window` with Mica, attach
   `ShellIntegration` to its HWND, bind `Waker` to the `DispatcherQueue`,
   and drive `Shell::tick` from a re-armed one-shot timer.
2. A `NavigationView` with the Music view only: a virtualized track list over
   `TrackTable` (mock library scaled to 50k rows), a play/pause/seek top bar,
   and a status bar.
3. The visualizer as a child-HWND WGL surface inside the layout.
4. A `--mock` screenshot through WGC.

**Go** if all of these hold: the list scrolls smoothly at 50k rows; tick-driven
updates cost no measurable idle CPU; the projectM child HWND resizes and
docks correctly; bindings stay on the workspace's `windows-core`; and the
installer delta is acceptable to the project. **No-go** on any of them:
document the numbers here and stop.

## Spike results

Measured by `.github/workflows/winui-spike.yml` on one GitHub
`windows-latest` runner (Windows Server 2025, build 26100, no GPU: XAML and
D2D render with WARP). The workflow uses `scripts/winui/measure.ps1`: all three
builds are `release-small`, MSVC, run with `--mock` (2,000 tracks, demo track
playing), sampled 30 s after start, median of 3 runs. Two runs agreed within
1 MiB.

| Build | exe | Startup to window | Working set | Private bytes | Threads | Loaded modules |
|---|---|---|---|---|---|---|
| native (`frontend-win32`) | 7.29 MiB | 0.19 s | 63.0 MiB | 45.2 MiB | 29 | 62 |
| canvas (`frontend-portable`) | 8.82 MiB | 0.06 s | 38.7 MiB | 21.3 MiB | 18 | 40 |
| **WinUI spike** | **5.89 MiB** | 0.13 s | **103.5 MiB** | **50.4 MiB** | 27 | 101 |

Plus, for WinUI only, the **Windows App Runtime 2.7.2 framework package**:
a 48.1 MiB MSIX download, **120.1 MiB installed**. It is shared machine-wide.
Windows does not guarantee it: many Windows 11 machines already have 1.x
runtimes (pulled in by Store apps, and some builds carry an OS-serviced
`WindowsAppRuntime.CBS` package for inbox apps), but there is no documented
inbox 2.x, and the Server 2025 runner had none. So the emusic installer has to
install it, or check for it (`Get-AppxPackage Microsoft.WindowsAppRuntime*`).

![The WinUI spike on --mock (half size)](../crates/frontend-winui/docs/spike-mock.png)

What the numbers say:

- **The exe gets smaller (-1.4 MiB):** the controls live in the runtime, and
  the win32ui widget layer drops out. The 96k-line generated projection costs
  little after LTO.
- **Working set is +40 MiB over native, but private bytes only +5 MiB.** Most
  of the difference is the runtime's shared, file-backed DLLs (101 modules
  loaded vs 62; `Microsoft.UI.Xaml.dll` alone is 15 MiB). Those pages count in
  Task Manager's working set, but are shared with every other WinUI app and
  can be trimmed.
- **These are lower bounds for WinUI.** The spike shows a Mica window, a
  `NavigationView`, a 2,000-row `ListView`, transport, search and a status
  line. The native build also renders the column browser, the now-playing
  panel with artwork, the queue and the playlists. A full port would grow.
- **Startup is not a problem:** 0.13 s to a window, with the runtime warm.
- The canvas frontend is the smallest at run time by a wide margin.

What building it showed:

- **Feasible in pure Rust**, on the workspace's own `windows-core` 0.62 (no
  version skew): `windows-bindgen` 0.66 generates the projection from the
  NuGet metadata, regenerated by `scripts/winui/bindgen.sh`. `windows` 0.62 no
  longer ships `Windows.UI.Xaml`, so its `TypeName` is generated locally.
- **The code is small:** 646 lines of frontend plus 536 lines of plumbing
  (bootstrap, `Application` composition, a COM aggregation helper adapted
  from `winio-winui3`). All 21 `unsafe` sites are in `crates/winui`, which
  would need to join the `unsafe` allowlist in AGENTS.md.
- **The composition helper is the fragile part:** it reaches into
  `#[implement]`'s generated layout, so every `windows-core` upgrade must
  re-check it.
- **Deployment:** the spike bootstraps through the OS Dynamic Dependencies
  API (Windows 11 22H2+). Windows 10 support would need the 0.4 MiB
  `Microsoft.WindowsAppRuntime.Bootstrap.dll` next to the exe.
- **Not covered:** projectM hosting, a GPU machine, Windows 10, the other
  views, a real (non-mock) library, accessibility checks, and the SMTC and
  taskbar integrations (which need the window's HWND through `IWindowNative`).

## Open questions for the maintainer

- Would WinUI *replace* `frontend-win32` on Windows, or sit next to it? A
  third permanent frontend is hard to justify.
- How does this interact with #369 (xui) and #470 (ship the canvas
  frontend only)? WinUI pulls in the opposite direction, toward a
  Windows-specific UI.
- Is a Windows App Runtime dependency acceptable in the shipped installer?

## References

- [compio-rs/winui3-rs (`winio-winui3`)](https://github.com/compio-rs/winui3-rs)
- [microsoft-ui-xaml#2488: Rust/WinUI 3 discussion](https://github.com/microsoft/microsoft-ui-xaml/issues/2488)
- [Windows App SDK: self-contained deployment](https://learn.microsoft.com/windows/apps/package-and-deploy/self-contained-deploy/deploy-self-contained-apps)
- [Unpackaged WinUI apps](https://learn.microsoft.com/windows/apps/package-and-deploy/unpackage-winui-app)
