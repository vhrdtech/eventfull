//! What sysfs tells about a card's device: its USB identity and the kernel module driving it.

use std::fs;
use std::path::{Path, PathBuf};

use eventfull_audio_in::UsbDevice;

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
        eventfull_sysfs::usb(&self.card_device(card)?)
    }

    /// The kernel module driving card `card` (`snd_usb_audio`, `snd_hda_intel`), else its driver's name.
    pub(crate) fn module(&self, card: u32) -> Option<String> {
        eventfull_sysfs::module(&self.card_device(card)?)
    }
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
