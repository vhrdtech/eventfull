//! Windows' audio error codes and the refusals they mean.

use eventfull_audio_in::RefusalOwned;

/// `AUDCLNT_E_DEVICE_INVALIDATED`: the endpoint was unplugged, disabled or reconfigured.
pub(crate) const DEVICE_INVALIDATED: i32 = 0x8889_0004_u32.cast_signed();
/// `AUDCLNT_E_DEVICE_IN_USE`: another program holds the device in exclusive mode.
pub(crate) const DEVICE_IN_USE: i32 = 0x8889_000A_u32.cast_signed();
/// `AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED`: the person turned exclusive mode off for the endpoint.
pub(crate) const EXCLUSIVE_MODE_NOT_ALLOWED: i32 = 0x8889_000E_u32.cast_signed();
/// `AUDCLNT_E_INVALID_DEVICE_PERIOD`: the device does not run at the period asked.
// spirit-level: allow(C0033) an HRESULT, named after the error, not a period
pub(crate) const INVALID_DEVICE_PERIOD: i32 = 0x8889_0020_u32.cast_signed();
/// `AUDCLNT_E_RESOURCES_INVALIDATED`: the audio service restarted.
pub(crate) const RESOURCES_INVALIDATED: i32 = 0x8889_0026_u32.cast_signed();
/// `E_ACCESSDENIED`: the privacy setting denies the microphone.
pub(crate) const ACCESS_DENIED: i32 = 0x8007_0005_u32.cast_signed();

/// The refusal a failed `call` with HRESULT `code` and the system's `text` for it means.
pub(crate) fn refusal(call: &str, code: i32, text: &str) -> RefusalOwned {
    match code {
        DEVICE_INVALIDATED | RESOURCES_INVALIDATED => RefusalOwned::EndpointGone,
        DEVICE_IN_USE => RefusalOwned::InUse,
        EXCLUSIVE_MODE_NOT_ALLOWED => RefusalOwned::ExclusiveNotAllowed,
        ACCESS_DENIED => RefusalOwned::ConsentDenied,
        _ => RefusalOwned::Backend { call: call.to_owned(), code, text: text.to_owned() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_codes_become_their_refusals() {
        assert_eq!(refusal("Initialize", DEVICE_IN_USE, ""), RefusalOwned::InUse);
        assert_eq!(refusal("Initialize", EXCLUSIVE_MODE_NOT_ALLOWED, ""), RefusalOwned::ExclusiveNotAllowed);
        assert_eq!(refusal("GetBuffer", DEVICE_INVALIDATED, ""), RefusalOwned::EndpointGone);
        assert_eq!(refusal("Initialize", ACCESS_DENIED, ""), RefusalOwned::ConsentDenied);
        assert_eq!(
            refusal("Start", INVALID_DEVICE_PERIOD, "bad period"),
            RefusalOwned::Backend {
                call: "Start".to_owned(),
                code: INVALID_DEVICE_PERIOD,
                text: "bad period".to_owned()
            }
        );
    }
}
