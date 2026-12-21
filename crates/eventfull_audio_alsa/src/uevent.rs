//! The kernel's uevents as they arrive on its netlink socket: `add@/devices/.../sound/card2` and its `KEY=value` lines.

/// What a uevent says happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    /// A device was added.
    Add,
    /// A device was removed.
    Remove,
    /// A device changed, was bound to a driver, or another action.
    Other,
}

/// A uevent of the sound subsystem about one card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SoundEvent {
    /// What happened.
    pub(crate) action: Action,
    /// The card's index.
    pub(crate) card: u32,
}

/// The sound event in a kernel uevent message; `None` for another subsystem, a device of no card, or a message that
/// is not a kernel uevent (udev's own start with `libudev`).
pub(crate) fn sound_event(message: &[u8]) -> Option<SoundEvent> {
    let mut fields = message.split(|&b| b == 0).filter_map(|field| std::str::from_utf8(field).ok());
    let header = fields.next()?;
    let (_, header_path) = header.split_once('@')?;
    let mut action = None;
    let mut subsystem = None;
    let mut devpath = None;
    for field in fields {
        match field.split_once('=') {
            Some(("ACTION", value)) => action = Some(value),
            Some(("SUBSYSTEM", value)) => subsystem = Some(value),
            Some(("DEVPATH", value)) => devpath = Some(value),
            _ => {}
        }
    }
    if subsystem? != "sound" {
        return None;
    }
    let action = match action? {
        "add" => Action::Add,
        "remove" => Action::Remove,
        _ => Action::Other,
    };
    let card = card_of(devpath.unwrap_or(header_path))?;
    Some(SoundEvent { action, card })
}

/// The card index a sound device's path names in its last part: `card2`, `controlC2`, `pcmC2D0c`, `hwC2D0`,
/// `midiC2D0`.
fn card_of(devpath: &str) -> Option<u32> {
    let last = devpath.rsplit('/').next()?;
    let rest = ["card", "controlC", "pcmC", "hwC", "midiC"].iter().find_map(|prefix| last.strip_prefix(prefix))?;
    let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
    rest.get(..end).filter(|digits| !digits.is_empty())?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::{Action, SoundEvent, sound_event};

    fn message(fields: &[&str]) -> Vec<u8> {
        fields.join("\0").into_bytes()
    }

    #[test]
    fn reads_a_card_added() {
        let added = message(&[
            "add@/devices/pci0000:00/0000:00:14.0/usb3/3-1/3-1:1.0/sound/card2",
            "ACTION=add",
            "DEVPATH=/devices/pci0000:00/0000:00:14.0/usb3/3-1/3-1:1.0/sound/card2",
            "SUBSYSTEM=sound",
            "SEQNUM=4711",
        ]);
        assert_eq!(sound_event(&added), Some(SoundEvent { action: Action::Add, card: 2 }));
    }

    #[test]
    fn reads_each_device_of_a_card() {
        for (path, card) in [
            ("sound/card1/pcmC1D0c", 1),
            ("sound/card12/controlC12", 12),
            ("sound/card3/hwC3D0", 3),
        ] {
            let removed = message(&[
                &format!("remove@/devices/x/{path}"),
                "ACTION=remove",
                "SUBSYSTEM=sound",
                &format!("DEVPATH=/devices/x/{path}"),
            ]);
            assert_eq!(sound_event(&removed), Some(SoundEvent { action: Action::Remove, card }), "{path}");
        }
        let changed = message(&[
            "change@/devices/x/sound/card1",
            "ACTION=change",
            "SUBSYSTEM=sound",
            "DEVPATH=/devices/x/sound/card1",
        ]);
        assert_eq!(sound_event(&changed), Some(SoundEvent { action: Action::Other, card: 1 }));
    }

    #[test]
    fn ignores_the_rest() {
        let usb = message(&[
            "add@/devices/x/usb3/3-1",
            "ACTION=add",
            "SUBSYSTEM=usb",
            "DEVPATH=/devices/x/usb3/3-1",
        ]);
        let timer = message(&[
            "add@/devices/virtual/sound/timer",
            "ACTION=add",
            "SUBSYSTEM=sound",
            "DEVPATH=/devices/virtual/sound/timer",
        ]);
        let udev = b"libudev\0\xfe\xed\xca\xfe".to_vec();
        for other in [usb, timer, udev, Vec::new(), b"add@".to_vec()] {
            assert_eq!(sound_event(&other), None);
        }
    }
}
