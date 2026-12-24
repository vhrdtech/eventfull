//! COM set-up, errors as refusals, and reads of an endpoint's property store.

use eventfull_audio_in::RefusalOwned;
use wasapi::WasapiError;
use windows::Win32::Foundation::{PROPERTYKEY, RPC_E_CHANGED_MODE};
use windows::Win32::Media::Audio::IMMDevice;
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear, PropVariantToStringAlloc, PropVariantToUInt32};
use windows::Win32::System::Com::{CoTaskMemFree, STGM_READ};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows_core::PWSTR;

use crate::codes;

/// Joins this thread to the multithreaded apartment; a thread already in a single-threaded one stays there, which
/// serves the same calls.
pub(crate) fn com() -> Result<(), RefusalOwned> {
    let result = wasapi::initialize_mta();
    if result.is_ok() || result == RPC_E_CHANGED_MODE {
        return Ok(());
    }
    Err(codes::refusal("CoInitializeEx", result.0, &result.message()))
}

/// The refusal a failed Windows `call` means.
pub(crate) fn win_refused(call: &str, error: &windows_core::Error) -> RefusalOwned {
    codes::refusal(call, error.code().0, &error.message())
}

/// The refusal a failed wasapi `call` means.
pub(crate) fn refused(call: &str, error: &WasapiError) -> RefusalOwned {
    match error {
        WasapiError::Windows(error) => win_refused(call, error),
        other => RefusalOwned::Backend { call: call.to_owned(), code: 0, text: other.to_string() },
    }
}

/// The HRESULT of a failed wasapi call, when Windows gave one.
pub(crate) fn hresult(error: &WasapiError) -> Option<i32> {
    match error {
        WasapiError::Windows(error) => Some(error.code().0),
        _ => None,
    }
}

/// An endpoint's property store, opened to read.
pub(crate) struct Properties(IPropertyStore);

impl Properties {
    /// Opens `device`'s store.
    pub(crate) fn open(device: &IMMDevice) -> windows_core::Result<Self> {
        // SAFETY: a COM call on a live interface; STGM_READ asks for nothing the caller must release by hand.
        let store = unsafe { device.OpenPropertyStore(STGM_READ)? };
        Ok(Self(store))
    }

    /// A property as text; `None` when it is absent, empty or not text.
    pub(crate) fn text(&self, key: &PROPERTYKEY) -> Option<String> {
        self.read(key, |value| {
            // SAFETY: `value` is a variant GetValue filled; the string it gives is the caller's, freed by `take`.
            let text = unsafe { PropVariantToStringAlloc(value) }.ok()?;
            take(text)
        })
        .filter(|text| !text.is_empty())
    }

    /// A property as a number; `None` when it is absent or not a number.
    pub(crate) fn number(&self, key: &PROPERTYKEY) -> Option<u32> {
        // SAFETY: `value` is a variant GetValue filled.
        self.read(key, |value| unsafe { PropVariantToUInt32(value) }.ok())
    }

    fn read<T>(&self, key: &PROPERTYKEY, parse: impl FnOnce(&PROPVARIANT) -> Option<T>) -> Option<T> {
        // SAFETY: a COM call on a live interface with a key that outlives it.
        let mut value = unsafe { self.0.GetValue(key) }.ok()?;
        let parsed = parse(&value);
        // SAFETY: `value` came from GetValue and is cleared once, here.
        let cleared = unsafe { PropVariantClear(&raw mut value) };
        debug_assert!(cleared.is_ok(), "a variant from GetValue clears");
        parsed
    }
}

/// The text of a string COM allocated, which it frees.
pub(crate) fn take(text: PWSTR) -> Option<String> {
    // SAFETY: `text` is a NUL-terminated string COM allocated; it is read once, then freed once.
    let owned = unsafe { text.to_string() }.ok();
    // SAFETY: the string came from COM's allocator and nothing reads it after this.
    unsafe { CoTaskMemFree(Some(text.0.cast_const().cast())) };
    owned
}
