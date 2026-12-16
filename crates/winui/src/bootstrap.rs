//! Makes the Windows App Runtime framework package available to this
//! unpackaged process, through the OS Dynamic Dependencies API.
//!
//! An unpackaged app has no package graph, so before any `Microsoft.UI.*`
//! type can be activated the process must add the framework package to its
//! graph. The Windows App SDK's `Microsoft.WindowsAppRuntime.Bootstrap.dll`
//! does this on any Windows 10; the spike instead calls the Dynamic
//! Dependencies API in `kernelbase` directly (Windows 11 22H2+), which needs no
//! extra DLL next to the exe. The framework package itself must already be
//! installed (`Add-AppxPackage Microsoft.WindowsAppRuntime.2.msix`).

use windows::Win32::Security::PSID;
use windows::Win32::Storage::Packaging::Appx::{
    AddPackageDependency, AddPackageDependencyOptions_None, CreatePackageDependencyOptions_None,
    DeletePackageDependency, PACKAGE_VERSION, PACKAGE_VERSION_0, PACKAGEDEPENDENCY_CONTEXT,
    PackageDependencyLifetimeKind_Process, PackageDependencyProcessorArchitectures_None,
    RemovePackageDependency, TryCreatePackageDependency,
};
use windows::Win32::System::Memory::{GetProcessHeap, HEAP_FLAGS, HeapFree};
use windows_core::{HSTRING, PCWSTR, PWSTR};

/// The framework package family of Windows App SDK release 2.x.
pub const RUNTIME_2_FAMILY: &str = "Microsoft.WindowsAppRuntime.2_8wekyb3d8bbwe";

/// Why the runtime could not be added to the process.
#[derive(Debug, thiserror::Error)]
pub enum BootstrapError {
    /// No installed framework package matches (or the OS lacks the API).
    #[error("Windows App Runtime {family} is not available: {source}")]
    Unavailable {
        family: String,
        #[source]
        source: windows_core::Error,
    },
}

/// A heap string returned by the Dynamic Dependencies API.
struct HeapString(PWSTR);

impl Drop for HeapString {
    fn drop(&mut self) {
        // SAFETY: the API allocated the string on the process heap and this
        // wrapper owns it; it is freed exactly once.
        unsafe {
            if let Ok(heap) = GetProcessHeap() {
                let _ = HeapFree(heap, HEAP_FLAGS(0), Some(self.0.0.cast()));
            }
        }
    }
}

/// Keeps the framework package in the process graph; dropping it removes it.
pub struct RuntimeGuard {
    context: PACKAGEDEPENDENCY_CONTEXT,
    id: HeapString,
    /// The resolved framework package, e.g. `Microsoft.WindowsAppRuntime.2_2.7.2.0_x64__8wekyb3d8bbwe`.
    pub package_full_name: String,
}

impl RuntimeGuard {
    /// Adds the framework package `family` (any version) to the process.
    pub fn initialize(family: &str) -> Result<Self, BootstrapError> {
        let unavailable = |source| BootstrapError::Unavailable {
            family: family.to_owned(),
            source,
        };
        let family_w = HSTRING::from(family);
        let any_version = PACKAGE_VERSION {
            Anonymous: PACKAGE_VERSION_0 { Version: 0 },
        };
        // SAFETY: every pointer argument is valid for the duration of the
        // call; the returned id is owned by `HeapString`.
        let id = unsafe {
            TryCreatePackageDependency(
                PSID::default(),
                PCWSTR(family_w.as_ptr()),
                any_version,
                PackageDependencyProcessorArchitectures_None,
                PackageDependencyLifetimeKind_Process,
                None,
                CreatePackageDependencyOptions_None,
            )
        }
        .map_err(unavailable)?;
        let id = HeapString(id);

        let mut context = PACKAGEDEPENDENCY_CONTEXT::default();
        let mut full_name = PWSTR::null();
        // SAFETY: `id` is the live dependency id created above; the out
        // pointers are valid locals.
        unsafe {
            AddPackageDependency(
                id.0,
                0,
                AddPackageDependencyOptions_None,
                &mut context,
                Some(&mut full_name),
            )
        }
        .map_err(unavailable)?;
        let full_name = HeapString(full_name);
        // SAFETY: on success the API returned a NUL-terminated string.
        let package_full_name = unsafe { full_name.0.to_string() }.unwrap_or_default();

        Ok(Self {
            context,
            id,
            package_full_name,
        })
    }
}

impl Drop for RuntimeGuard {
    fn drop(&mut self) {
        // SAFETY: `context` and `id` came from the successful calls in
        // `initialize` and are released exactly once here.
        unsafe {
            let _ = RemovePackageDependency(self.context);
            let _ = DeletePackageDependency(self.id.0);
        }
    }
}
