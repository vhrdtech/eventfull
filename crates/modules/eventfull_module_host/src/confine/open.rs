//! What stays open to a confined program, from what the system closes and what the program asked for.
//!
//! What a dialog has to say of the systems:
//!
//! - Linux with Landlock keeps a module to what it was granted.
//! - Windows keeps a module from the person's files, the network and other programs. The GPU, the desktop, some services
//!   and drives without permissions stay open, and Windows itself and installed programs can be read.
//! - macOS protects nothing yet: a module reaches all the person can, their files first.
//! - The GPU is an act of trust on every system. Its driver is a large part of the kernel, made for programs that mean
//!   well, and the memory of the module has no full limit any more.

use super::Confinement;

/// Something a confined program can still reach, with the person's own rights.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum OpenPart {
    /// Reading the person's files.
    ReadFiles,
    /// Writing the person's files.
    WriteFiles,
    /// Whether a file of the person exists, with its size and times and where a link leads, not its contents.
    FileDetails,
    /// Changing the permissions, times and extended attributes of the person's files.
    FileModes,
    /// TCP connections, to the internet, to the devices of the local network and to programs of this PC: some of those
    /// ask for no password, and some start programs that are not confined. The system can't tell one from the other. The
    /// program calls only: no other one can connect to it.
    Tcp,
    /// UDP packets, to and from the internet, the devices of the local network and programs of this PC, as with
    /// [Tcp](Self::Tcp).
    Udp,
    /// Other network protocols. One of them, Multipath TCP, reaches TCP servers too.
    OtherNetwork,
    /// Sockets without a network address, by which programs of this PC reach each other, such as the desktop's services:
    /// some start programs that are not confined. Programs that wait at a network address are reached by [Tcp](Self::Tcp)
    /// and [Udp](Self::Udp).
    LocalSockets,
    /// Signals to the person's other programs, which can end them.
    Signals,
    /// How much of the PC's time the person's other programs get.
    Scheduling,
    /// Memory and message queues that other programs of the person share by a number.
    SharedMemory,
    /// The secrets the kernel keeps for the person, such as those of network drives.
    Keys,
    /// The GPU and its driver in the kernel, which other programs draw with too. A module that computes there can slow or
    /// stop what is on the screen, and a fault of the driver is a way out of all the other limits. The driver also says
    /// which GPU this is, some down to the single one, which tells this PC from others. It says nothing of the screens.
    Gpu,
    /// Devices: those given to it, or every one where the system can't tell them apart.
    Devices,
    /// Memory without a limit. With the GPU the limit holds for the program's own memory only: what it shares with the
    /// GPU, or keeps in the GPU, has none.
    Memory,
    /// Programs it starts that outlive it. On Unix they stay confined, each with a memory limit of its own.
    Detached,
    /// Room on the disk. The system limits the size of one file it writes, not how many it writes. The host counts them
    /// all while the module runs, and ends one that writes more than granted: a moment later, so more can be written.
    ///
    /// On Windows this is open to every module: the system gives each a small folder and settings of its own, which nobody
    /// counts. They go with the module.
    Disk,
    /// Running on after an app that ended without ending it, such as in a crash. It stays confined, and on Linux the next
    /// start of the app ends it: [clear_work](crate::clear_work).
    OutlivesApp,
    /// Files on drives that keep no permissions, such as most USB sticks and memory cards: Windows has nothing there by which
    /// it could tell the program from the person.
    PlainDrives,
    /// What the desktop shares among its programs, such as the clipboard and what is on the screen.
    Desktop,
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
    /// The GPU.
    pub(super) gpu: bool,
    pub(super) memory: bool,
    pub(super) detached: bool,
    /// What only a filter of system calls closes: changes to files by their paths, protocols besides TCP and UDP, shared
    /// memory, the kernel's keys and the share of the PC's time that other programs get.
    pub(super) by_calls: bool,
    /// Running on after the app.
    pub(super) outlives_app: bool,
    /// Files on drives without permissions.
    pub(super) plain_drives: bool,
    /// What the programs of the desktop share.
    pub(super) desktop: bool,
    /// Any place to write to that was not granted, the program's own included.
    pub(super) own_store: bool,
}

impl Closes {
    /// Whether the person's files are closed, to read and to write.
    pub(super) const fn files(&self) -> bool {
        self.read_files && self.write_files
    }

    /// What this system closes, by asking it.
    #[cfg(target_os = "linux")]
    pub(super) fn here() -> Self {
        Self::on_linux(super::rules::abi())
    }

    /// What this system closes: nothing for sure. Nothing was run on a Mac: its limits are set, but memory is not said to
    /// be closed.
    #[cfg(not(any(target_os = "linux", windows)))]
    pub(super) fn here() -> Self {
        Self::default()
    }

    /// What this system closes. One that makes no app container starts no module, so nothing is asked here.
    #[cfg(windows)]
    pub(super) fn here() -> Self {
        Self::on_windows()
    }

    /// What an app container without capabilities and a job close on Windows.
    #[cfg(any(windows, test))]
    pub(super) const fn on_windows() -> Self {
        Self {
            read_files: true,
            write_files: true,
            tcp: true,
            udp: true,
            // some services of the system and of other programs answer every app container
            local_sockets: false,
            signals: true,
            devices: true,
            gpu: false,
            memory: true,
            // the job has all it starts
            detached: true,
            // each of these asks for a right to the object, which no container has unless it was named
            by_calls: true,
            outlives_app: true,
            plain_drives: false,
            desktop: false,
            own_store: false,
        }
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
        if abi < ABI::V1 {
            // files and other programs are open then, and through them everything the filter refuses, memory without a
            // limit too: a file that the desktop starts as a program at the next login is enough
            return Self::default();
        }
        Self {
            read_files: true,
            // before version 3 any file could be cut to nothing
            write_files: abi >= ABI::V3,
            tcp: filter || abi >= ABI::V4,
            udp: filter || abi >= ABI::V10,
            // version 6 closes the sockets without a file, version 9 those named by one
            local_sockets: filter || abi >= ABI::V9,
            // without the filter another process can be given limits that end it
            signals: filter && abi >= ABI::V6,
            devices: true,
            gpu: true,
            memory: true,
            detached: filter,
            by_calls: filter,
            // a thread has no such signal, and a program started anew from one takes its place without it. The filter
            // can't refuse that to a module: BECOMING in calls.rs says why
            outlives_app: false,
            // the rules name files, whatever drive they are on
            plain_drives: abi >= ABI::V3,
            // the desktop is behind its sockets
            desktop: filter || abi >= ABI::V9,
            own_store: abi >= ABI::V3,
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
        (OpenPart::FileModes, !closes.by_calls),
        (OpenPart::Tcp, network || !closes.tcp),
        (OpenPart::Udp, network || !closes.udp),
        (OpenPart::OtherNetwork, !closes.by_calls),
        (OpenPart::LocalSockets, !closes.local_sockets),
        (OpenPart::Signals, !closes.signals),
        (OpenPart::Scheduling, !closes.by_calls),
        (OpenPart::SharedMemory, !closes.by_calls),
        (OpenPart::Keys, !closes.by_calls),
        (OpenPart::Gpu, confinement.gpu || !closes.gpu),
        (OpenPart::Devices, !confinement.devices.is_empty() || !closes.devices),
        (OpenPart::Memory, confinement.memory.is_none() || confinement.gpu || !closes.gpu || !closes.memory),
        (OpenPart::Detached, !closes.detached),
        (OpenPart::Disk, confinement.writable().is_some() || !closes.own_store),
        (OpenPart::OutlivesApp, !closes.outlives_app),
        (OpenPart::PlainDrives, !closes.plain_drives),
        (OpenPart::Desktop, !closes.desktop),
    ]
    .into_iter()
    .filter_map(|(part, open)| open.then_some(part))
    .collect()
}

#[cfg(test)]
mod tests {
    use exact_units::Bytes;

    use super::*;

    /// How many parts there are.
    const PARTS: usize = 20;

    fn nothing_asked() -> Confinement {
        Confinement {
            memory: Some(Bytes::new(1 << 20)),
            read: Vec::new(),
            write: Vec::new(),
            written: None,
            network: false,
            gpu: false,
            devices: Vec::new(),
        }
    }

    #[test]
    fn a_system_that_closes_nothing_has_every_part_open() {
        let open = parts(&Closes::default(), &nothing_asked());
        assert_eq!(open.len(), PARTS);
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
            gpu: true,
            memory: true,
            detached: true,
            by_calls: true,
            outlives_app: true,
            plain_drives: true,
            desktop: true,
            own_store: true,
        };
        let asked = Confinement {
            memory: None,
            write: vec!["/work".into()],
            written: Some(Bytes::new(1 << 20)),
            network: true,
            gpu: true,
            devices: vec!["/dev/ttyACM0".into()],
            ..nothing_asked()
        };
        let added = [
            OpenPart::Tcp,
            OpenPart::Udp,
            OpenPart::Gpu,
            OpenPart::Devices,
            OpenPart::Memory,
            OpenPart::Disk,
        ];
        let without = parts(&closes, &nothing_asked());
        let with = parts(&closes, &asked);
        for part in added {
            assert!(!without.contains(&part) && with.contains(&part), "{part:?}");
        }
        assert_eq!(with.len(), without.len() + added.len());
    }

    #[test]
    fn the_gpu_opens_itself_and_memory() {
        let closes = Closes { gpu: true, memory: true, ..Closes::default() };
        let without = parts(&closes, &nothing_asked());
        let with = parts(&closes, &Confinement { gpu: true, ..nothing_asked() });
        let added: Vec<OpenPart> = with.into_iter().filter(|part| !without.contains(part)).collect();
        assert_eq!(added, [OpenPart::Gpu, OpenPart::Memory]);
    }

    #[test]
    fn a_folder_without_bytes_to_write_opens_no_room_on_the_disk() {
        let closes = Closes { own_store: true, ..Closes::default() };
        for written in [None, Some(Bytes::new(0))] {
            let asked = Confinement { write: vec!["/work".into()], written, ..nothing_asked() };
            assert!(!parts(&closes, &asked).contains(&OpenPart::Disk), "{written:?}");
        }
    }

    #[test]
    fn files_are_closed_only_to_read_and_to_write() {
        let both = Closes { read_files: true, write_files: true, ..Closes::default() };
        assert!(both.files());
        assert!(!Closes { write_files: false, ..both }.files());
        assert!(!Closes { read_files: false, ..both }.files());
    }

    #[test]
    fn windows_closes_files_network_and_what_outlives_the_app() {
        let closes = Closes::on_windows();
        assert!(closes.files());
        let open = [
            OpenPart::FileDetails,
            OpenPart::LocalSockets,
            OpenPart::Gpu,
            OpenPart::Memory,
            OpenPart::Disk,
            OpenPart::PlainDrives,
            OpenPart::Desktop,
        ];
        assert_eq!(parts(&closes, &nothing_asked()), open);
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
    fn with_the_filter_and_the_rules_on_files_little_stays_open() {
        use landlock::ABI;
        let open = |abi| parts(&Closes::with(abi, true), &nothing_asked());
        assert_eq!(open(ABI::V6), [OpenPart::FileDetails, OpenPart::OutlivesApp]);
        assert!(open(ABI::V5).contains(&OpenPart::Signals));
        // through a file or another program it reaches all that the filter alone refuses
        assert_eq!(open(ABI::Unsupported).len(), PARTS);
        let without = parts(&Closes::with(ABI::V10, false), &nothing_asked());
        for part in [OpenPart::OtherNetwork, OpenPart::Signals, OpenPart::Keys, OpenPart::Detached] {
            assert!(without.contains(&part), "{part:?}");
        }
    }
}
