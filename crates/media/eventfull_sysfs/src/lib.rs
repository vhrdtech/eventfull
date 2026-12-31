//! What sysfs tells of a device, read with bounds: its USB identity and the kernel module driving it. No device is
//! opened.

use std::fs;
use std::io::Read;
use std::path::Path;

use exact_units::Bytes;
use ww_usb_id::{UsbDevice, UsbId, UsbPath, UsbSerial};

/// Most bytes read of one sysfs attribute: each is a line.
pub const ATTRIBUTE_MAX: Bytes<u64> = Bytes::new(4096);

/// Most parents walked up from a device to its USB device: an interface sits right under it.
const PARENTS_MAX: usize = 4;

/// The text of a file of the kernel's (`/proc`, sysfs), at most `max` bytes of it; `None` when it cannot be read or is
/// not UTF-8.
pub fn text(path: &Path, max: Bytes<u64>) -> Option<String> {
    let mut text = String::new();
    fs::File::open(path).ok()?.take(max.get()).read_to_string(&mut text).ok()?;
    Some(text)
}

/// The USB device that `device`, a resolved folder of sysfs, is or belongs to: its ids, serial and port; `None` for a
/// device on no USB port.
pub fn usb(device: &Path) -> Option<UsbDevice> {
    let usb = device.ancestors().take(PARENTS_MAX).find(|dir| dir.join("idVendor").is_file())?;
    let hex = |name: &str| u16::from_str_radix(attribute(&usb.join(name))?.trim(), 16).ok();
    let id = UsbId::new(hex("idVendor")?, hex("idProduct")?);
    let serial = attribute(&usb.join("serial")).and_then(|serial| UsbSerial::new(serial.trim()).ok());
    Some(UsbDevice { id, serial, path: usb_path(usb) })
}

/// The kernel module driving `device`, a resolved folder of sysfs (`snd_usb_audio`, `uvcvideo`), else its driver's name.
pub fn module(device: &Path) -> Option<String> {
    let driver = fs::canonicalize(device.join("driver")).ok()?;
    let module = fs::canonicalize(driver.join("module")).ok();
    let named = module.as_deref().unwrap_or(&driver);
    named.file_name()?.to_str().map(str::to_owned)
}

/// The port path of the USB device at `usb`: its bus number and its `devpath`'s ports (`1.2`).
fn usb_path(usb: &Path) -> Option<UsbPath> {
    let bus: u32 = attribute(&usb.join("busnum"))?.trim().parse().ok()?;
    let devpath = attribute(&usb.join("devpath"))?;
    let ports: Option<Vec<u8>> = devpath.trim().split('.').map(|port| port.parse().ok()).collect();
    UsbPath::new(&format!("{bus:03}"), &ports?).ok()
}

fn attribute(path: &Path) -> Option<String> {
    text(path, ATTRIBUTE_MAX)
}

#[cfg(test)]
mod tests {
    use exact_units::Bytes;

    use super::text;

    #[test]
    fn a_text_is_read_to_its_bound() {
        let root = tempfile::tempdir().expect("a scratch folder");
        let file = root.path().join("name");
        std::fs::write(&file, "0123456789").expect("a scratch file");
        assert_eq!(text(&file, Bytes::new(4)).as_deref(), Some("0123"));
        assert_eq!(text(&root.path().join("none"), Bytes::new(4)), None);
    }
}
