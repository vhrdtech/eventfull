//! What a device's instance path and the privacy settings say, read apart from the system calls that fetch them.

use eventfull_audio_in::{Consent, UsbId};

/// The USB ids in a device instance path such as `USB\VID_1397&PID_0507&MI_00\7&2B1F&0&0000`.
pub(crate) fn usb_id(instance: &str) -> Option<UsbId> {
    let upper = instance.to_ascii_uppercase();
    let hex = |key: &str| {
        let at = upper.find(key)? + key.len();
        u16::from_str_radix(upper.get(at..at + 4)?, 16).ok()
    };
    Some(UsbId { vendor: hex("VID_")?, product: hex("PID_")? })
}

/// The instance path in an endpoint's filter property, after the `{n}.` put before it.
pub(crate) fn filter_instance(path: &str) -> &str {
    match path.strip_prefix('{').and_then(|rest| rest.split_once("}.")) {
        Some((_, instance)) => instance,
        None => path,
    }
}

/// Whether desktop programs may capture, from the `Value` of the microphone's consent keys: the machine's, the user's
/// and the user's for programs outside the Store (`NonPackaged`); `None` where a key is absent.
pub(crate) fn consent(machine: Option<&str>, user: Option<&str>, desktop: Option<&str>) -> Consent {
    let all = [machine, user, desktop];
    if all.contains(&Some("Deny")) {
        return Consent::Denied;
    }
    if desktop == Some("Allow") || (desktop.is_none() && user == Some("Allow")) {
        return Consent::Allowed;
    }
    Consent::Unreadable
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usb_ids_come_from_the_instance_path() {
        assert_eq!(
            usb_id(r"USB\VID_1397&PID_0507&MI_00\7&2B1F&0&0000"),
            Some(UsbId { vendor: 0x1397, product: 0x0507 })
        );
        assert_eq!(usb_id(r"usb\vid_1397&pid_050a"), Some(UsbId { vendor: 0x1397, product: 0x050a }));
        assert_eq!(usb_id(r"HDAUDIO\FUNC_01&VEN_10EC&DEV_0256"), None);
        assert_eq!(usb_id(r"USB\VID_13"), None);
    }

    #[test]
    fn the_filter_property_loses_its_prefix() {
        assert_eq!(
            filter_instance(r"{1}.USB\VID_1397&PID_0507&MI_00\7&2B1F&0&0000"),
            r"USB\VID_1397&PID_0507&MI_00\7&2B1F&0&0000"
        );
        assert_eq!(filter_instance(r"HDAUDIO\FUNC_01"), r"HDAUDIO\FUNC_01");
    }

    #[test]
    fn any_deny_denies() {
        assert_eq!(consent(Some("Allow"), Some("Allow"), Some("Deny")), Consent::Denied);
        assert_eq!(consent(Some("Deny"), None, Some("Allow")), Consent::Denied);
        assert_eq!(consent(Some("Allow"), Some("Allow"), Some("Allow")), Consent::Allowed);
        assert_eq!(consent(None, Some("Allow"), None), Consent::Allowed);
        assert_eq!(consent(None, None, None), Consent::Unreadable);
    }
}
