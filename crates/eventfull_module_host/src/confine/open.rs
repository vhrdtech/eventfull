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
    /// Whether a file of the person exists, with its size and times, not its contents.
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
    /// How much of the PC's time the person's other programs get.
    Scheduling,
    /// Memory and message queues that other programs of the person share by a number.
    SharedMemory,
    /// The secrets the kernel keeps for the person, such as those of network drives.
    Keys,
    /// Devices: those given to it, or every one where the system can't tell them apart.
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
    /// What only a filter of system calls closes: changes to files by their paths, protocols besides TCP and UDP, shared
    /// memory and the kernel's keys.
    pub(super) by_calls: bool,
}

impl Closes {
    /// What this system closes, by asking it.
    #[cfg(target_os = "linux")]
    pub(super) fn here() -> Self {
        Self::on_linux(super::rules::abi())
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

    /// What Linux closes with this version of Landlock, and with the filter of system calls where this build has it. A
    /// kernel that refuses the filter starts no module, so the build alone decides.
    #[cfg(target_os = "linux")]
    pub(super) fn on_linux(abi: landlock::ABI) -> Self {
        Self::with(abi, cfg!(any(target_arch = "x86_64", target_arch = "aarch64")))
    }

    #[cfg(target_os = "linux")]
    fn with(abi: landlock::ABI, filter: bool) -> Self {
        use landlock::ABI;
        Self {
            read_files: abi >= ABI::V1,
            // before version 3 any file could be cut to nothing
            write_files: abi >= ABI::V3,
            tcp: filter || abi >= ABI::V4,
            udp: filter || abi >= ABI::V10,
            // version 6 closes the sockets without a file, version 9 those named by one
            local_sockets: filter || abi >= ABI::V9,
            // without the filter another process can be given limits that end it
            signals: filter && abi >= ABI::V6,
            devices: abi >= ABI::V1,
            memory: true,
            detached: filter,
            by_calls: filter,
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
        (OpenPart::FileDetails, true),
        // an open file can still be changed, so this needs the rules on files too
        (OpenPart::FileModes, !(closes.by_calls && closes.read_files)),
        (OpenPart::Tcp, network || !closes.tcp),
        (OpenPart::Udp, network || !closes.udp),
        (OpenPart::OtherNetwork, !closes.by_calls),
        (OpenPart::LocalSockets, !closes.local_sockets),
        (OpenPart::Signals, !closes.signals),
        (OpenPart::Scheduling, true),
        (OpenPart::SharedMemory, !closes.by_calls),
        (OpenPart::Keys, !closes.by_calls),
        (OpenPart::Devices, !confinement.devices.is_empty() || !closes.devices),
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
            devices: Vec::new(),
        }
    }

    #[test]
    fn a_system_that_closes_nothing_has_every_part_open() {
        let open = parts(&Closes::default(), &nothing_asked());
        assert_eq!(open.len(), 15);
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
            by_calls: true,
        };
        let asked = Confinement {
            memory: None,
            network: true,
            devices: vec!["/dev/ttyACM0".into()],
            ..nothing_asked()
        };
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
            (OpenPart::LocalSockets, ABI::V8, ABI::V9),
            (OpenPart::Udp, ABI::V9, ABI::V10),
        ];
        for (part, last_open, first_closed) in versions {
            let open = |abi| parts(&Closes::with(abi, false), &nothing_asked()).contains(&part);
            assert!(open(last_open), "{part:?}");
            assert!(!open(first_closed), "{part:?}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn with_the_filter_only_details_and_scheduling_stay_open() {
        use landlock::ABI;
        let open = |abi| parts(&Closes::with(abi, true), &nothing_asked());
        assert_eq!(open(ABI::V6), [OpenPart::FileDetails, OpenPart::Scheduling]);
        assert!(open(ABI::V5).contains(&OpenPart::Signals));
        // the filter alone keeps no file from being opened, and an open one can be changed
        assert!(open(ABI::Unsupported).contains(&OpenPart::FileModes));
        let without = parts(&Closes::with(ABI::V10, false), &nothing_asked());
        for part in [OpenPart::OtherNetwork, OpenPart::Signals, OpenPart::Keys, OpenPart::Detached] {
            assert!(without.contains(&part), "{part:?}");
        }
    }
}
