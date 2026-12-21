//! An endpoint's state now: presence, levels, mute, sessions, consent.

use eventfull_audio_in::{Consent, Direction, RefusalOwned, SameDeviceOwned, SessionOwned, SessionState, StateOwned};
use exact_units::Fixed;
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows_core::{HSTRING, w};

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
            Some(SessionOwned {
                process: session.get_process_id().unwrap_or(0),
                name: session.get_display_name().unwrap_or_default(),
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
    })
}
