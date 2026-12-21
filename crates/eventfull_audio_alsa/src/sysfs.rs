//! What sysfs tells about a card's device: its USB identity and the kernel module driving it.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use eventfull_audio_in::{UsbDevice, UsbId};
use ww_usb_id::{UsbPath, UsbSerial};

/// Most bytes read of one sysfs attribute: each is a line.
const READ_MAX: u64 = 4096;

/// Most parents walked up from a card's device to its USB device: an interface sits right under it.
const PARENTS_MAX: usize = 4;

/// `/sys`, or a copy of its files under another root in tests.
#[derive(Debug, Clone)]
pub(crate) struct Sys {
    root: PathBuf,
}

impl Sys {
    /// The system's `/sys`.
    pub(crate) fn system() -> Self {
        Self::at(Path::new("/sys"))
    }

    /// The files under `root`, laid out as `/sys`.
    pub(crate) fn at(root: &Path) -> Self {
        Self { root: root.to_owned() }
    }

    /// The device of card `card`, resolved: a USB interface, a PCI function, a platform device.
    fn card_device(&self, card: u32) -> Option<PathBuf> {
        fs::canonicalize(self.root.join(format!("class/sound/card{card}/device"))).ok()
    }

    /// The USB device of card `card`: its ids, serial and port; `None` for a card on no USB device.
    pub(crate) fn usb(&self, card: u32) -> Option<UsbDevice> {
        let device = self.card_device(card)?;
        let usb = device.ancestors().take(PARENTS_MAX).find(|dir| dir.join("idVendor").is_file())?;
        let hex = |name: &str| u16::from_str_radix(read(&usb.join(name))?.trim(), 16).ok();
        let id = UsbId::new(hex("idVendor")?, hex("idProduct")?);
        let serial = read(&usb.join("serial")).and_then(|serial| UsbSerial::new(serial.trim()).ok());
        Some(UsbDevice { id, serial, path: usb_path(usb) })
    }

    /// The kernel module driving card `card` (`snd_usb_audio`, `snd_hda_intel`), else its driver's name.
    pub(crate) fn module(&self, card: u32) -> Option<String> {
        let driver = fs::canonicalize(self.card_device(card)?.join("driver")).ok()?;
        let module = fs::canonicalize(driver.join("module")).ok();
        let named = module.as_deref().unwrap_or(&driver);
        named.file_name()?.to_str().map(str::to_owned)
    }
}

/// The port path of the USB device at `usb`: its bus number and its `devpath`'s ports (`1.2`).
fn usb_path(usb: &Path) -> Option<UsbPath> {
    let bus: u32 = read(&usb.join("busnum"))?.trim().parse().ok()?;
    let devpath = read(&usb.join("devpath"))?;
    let ports: Option<Vec<u8>> = devpath.trim().split('.').map(|port| port.parse().ok()).collect();
    UsbPath::new(&format!("{bus:03}"), &ports?).ok()
}

/// An attribute's text, at most [READ_MAX] bytes of it.
fn read(path: &Path) -> Option<String> {
    let mut text = String::new();
    fs::File::open(path).ok()?.take(READ_MAX).read_to_string(&mut text).ok()?;
    Some(text)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::Path;

    use eventfull_audio_in::UsbId;

    use super::Sys;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().expect("a parent")).expect("a scratch folder");
        fs::write(path, text).expect("a scratch file");
    }

    #[test]
    fn reads_a_usb_card() {
        let root = tempfile::tempdir().expect("a scratch folder");
        let usb = root.path().join("devices/pci0000:00/0000:00:14.0/usb3/3-1.2");
        let interface = usb.join("3-1.2:1.0");
        write(&usb.join("idVendor"), "1397\n");
        write(&usb.join("idProduct"), "0507\n");
        write(&usb.join("serial"), "A1B2\n");
        write(&usb.join("busnum"), "3\n");
        write(&usb.join("devpath"), "1.2\n");
        let module = root.path().join("module/snd_usb_audio");
        let driver = root.path().join("bus/usb/drivers/snd-usb-audio");
        fs::create_dir_all(&module).expect("a scratch folder");
        fs::create_dir_all(&driver).expect("a scratch folder");
        symlink(&module, driver.join("module")).expect("a link");
        fs::create_dir_all(&interface).expect("a scratch folder");
        symlink(&driver, interface.join("driver")).expect("a link");
        fs::create_dir_all(root.path().join("class/sound/card2")).expect("a scratch folder");
        symlink(&interface, root.path().join("class/sound/card2/device")).expect("a link");

        let sys = Sys::at(root.path());
        let device = sys.usb(2).expect("a USB card");
        assert_eq!(device.id, UsbId::new(0x1397, 0x0507));
        assert_eq!(device.serial.as_ref().map(|s| s.as_str()), Some("A1B2"));
        let path = device.path.expect("a port path");
        assert_eq!((path.bus(), path.ports()), ("003", &[1, 2][..]));
        assert_eq!(sys.module(2).as_deref(), Some("snd_usb_audio"));
    }

    #[test]
    fn a_pci_card_has_no_usb_device() {
        let root = tempfile::tempdir().expect("a scratch folder");
        let function = root.path().join("devices/pci0000:00/0000:04:00.6");
        let driver = root.path().join("bus/pci/drivers/snd_hda_intel");
        fs::create_dir_all(&function).expect("a scratch folder");
        fs::create_dir_all(&driver).expect("a scratch folder");
        symlink(&driver, function.join("driver")).expect("a link");
        fs::create_dir_all(root.path().join("class/sound/card1")).expect("a scratch folder");
        symlink(&function, root.path().join("class/sound/card1/device")).expect("a link");

        let sys = Sys::at(root.path());
        assert_eq!(sys.usb(1), None);
        assert_eq!(sys.module(1).as_deref(), Some("snd_hda_intel"));
        assert_eq!(sys.usb(5), None);
        assert_eq!(sys.module(5), None);
    }
}
