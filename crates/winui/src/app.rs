//! The XAML `Application` for a code-only (no XAML compiler) WinUI app.
//!
//! [`run`] starts the XAML framework on the calling thread with a composed
//! `Application` subclass that
//!
//! - answers `IXamlMetadataProvider` with WinUI's own control metadata
//!   ([`XamlControlsXamlMetaDataProvider`]), which the framework needs to
//!   resolve the Fluent control styles, and
//! - calls `on_launched` from `OnLaunched`, after merging
//!   [`XamlControlsResources`] into the app resources.
//!
//! `run` returns when the last window closes and the XAML message loop ends.

use windows_core::{Array, HSTRING, Ref, Result, implement};

use crate::Microsoft::UI::Xaml::Controls::XamlControlsResources;
use crate::Microsoft::UI::Xaml::Markup::{
    IXamlMetadataProvider, IXamlMetadataProvider_Impl, IXamlType, XmlnsDefinition,
};
use crate::Microsoft::UI::Xaml::XamlTypeInfo::XamlControlsXamlMetaDataProvider;
use crate::Microsoft::UI::Xaml::{
    Application, ApplicationInitializationCallback, IApplicationFactory, IApplicationFactory_Vtbl,
    IApplicationOverrides, IApplicationOverrides_Impl, LaunchActivatedEventArgs,
};
use crate::bindings::Windows::UI::Xaml::Interop::TypeName;
use crate::compose::{ChildClass, ChildClassImpl, Compose, CreateInstanceFn};

/// Called once the framework is up, to build the first window.
type Launch = Box<dyn Fn() -> Result<()>>;

#[implement(IApplicationOverrides, IXamlMetadataProvider)]
struct XamlApp {
    on_launched: Launch,
    provider: XamlControlsXamlMetaDataProvider,
}

impl ChildClass for XamlApp {
    type BaseType = Application;
    type FactoryInterface = IApplicationFactory;

    fn create_interface_fn(vtable: &IApplicationFactory_Vtbl) -> CreateInstanceFn {
        vtable.CreateInstance
    }

    fn identity_vtable(outer: &mut Self::Outer) -> &mut &'static windows_core::IInspectable_Vtbl {
        &mut outer.identity
    }

    fn ref_count(outer: &Self::Outer) -> &windows_core::imp::WeakRefCount {
        &outer.count
    }

    fn into_outer(self) -> Self::Outer {
        Self::into_outer(self)
    }
}

impl ChildClassImpl for XamlApp_Impl {}

impl IApplicationOverrides_Impl for XamlApp_Impl {
    fn OnLaunched(&self, _args: Ref<LaunchActivatedEventArgs>) -> Result<()> {
        let app: Application = windows_core::Interface::cast(self.base()?)?;
        app.Resources()?
            .MergedDictionaries()?
            .Append(&XamlControlsResources::new()?)?;
        (self.on_launched)()
    }
}

impl IXamlMetadataProvider_Impl for XamlApp_Impl {
    fn GetXamlType(&self, r#type: &TypeName) -> Result<IXamlType> {
        self.provider.GetXamlType(r#type)
    }

    fn GetXamlTypeByFullName(&self, full_name: &HSTRING) -> Result<IXamlType> {
        self.provider.GetXamlTypeByFullName(full_name)
    }

    fn GetXmlnsDefinitions(&self) -> Result<Array<XmlnsDefinition>> {
        self.provider.GetXmlnsDefinitions()
    }
}

/// Runs the XAML framework on this thread until the app exits, calling
/// `on_launched` to create the UI.
///
/// The thread must be a single-threaded apartment ([`crate::init_sta`]) and
/// the runtime bootstrapped ([`crate::bootstrap::RuntimeGuard`]).
pub fn run(on_launched: impl Fn() -> Result<()> + 'static) -> Result<()> {
    // `Application::Start` needs a `Send` callback but calls it on this very
    // thread, before returning; the cell hands the non-`Send` closure over.
    let launch: Launch = Box::new(on_launched);
    PENDING.with(|slot| *slot.borrow_mut() = Some(launch));
    Application::Start(&ApplicationInitializationCallback::new(|_| {
        let on_launched = PENDING
            .with(|slot| slot.borrow_mut().take())
            .ok_or_else(|| windows_core::Error::from(windows::Win32::Foundation::E_UNEXPECTED))?;
        let app = XamlApp {
            on_launched,
            provider: XamlControlsXamlMetaDataProvider::new()?,
        };
        let factory = windows_core::factory::<Application, IApplicationFactory>()?;
        // The framework keeps the composed app alive as `Application.Current`.
        Compose::compose_with(app, &factory).map(drop)
    }))
}

thread_local! {
    static PENDING: std::cell::RefCell<Option<Launch>> = const { std::cell::RefCell::new(None) };
}
