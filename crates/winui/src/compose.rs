//! COM aggregation: a Rust object that derives from a WinRT runtime class.
//!
//! XAML only finds an app's [`IXamlMetadataProvider`] and launch override on
//! the `Application` object itself, so the app must *be* an `Application`:
//! an outer Rust object composed with the framework's inner one, delegating
//! every interface it does not implement to it. `windows-rs` has no support
//! for composable classes, so this module provides it on top of the
//! `#[implement]` macro's generated layout.
//!
//! Adapted from `winio-winui3` 0.3.9 (`compose.rs`, MIT, by Berrysoft and
//! contributors), which targets the same `windows-core` 0.62 line. It reaches
//! into `#[implement]`'s generated `identity` and `count` fields, so a
//! `windows-core`/`windows-implement` upgrade must re-check it.
//!
//! [`IXamlMetadataProvider`]: crate::Microsoft::UI::Xaml::Markup::IXamlMetadataProvider

use std::ffi::c_void;
use std::ops::Deref;
use std::ptr::NonNull;

use windows::Win32::Foundation::{E_NOINTERFACE, E_NOTIMPL, E_POINTER, S_OK};
use windows_core::imp::WeakRefCount;
use windows_core::{
    ComObject, ComObjectInner, ComObjectInterface, GUID, HRESULT, IInspectable, IInspectable_Vtbl,
    IUnknownImpl, Interface, InterfaceRef, Result, RuntimeName, Type, TypeKind,
};

/// The ABI of a composable factory's `CreateInstance(outer, out inner, out result)`.
pub type CreateInstanceFn = unsafe extern "system" fn(
    this: *mut c_void,
    outer: *mut c_void,
    base: *mut *mut c_void,
    result: *mut *mut c_void,
) -> HRESULT;

/// A Rust `#[implement]` type that derives from runtime class `BaseType`.
pub trait ChildClass: ComObjectInner {
    /// The runtime class being derived from.
    type BaseType: RuntimeName + TypeKind + Type<Self::BaseType, Abi = *mut c_void>;
    /// Its composable factory interface.
    type FactoryInterface: Interface;

    /// The factory's `CreateInstance` slot.
    fn create_interface_fn(
        vtable: &<Self::FactoryInterface as Interface>::Vtable,
    ) -> CreateInstanceFn;

    /// The outer object's identity (`IInspectable`) vtable slot.
    fn identity_vtable(outer: &mut Self::Outer) -> &mut &'static IInspectable_Vtbl;

    /// The outer object's reference count.
    fn ref_count(outer: &Self::Outer) -> &WeakRefCount;

    /// Moves `self` into its `#[implement]` outer object.
    fn into_outer(self) -> Self::Outer;
}

/// Access to the inner (base class) object from an override.
pub trait ChildClassImpl: ComObjectInterface<IInspectable> + IUnknownImpl
where
    Self::Impl: ChildClass<Outer = Self>,
{
    /// The composed base object; query it for the base class's interfaces.
    fn base(&self) -> Result<&IInspectable> {
        match Compose_Impl::<Self::Impl>::from_ref(self) {
            Some(compose) => compose.base().ok_or_else(|| E_POINTER.into()),
            None => Err(E_NOTIMPL.into()),
        }
    }
}

/// Wraps a [`ChildClass`] so its outer object carries the inner base.
#[repr(transparent)]
pub struct Compose<T> {
    inner: T,
}

impl<T: ChildClass> Compose<T>
where
    T::Outer: ComObjectInterface<IInspectable>,
{
    /// Creates the composed object through `factory`.
    pub fn compose_with(inner: T, factory: &T::FactoryInterface) -> Result<T::BaseType> {
        let this = Self { inner };
        let outer: IInspectable = this.into();
        let outer_raw = outer.as_raw();
        let outer_impl = outer_raw as *mut Compose_Impl<T>;
        let mut result = std::ptr::null_mut();
        // SAFETY: `outer_raw` points at the `Compose_Impl<T>` just boxed by
        // `into`; `base` is the slot the factory fills with the non-delegating
        // inner object, which the outer then owns. `outer` keeps the object
        // alive across the call; on success `result` holds a new reference.
        unsafe {
            let base = &mut (*outer_impl).base;
            T::create_interface_fn(factory.vtable())(
                factory.as_raw(),
                outer_raw,
                base as *mut Option<IInspectable> as *mut *mut c_void,
                &mut result,
            )
            .and_then(|| Type::from_abi(result))
        }
    }
}

impl<T: ChildClass> Compose<T> {
    fn into_outer(self) -> Compose_Impl<T> {
        let mut vtable = self.inner.into_outer();
        *T::identity_vtable(&mut vtable) = &Compose_Impl::<T>::VTABLE_IDENTITY;
        Compose_Impl { vtable, base: None }
    }
}

/// The outer object: `#[implement]`'s layout plus the inner base reference.
#[repr(C)]
#[allow(non_camel_case_types)]
pub struct Compose_Impl<T: ComObjectInner> {
    vtable: T::Outer,
    base: Option<IInspectable>,
}

impl<T: ComObjectInner> Compose_Impl<T> {
    /// The inner base object, once the factory has set it.
    pub fn base(&self) -> Option<&IInspectable> {
        self.base.as_ref()
    }
}

impl<T: ComObjectInner> Compose_Impl<T>
where
    T::Outer: ComObjectInterface<IInspectable>,
{
    fn from_ref(this: &T::Outer) -> Option<&Self> {
        // SAFETY: `is_composed` only answers true for objects built by
        // `Compose::into_outer`, whose `T::Outer` is the first field of a
        // `#[repr(C)]` `Compose_Impl<T>`.
        is_composed(this).then(|| unsafe { &*(this as *const T::Outer as *const Self) })
    }
}

impl<T: ComObjectInner> Deref for Compose_Impl<T>
where
    T::Outer: Deref,
{
    type Target = <T::Outer as Deref>::Target;

    fn deref(&self) -> &Self::Target {
        self.vtable.deref()
    }
}

impl<T: ChildClass> Compose_Impl<T> {
    const VTABLE_IDENTITY: IInspectable_Vtbl =
        IInspectable_Vtbl::new::<Compose_Impl<T>, T::BaseType, 0>();
}

impl<T: ChildClass> IUnknownImpl for Compose_Impl<T> {
    type Impl = Compose<T>;

    fn get_impl(&self) -> &Self::Impl {
        // SAFETY: `Compose<T>` is `repr(transparent)` over `T`.
        unsafe { &*(self.vtable.get_impl() as *const T as *const Compose<T>) }
    }

    fn get_impl_mut(&mut self) -> &mut Self::Impl {
        // SAFETY: as in `get_impl`.
        unsafe { &mut *(self.vtable.get_impl_mut() as *mut T as *mut Compose<T>) }
    }

    fn into_inner(self) -> Self::Impl {
        Compose {
            inner: self.vtable.into_inner(),
        }
    }

    unsafe fn QueryInterface(&self, iid: *const GUID, interface: *mut *mut c_void) -> HRESULT {
        // SAFETY: the caller passes valid `iid`/`interface` pointers (COM
        // contract); unknown interfaces are delegated to the inner object.
        unsafe {
            let res = self.vtable.QueryInterface(iid, interface);
            if res == E_NOINTERFACE {
                if *iid == IS_COMPOSED_IID {
                    interface.write(std::ptr::dangling_mut());
                    return S_OK;
                }
                if let Some(base) = &self.base {
                    return base.query(iid, interface);
                }
            }
            res
        }
    }

    fn AddRef(&self) -> u32 {
        T::ref_count(&self.vtable).add_ref()
    }

    unsafe fn Release(self_: *mut Self) -> u32 {
        // SAFETY: `self_` is a live object allocated by `into_object`; the
        // last release frees it exactly once.
        unsafe {
            let remaining = T::ref_count(&(*self_).vtable).release();
            if remaining == 0 {
                drop(Box::from_raw(self_));
            }
            remaining
        }
    }

    fn is_reference_count_one(&self) -> bool {
        self.vtable.is_reference_count_one()
    }

    unsafe fn GetTrustLevel(&self, value: *mut i32) -> HRESULT {
        // SAFETY: forwarded with the caller's valid out pointer.
        unsafe { self.vtable.GetTrustLevel(value) }
    }

    fn to_object(&self) -> ComObject<Self::Impl> {
        self.AddRef();
        // SAFETY: the reference just added is handed to the new `ComObject`.
        unsafe { ComObject::from_raw(NonNull::from(self)) }
    }
}

impl<T: ChildClass> ComObjectInner for Compose<T> {
    type Outer = Compose_Impl<T>;

    fn into_object(self) -> ComObject<Self> {
        let ptr = Box::into_raw(Box::new(self.into_outer()));
        // SAFETY: `ptr` comes from `Box::into_raw`, so it is non-null, and
        // the new object starts with the single reference handed over here.
        unsafe { ComObject::from_raw(NonNull::new_unchecked(ptr)) }
    }
}

impl<T: ChildClass> From<Compose<T>> for IInspectable
where
    T::Outer: ComObjectInterface<IInspectable>,
{
    fn from(value: Compose<T>) -> Self {
        ComObject::new(value).into_interface()
    }
}

impl<T: ChildClass> ComObjectInterface<IInspectable> for Compose_Impl<T>
where
    T::Outer: ComObjectInterface<IInspectable>,
{
    fn as_interface_ref(&self) -> InterfaceRef<'_, IInspectable> {
        self.vtable.as_interface_ref()
    }
}

/// A private IID the outer object answers to mark itself as composed. Like
/// `windows_core::DYNAMIC_CAST_IID`, the answer is a non-null dangling
/// pointer with no reference added.
const IS_COMPOSED_IID: GUID = GUID::from_u128(0xb2ea198c_d3e0_4999_b821_e99271d67cce);

fn is_composed<I: ComObjectInterface<IInspectable>>(interface: &I) -> bool {
    let mut answer = std::ptr::null_mut();
    let interface = interface.as_interface_ref();
    // SAFETY: a QueryInterface with valid pointers; the private IID never
    // adds a reference, so nothing needs releasing.
    let res = unsafe { interface.query(&IS_COMPOSED_IID, &mut answer) };
    res.is_ok() && !answer.is_null()
}
