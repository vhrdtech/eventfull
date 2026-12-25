//! An endpoint's state now: presence, levels, mute, sessions, consent.

use eventfull_audio_in::{Consent, Direction, RefusalOwned, SameDeviceOwned, SessionOwned, SessionState, StateOwned};
use exact_units::Fixed;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows_core::{HSTRING, PWSTR, w};

use super::com::win_refused;
use super::device::{self, Described};
use super::volume;
use crate::devnode;

/// The microphone's consent key, under the machine's and the user's software keys.
const CONSENT_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone";

/// Sessions listed; past it an endpoint's sessions are not read.
const SESSIONS_MAX: usize = 256;

/// UTF-16 units of a consent value read: `Allow` or `Deny`.
const CONSENT_TEXT_MAX: usize = 16;

fn registry_text(root: HKEY, key: &str) -> Option<String> {
    let key = HSTRING::from(key);
    let mut buffer = [0u16; CONSENT_TEXT_MAX];
    let mut size = u32::try_from(size_of_val(&buffer)).expect("the buffer is a few bytes");
    // SAFETY: the buffer pointer and `size` describe `buffer` exactly; the call writes at most `size` bytes.
    let result =
        unsafe { RegGetValueW(root, &key, w!("Value"), RRF_RT_REG_SZ, None, Some(buffer.as_mut_ptr().cast()), Some(&raw mut size)) };
    if result.is_err() {
        return None;
    }
    let units = (size as usize / 2).min(buffer.len());
    let text = buffer.get(..units)?;
    let end = text.iter().position(|&unit| unit == 0).unwrap_or(text.len());
    String::from_utf16(text.get(..end)?).ok()
}

fn consent() -> Consent {
    let machine = registry_text(HKEY_LOCAL_MACHINE, CONSENT_KEY);
    let user = registry_text(HKEY_CURRENT_USER, CONSENT_KEY);
    let desktop = registry_text(HKEY_CURRENT_USER, &format!(r"{CONSENT_KEY}\NonPackaged"));
    devnode::consent(machine.as_deref(), user.as_deref(), desktop.as_deref())
}

/// UTF-16 units of a program's path read; a longer one gives no name.
const PROGRAM_PATH_MAX: usize = 1024;

/// The file name of the program `process` runs, without `.exe`; `None` for the system's own and for one not readable.
fn program(process: u32) -> Option<String> {
    if process == 0 {
        return None;
    }
    let mut path = [0u16; PROGRAM_PATH_MAX];
    let mut units = u32::try_from(path.len()).expect("the buffer is short");
    // SAFETY: takes plain values; the handle it gives is closed below.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) }.ok()?;
    // SAFETY: the handle is open, and `units` is the length of `path`, which the call writes at most.
    let read = unsafe { QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &raw mut units) };
    // SAFETY: the handle came from OpenProcess above and is used no more. A failed close leaves nothing to do.
    unsafe { CloseHandle(handle) }.ok();
    read.ok()?;
    let path = String::from_utf16(path.get(..units as usize)?).ok()?;
    let file = path.rsplit('\\').next()?;
    Some(file.strip_suffix(".exe").unwrap_or(file).to_owned())
}

fn sessions(device: &wasapi::Device) -> Vec<SessionOwned> {
    let Ok(manager) = device.get_iaudiosessionmanager() else {
        return Vec::new();
    };
    let Ok(sessions) = manager.get_audiosessionenumerator() else {
        return Vec::new();
    };
    let Ok(count) = sessions.get_count() else { return Vec::new() };
    (0..count)
        .take(SESSIONS_MAX)
        .filter_map(|index| {
            let session = sessions.get_session(index).ok()?;
            let process = session.get_process_id().unwrap_or(0);
            // most programs give their session no name
            let named = session.get_display_name().ok().filter(|name| !name.is_empty());
            Some(SessionOwned {
                process,
                name: named.or_else(|| program(process)).unwrap_or_default(),
                state: match session.get_state().ok()? {
                    wasapi::SessionState::Active => SessionState::Active,
                    wasapi::SessionState::Inactive => SessionState::Inactive,
                    wasapi::SessionState::Expired => SessionState::Expired,
                },
            })
        })
        .collect()
}

/// The other endpoints of the device whose filter is `filter`, with the rate the shared engine runs them at and who
/// holds them.
pub(crate) fn same_device(id: &str, filter: &str) -> Vec<SameDeviceOwned> {
    device::same_filter(id, filter)
        .iter()
        .filter_map(|other| {
            let mix = other.get_iaudioclient().and_then(|client| client.get_mixformat()).ok();
            Some(SameDeviceOwned {
                id: other.get_id().ok()?,
                name: other.get_friendlyname().unwrap_or_default(),
                direction: match other.get_direction() {
                    wasapi::Direction::Render => Direction::Render,
                    wasapi::Direction::Capture => Direction::Capture,
                },
                shared_rate: mix.map(|mix| Fixed::new(mix.get_samplespersec())),
                sessions: sessions(other),
            })
        })
        .collect()
}

/// The endpoint's state now, read without changing anything.
pub(crate) fn state(id: &str) -> Result<StateOwned, RefusalOwned> {
    let device = device::find(id)?;
    let Described { endpoint, filter } = device::describe(&device, None, None)?;
    let endpoint_volume = volume::endpoint_volume(device.as_immdevice()).map_err(|error| win_refused("Activate", &error))?;
    Ok(StateOwned {
        presence: endpoint.presence,
        volume: volume::gains(&endpoint_volume),
        mute: volume::muted(&endpoint_volume),
        sessions: sessions(&device),
        same_device: filter.as_deref().map(|filter| same_device(&endpoint.id, filter)).unwrap_or_default(),
        consent: consent(),
        reserved: None,
        open: None,
        // The sessions name every program, and the engine has no gain of its own past the endpoint's.
        clients: Vec::new(),
        engine: None,
    })
}
