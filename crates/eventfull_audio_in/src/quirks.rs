//! What earlier checks found about particular devices and drivers, keyed by USB id and driver version.

use crate::endpoint::{QuirkOwned, UsbId};

struct Entry {
    usb: UsbId,
    driver_version: Option<&'static str>,
    what: &'static str,
}

const BEHRINGER_UMC202HD: UsbId = UsbId { vendor: 0x1397, product: 0x0507 };

const TABLE: &[Entry] = &[
    Entry {
        usb: BEHRINGER_UMC202HD,
        driver_version: None,
        what: "input gain, Line/Inst, +48 V and direct monitoring are knobs and switches only; no control reaches the host",
    },
    Entry {
        usb: BEHRINGER_UMC202HD,
        driver_version: Some("10.0.26100.10248"),
        what: "exclusive capture takes 2 channels, 24 valid bits in 32, at 44.1, 48, 88.2, 96, 176.4 and 192 kHz only",
    },
];

/// The quirks known for the device `usb` on driver `driver_version`: those of every version and those of this one.
pub fn quirks(usb: UsbId, driver_version: Option<&str>) -> Vec<QuirkOwned> {
    TABLE
        .iter()
        .filter(|e| e.usb == usb && e.driver_version.is_none_or(|v| Some(v) == driver_version))
        .map(|e| QuirkOwned {
            usb: e.usb,
            driver_version: e.driver_version.map(str::to_owned),
            what: e.what.to_owned(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_entry_needs_its_version() {
        assert_eq!(quirks(BEHRINGER_UMC202HD, None).len(), 1);
        assert_eq!(quirks(BEHRINGER_UMC202HD, Some("10.0.26100.10248")).len(), 2);
        assert_eq!(quirks(UsbId { vendor: 1, product: 2 }, None), []);
    }
}
