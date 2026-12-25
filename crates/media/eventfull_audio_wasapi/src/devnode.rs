//! What a device's instance path and the privacy settings say, read apart from the system calls that fetch them.

use eventfull_audio_in::{Consent, UsbDevice, UsbId};
use ww_usb_id::{UsbPath, UsbSerial};

/// The USB ids in a device instance path such as `USB\VID_1397&PID_0507&MI_00\7&2B1F&0&0000`.
pub(crate) fn usb_id(instance: &str) -> Option<UsbId> {
    let upper = instance.to_ascii_uppercase();
    let hex = |key: &str| {
        let at = upper.find(key)? + key.len();
        u16::from_str_radix(upper.get(at..at + 4)?, 16).ok()
    };
    Some(UsbId::new(hex("VID_")?, hex("PID_")?))
}

/// Whether `instance` is a USB device's own node, `USB\VID_1397&PID_0507\…`, not one of its interfaces (`&MI_`).
pub(crate) fn is_usb_device(instance: &str) -> bool {
    usb_id(instance).is_some() && !instance.to_ascii_uppercase().contains("&MI_")
}

/// Whether `instance` is a node of a Bluetooth device: its enumerator is one of Windows' Bluetooth buses (`BTHENUM`,
/// `BTHHFENUM`, `BTHLEDEVICE`). Opening the input of such a headset takes it out of its music profile.
pub(crate) fn is_bluetooth(instance: &str) -> bool {
    let enumerator = instance.split('\\').next().unwrap_or_default();
    enumerator.get(..3).is_some_and(|bus| bus.eq_ignore_ascii_case("BTH"))
}

/// The USB device of a device node: its ids from the instance path, its serial, and its port from `location`, the
/// node's first location path; `None` for a node of no USB device.
pub(crate) fn usb_device(instance: &str, location: Option<&str>) -> Option<UsbDevice> {
    Some(UsbDevice {
        id: usb_id(instance)?,
        serial: usb_serial(instance),
        path: location.and_then(usb_path),
    })
}

/// The serial in a USB device's instance path, its last part: none for a device that reports none, whose last part
/// Windows makes up with `&` in it (`5&2B1F&0&7`).
fn usb_serial(instance: &str) -> Option<UsbSerial> {
    let (_, last) = instance.rsplit_once('\\')?;
    if last.contains('&') {
        return None;
    }
    UsbSerial::new(last).ok()
}

/// The port path in a location path such as `PCIROOT(0)#PCI(0103)#PCI(0000)#USBROOT(0)#USB(7)`: the root hub's
/// location is the bus, as nusb names it on Windows, and each `#USB(n)` after it a port.
fn usb_path(location: &str) -> Option<UsbPath> {
    let upper = location.to_ascii_uppercase();
    let root = upper.find("#USBROOT(")?;
    let end = root + upper.get(root..)?.find(')')? + 1;
    let ports: Option<Vec<u8>> = upper
        .get(end..)?
        .split('#')
        .skip(1)
        .map(|step| step.strip_prefix("USB(")?.strip_suffix(')')?.parse().ok())
        .collect();
    UsbPath::new(location.get(..end)?, &ports?).ok()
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
        assert_eq!(usb_id(r"USB\VID_1397&PID_0507&MI_00\7&2B1F&0&0000"), Some(UsbId::new(0x1397, 0x0507)));
        assert_eq!(usb_id(r"usb\vid_1397&pid_050a"), Some(UsbId::new(0x1397, 0x050a)));
        assert_eq!(usb_id(r"HDAUDIO\FUNC_01&VEN_10EC&DEV_0256"), None);
        assert_eq!(usb_id(r"USB\VID_13"), None);
    }

    #[test]
    fn a_bluetooth_headset_is_known_by_its_bus() {
        assert!(is_bluetooth(r"BTHHFENUM\BthHFPAudio\8&1A2B3C4D&0&97"));
        assert!(is_bluetooth(r"bthenum\{0000111e-0000-1000-8000-00805f9b34fb}_LOCALMFG&0002\7&0&0"));
        assert!(!is_bluetooth(r"USB\VID_1397&PID_0507&MI_00\7&2B1F&0&0000"));
        assert!(!is_bluetooth(r"HDAUDIO\FUNC_01&VEN_BTH1"));
        assert!(!is_bluetooth("BT"));
        assert!(!is_bluetooth(""));
    }

    #[test]
    fn a_device_without_a_serial_is_named_by_its_port() {
        let device = usb_device(r"USB\VID_1397&PID_0507\5&2B1F&0&7", Some("PCIROOT(0)#PCI(0103)#PCI(0000)#USBROOT(0)#USB(7)"));
        let device = device.expect("a USB device");
        assert_eq!(device.serial, None);
        assert_eq!(device.to_string(), "usb:1397:0507@PCIROOT(0)#PCI(0103)#PCI(0000)#USBROOT(0)-7");
        assert!(is_usb_device(r"USB\VID_1397&PID_0507\5&2B1F&0&7"));
        assert!(!is_usb_device(r"USB\VID_1397&PID_0507&MI_00\7&2B1F&0&0000"));
    }

    #[test]
    fn a_serial_names_a_device_and_a_hub_adds_ports() {
        let device = usb_device(r"USB\VID_0483&PID_5740\3478385A3138", Some("PCIROOT(0)#PCI(1400)#USBROOT(0)#USB(2)#USB(4)"));
        let device = device.expect("a USB device");
        assert_eq!(device.serial.as_ref().map(UsbSerial::as_str), Some("3478385A3138"));
        assert_eq!(device.path.as_ref().map(UsbPath::ports), Some(&[2, 4][..]));
        assert_eq!(device.to_string(), "usb:0483:5740:3478385A3138");
    }

    #[test]
    fn a_location_off_usb_gives_no_port() {
        assert!(usb_path("PCIROOT(0)#PCI(1F03)").is_none());
        assert!(usb_path("PCIROOT(0)#USBROOT(0)#USB(7)#USBMI(0)").is_none());
        assert!(usb_device(r"HDAUDIO\FUNC_01&VEN_10EC", None).is_none());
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
