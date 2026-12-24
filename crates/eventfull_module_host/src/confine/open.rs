//! What stays open to a confined program, from what the system closes and what the program asked for.

use super::Confinement;

/// Something a confined program can still reach, with the person's own rights.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum OpenPart {
    /// Reading the person's files.
    ReadFiles,
    /// Writing the person's files.
    WriteFiles,
    /// Which files of the person exist, with their sizes and times, not their contents.
    FileDetails,
    /// Changing the permissions, times and extended attributes of the person's files.
    FileModes,
    /// TCP connections.
    Tcp,
    /// UDP packets.
    Udp,
    /// Other network protocols. One of them, Multipath TCP, reaches TCP servers too.
    OtherNetwork,
    /// Sockets of other programs of this PC, such as the desktop's services: some start programs that are not confined.
    LocalSockets,
    /// Signals to the person's other programs, which can end them.
    Signals,
    /// Devices: every one of the kinds a module can ask for, not only those the person allowed.
    Devices,
    /// Memory without a limit.
    Memory,
    /// Programs it starts that outlive it. They stay confined, each with a memory limit of its own.
    Detached,
}

/// What this system closes to a program that did not ask for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Closes {
    pub(super) read_files: bool,
    pub(super) write_files: bool,
    pub(super) tcp: bool,
    pub(super) udp: bool,
    pub(super) local_sockets: bool,
    pub(super) signals: bool,
    pub(super) devices: bool,
    pub(super) memory: bool,
    pub(super) detached: bool,
}

impl Closes {
    /// What this system closes, by asking it.
    #[cfg(target_os = "linux")]
    pub(super) fn here() -> Self {
        Self::by_landlock(super::rules::abi())
    }

    /// What this system closes. Nothing was run on a Mac: its limits are set, but memory is not said to be closed.
    #[cfg(all(unix, not(target_os = "linux")))]
    pub(super) fn here() -> Self {
        Self::default()
    }

    /// What this system closes: the host's job object limits memory and ends every program the module starts.
    #[cfg(not(unix))]
    pub(super) fn here() -> Self {
        Self { memory: true, detached: true, ..Self::default() }
    }

    /// What Linux closes with this version of Landlock.
    #[cfg(target_os = "linux")]
    pub(super) fn by_landlock(abi: landlock::ABI) -> Self {
        use landlock::ABI;
        Self {
            read_files: abi >= ABI::V1,
            // before version 3 any file could be cut to nothing
            write_files: abi >= ABI::V3,
            tcp: abi >= ABI::V4,
            udp: abi >= ABI::V10,
            // version 6 closes the sockets without a file, version 9 those named by one
            local_sockets: abi >= ABI::V9,
            signals: abi >= ABI::V6,
            devices: abi >= ABI::V1,
            memory: true,
            // a child in a session of its own is not in the group the host ends
            detached: false,
        }
    }
}

/// The parts open to a program confined as `confinement` says, on a system that closes `closes`. The one place that
/// says it: before the start for the dialog, and after it for [Confined](super::Confined).
pub(super) fn parts(closes: &Closes, confinement: &Confinement) -> Vec<OpenPart> {
    let network = confinement.network;
    [
        (OpenPart::ReadFiles, !closes.read_files),
        (OpenPart::WriteFiles, !closes.write_files),
        // no system here closes these two
        (OpenPart::FileDetails, true),
        (OpenPart::FileModes, true),
        (OpenPart::Tcp, network || !closes.tcp),
        (OpenPart::Udp, network || !closes.udp),
        (OpenPart::OtherNetwork, true),
        (OpenPart::LocalSockets, !closes.local_sockets),
        (OpenPart::Signals, !closes.signals),
        (OpenPart::Devices, confinement.devices || !closes.devices),
        (OpenPart::Memory, confinement.memory.is_none() || !closes.memory),
        (OpenPart::Detached, !closes.detached),
    ]
    .into_iter()
    .filter_map(|(part, open)| open.then_some(part))
    .collect()
}

#[cfg(test)]
mod tests {
    use exact_units::Bytes;

    use super::*;

    fn nothing_asked() -> Confinement {
        Confinement {
            memory: Some(Bytes::new(1 << 20)),
            read: Vec::new(),
            write: Vec::new(),
            network: false,
            devices: false,
        }
    }

    #[test]
    fn a_system_that_closes_nothing_has_every_part_open() {
        let open = parts(&Closes::default(), &nothing_asked());
        assert_eq!(open.len(), 12);
        assert!(open.is_sorted());
    }

    #[test]
    fn what_was_asked_for_is_open_whatever_the_system_closes() {
        let closes = Closes {
            read_files: true,
            write_files: true,
            tcp: true,
            udp: true,
            local_sockets: true,
            signals: true,
            devices: true,
            memory: true,
            detached: true,
        };
        let asked = Confinement { memory: None, network: true, devices: true, ..nothing_asked() };
        let added = [OpenPart::Tcp, OpenPart::Udp, OpenPart::Devices, OpenPart::Memory];
        let without = parts(&closes, &nothing_asked());
        let with = parts(&closes, &asked);
        for part in added {
            assert!(!without.contains(&part) && with.contains(&part), "{part:?}");
        }
        assert_eq!(with.len(), without.len() + added.len());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn each_part_closes_with_the_landlock_version_that_has_it() {
        use landlock::ABI;
        let versions = [
            (OpenPart::ReadFiles, ABI::Unsupported, ABI::V1),
            (OpenPart::WriteFiles, ABI::V2, ABI::V3),
            (OpenPart::Tcp, ABI::V3, ABI::V4),
            (OpenPart::Signals, ABI::V5, ABI::V6),
            (OpenPart::LocalSockets, ABI::V8, ABI::V9),
            (OpenPart::Udp, ABI::V9, ABI::V10),
        ];
        for (part, last_open, first_closed) in versions {
            let open = |abi| parts(&Closes::by_landlock(abi), &nothing_asked()).contains(&part);
            assert!(open(last_open), "{part:?}");
            assert!(!open(first_closed), "{part:?}");
        }
    }
}
