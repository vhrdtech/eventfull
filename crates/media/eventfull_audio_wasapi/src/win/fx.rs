//! An endpoint's FX properties, read from the registry (read only): the endpoint's own property store does not
//! carry them.

use eventfull_audio_in::EffectOwned;
use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD, REG_EXPAND_SZ, REG_MULTI_SZ, REG_SZ, RegCloseKey, RegEnumValueW, RegOpenKeyExW,
};
use windows_core::{HSTRING, PWSTR};

use crate::fx;

/// UTF-16 units of a value name read: `{fmtid},pid` takes about 45.
const NAME_UNITS_MAX: usize = 256;

/// Bytes of a value read; a longer one is listed by its length.
const VALUE_BYTES_MAX: usize = 8192;

/// Values read; past it an endpoint's FX properties are not listed.
const VALUES_MAX: u32 = 256;

/// An open registry key, closed on drop.
struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the key was opened by RegOpenKeyExW and is closed once, here.
        let closed = unsafe { RegCloseKey(self.0) };
        // nothing to do when it fails: the handle is gone either way
        debug_assert_eq!(closed, ERROR_SUCCESS, "a key this module opened closes");
    }
}

fn text(units: &[u16]) -> String {
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(units.get(..end).unwrap_or(units))
}

fn shown(kind: u32, data: &[u8]) -> String {
    let units: Vec<u16> = data.as_chunks::<2>().0.iter().map(|&pair| u16::from_le_bytes(pair)).collect();
    match kind {
        k if k == REG_SZ.0 || k == REG_EXPAND_SZ.0 => text(&units),
        k if k == REG_MULTI_SZ.0 => units
            .split(|&u| u == 0)
            .filter(|s| !s.is_empty())
            .map(String::from_utf16_lossy)
            .collect::<Vec<_>>()
            .join(", "),
        k if k == REG_DWORD.0
            && let Ok(&number) = <&[u8; 4]>::try_from(data) =>
        {
            u32::from_le_bytes(number).to_string()
        }
        _ => format!("{} bytes", data.len()),
    }
}

/// Endpoint `id`'s FX properties, each named where its key is known; `None` when the key cannot be read.
pub(crate) fn properties(id: &str) -> Option<Vec<EffectOwned>> {
    let path = HSTRING::from(fx::fx_key(id)?);
    let mut key = HKEY::default();
    // SAFETY: `path` outlives the call and `key` is written only on success.
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, &path, None, KEY_READ, &raw mut key) } != ERROR_SUCCESS {
        return None;
    }
    let key = Key(key);
    let mut out = Vec::new();
    let mut name = [0u16; NAME_UNITS_MAX];
    let mut data = vec![0u8; VALUE_BYTES_MAX];
    for index in 0..VALUES_MAX {
        let mut name_units = NAME_UNITS_MAX as u32;
        let mut kind = 0u32;
        let mut size = VALUE_BYTES_MAX as u32;
        // SAFETY: the name and data pointers and their sizes describe `name` and `data` exactly; the call writes no
        // more than the sizes given and returns the lengths written.
        let result = unsafe {
            RegEnumValueW(
                key.0,
                index,
                Some(PWSTR(name.as_mut_ptr())),
                &raw mut name_units,
                None,
                Some(&raw mut kind),
                Some(data.as_mut_ptr()),
                Some(&raw mut size),
            )
        };
        let value = match result {
            ERROR_NO_MORE_ITEMS => break,
            ERROR_SUCCESS => fx::value(&shown(kind, data.get(..size as usize).unwrap_or(&data))),
            ERROR_MORE_DATA => format!("longer than {VALUE_BYTES_MAX} bytes"),
            _ => continue,
        };
        let name = text(name.get(..name_units as usize).unwrap_or(&name));
        out.push(EffectOwned { property: fx::property(&name), value });
    }
    Some(out)
}
