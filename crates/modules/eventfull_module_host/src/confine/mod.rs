//! What a module may reach: memory, files, network.
//!
//! On Linux and macOS the app starts its own program again as a relay. The relay limits itself, then becomes the module
//! by `exec`: no `unsafe` and no window in which the module runs free. On Windows the app starts the module in an app
//! container and a job, both there before its first instruction: [windows].
//!
//! macOS closes neither files nor network here. What Apple offers other programs than those of its store for that is
//! deprecated (`sandbox_init`, `sandbox-exec`) or needs the program itself signed for it (the App Sandbox), which a module
//! of others is not. So there the relay sets what the system documents: limits on memory, open files and the size of a
//! file, no core dumps, nothing of the app left open, and a process group that ends together. As it holds no program to a
//! limit of memory, the host looks at the size of a module and ends one that takes too much. The rest is named as open.

#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
mod calls;
#[cfg(target_os = "linux")]
mod gpu;
#[cfg(unix)]
mod inherited;
#[cfg(unix)]
mod limits;
mod open;
#[cfg(unix)]
mod relay;
mod room;
#[cfg(target_os = "linux")]
mod rules;
#[cfg(windows)]
pub(crate) mod windows;

use std::ffi::OsString;
use std::path::PathBuf;
use std::{fmt, io};

use exact_units::Bytes;

use crate::{Grants, ModuleFile, path_text};

pub use open::OpenPart;
pub use room::MemoryRoom;

/// What a program may reach. A function of its own, so a program that is no module, such as a worker of the app, is
/// confined the same way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confinement {
    /// The most memory it may have. `None`: as much as the system gives. Unix counts what the program can write to, so
    /// memory it made read-only or shared may come on top, up to 1 GiB. So may files in a folder that is kept in memory.
    ///
    /// With [gpu](Self::gpu) only what the program can write to and shares with nobody is limited, as a driver needs far
    /// more addresses than memory. What it shares with the GPU has no limit: each piece is as large as this at most, and
    /// their number is not limited.
    ///
    /// Threads have no limit of their own. The stack of each counts as memory, which bounds those of a program that starts
    /// them in the usual way. One that gives them no stack of their own meets only the limits of the person's session.
    pub memory: Option<Bytes<u64>>,
    /// Files and folders it may read and run, besides the system's libraries. Each must exist.
    pub read: Vec<PathBuf>,
    /// Folders it may read and write in, such as its own working folder. Each must exist. The system starts no program
    /// from there. The loader of the system's libraries still runs one it is given: that stays as confined. Windows does
    /// start one from there, as confined and in the same job.
    ///
    /// On Linux the program makes, writes and cuts files there, and makes folders. It removes and renames nothing and
    /// opens no file without a name, so whoever counts the bytes in the folder finds them all.
    pub write: Vec<PathBuf>,
    /// The most bytes in one file it writes. `None`: not a byte. The system limits no sum: the host counts it. The system
    /// ends a program that writes more into a file, by the signal SIGXFSZ. With [gpu](Self::gpu) one file may have as
    /// many bytes as [memory](Self::memory), as the system limits shared memory the same way. Windows has no such limit.
    pub written: Option<Bytes<u64>>,
    /// Whether it may use the network: TCP and UDP, to the internet, to the devices of the local network and to programs of
    /// this PC that wait at a network address. It waits for no connection itself. Windows keeps the programs of this PC
    /// closed all the same.
    ///
    /// The files that name the servers for names, such as `/etc/resolv.conf`, are those there at the start: where the
    /// system replaces one later, as after joining another network, a running program may find no names any more until it
    /// is started again.
    pub network: bool,
    /// Whether it may compute on the GPU: the nodes that compute, never those that set the mode of a screen, and the files
    /// the drivers read. The person trusts the program far more with it: [OpenPart::Gpu] and [OpenPart::Memory] say why.
    pub gpu: bool,
    /// The devices it may open, by their paths: those the person allowed. Each must exist.
    pub devices: Vec<PathBuf>,
}

/// Linux counts the whole stack of a thread as memory, used or not. The kit's threads and that of long work reserve 28 MiB
/// and use less than one, so a module gets this much on top of its memory and needn't ask for it.
const STACKS: u64 = if cfg!(target_os = "linux") { 32 << 20 } else { 0 };

impl Confinement {
    /// The confinement of a module: it reads its own folder, has `memory`, on Linux 32 MiB more for the stacks of the kit's
    /// threads, and the rest as the person granted it. With temporary
    /// files it writes in `work`, else nowhere.
    pub fn of(module: &ModuleFile, grants: &Grants, work: PathBuf, memory: Bytes<u64>) -> Self {
        Self {
            memory: Some(Bytes::new(memory.get().saturating_add(STACKS))),
            read: module.program.parent().map(PathBuf::from).into_iter().collect(),
            write: grants.temporary_files.map(|_| work).into_iter().collect(),
            written: grants.temporary_files,
            network: grants.network,
            gpu: grants.gpu,
            // no contract gives devices yet: the first one that does finds their paths
            devices: Vec::new(),
        }
    }

    /// The most bytes in one file it writes, where it has a folder for them and may write any.
    fn writable(&self) -> Option<Bytes<u64>> {
        self.written.filter(|written| written.get() > 0 && !self.write.is_empty())
    }
}

/// The program that confines itself and then becomes the module: the app's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relay {
    /// The program to start.
    pub program: PathBuf,
    /// The hidden subcommand before the arguments [relay_main] reads.
    pub command: OsString,
}

/// Limits this process as `confinement` says, for good, and gives what stays open.
///
/// `parent` is the number of the process that started this one, as that process gave it: [std::process::id] there, handed
/// over as an argument. Asked for only here, it could already be the one that takes over when the app has ended.
///
/// Call it before the first thread: on Linux the rules hold for the calling thread and what it starts from then on. The
/// process also ends with the thread that started it. Memory can be limited later, once the threads run: [MemoryRoom].
///
/// On Linux the program starts threads but no other program and does not become one. A thread changes its own share of the
/// processors, not that of another thread. The program reaches no socket without a network address, not even the
/// desktop's, and can't watch folders for changes. A worker that needs one of these can't be confined this way. In turn
/// it can't outlive the app, which [stays_open] has to say of a module: [Confined::open] is what holds here.
///
/// With [Confinement::network] it reaches programs of this PC and the devices of the local network too, by their network
/// addresses.
///
/// What the program has open already stays open and usable, whatever the limits say, and [Confined::open] does not name
/// it: files, sockets and pipes that it opened or that the app left open for it. The app closes them when it starts the
/// worker. A module gets none of them, as the relay closes them.
///
/// On Linux it also gives up the rights that a program of root has over others, for good. It then opens only what the
/// permissions of a file give to its user.
///
/// # Errors
///
/// The parent is another process by now, or a limit this system has could not be set: the caller must not go on, as some
/// limits may be set and others not.
pub fn confine_self(confinement: &Confinement, parent: u32) -> Result<Confined, ConfineError> {
    #[cfg(unix)]
    {
        let parent = limits::pid(parent).ok_or(ConfineError::ParentEnded)?;
        limits::confine(confinement, parent, limits::Next::Stays)
    }
    #[cfg(not(unix))]
    {
        // Windows limits a process from outside, as it starts: `windows::ContainedCommand`
        let _ = (confinement, parent);
        Err(ConfineError::Unsupported)
    }
}

/// The relay: reads what [start](crate::start) put after [Relay::command], confines this process and becomes the
/// module, with an empty environment and nothing open but its input, output and standard error.
///
/// On Linux a module of an app that runs as root has root's files and none of root's rights over others. So it starts
/// only where the permissions let root in, not from a folder that is closed to all but its owner.
///
/// Comes back only with an error. The app calls it first of all, before it opens a file or starts a thread.
///
/// # Errors
///
/// Arguments no host wrote, a limit that could not be set, or a program that can't be started.
pub fn relay_main(args: impl IntoIterator<Item = OsString>) -> ConfineError {
    #[cfg(unix)]
    {
        relay::run(args.into_iter())
    }
    #[cfg(not(unix))]
    {
        drop(args.into_iter());
        ConfineError::Unsupported
    }
}

/// What stays open to a program confined as `confinement` says on this system, what it asked for included: the dialog
/// that allows a module says so before anything is started.
///
/// On macOS that is every part. Windows closes files, network, signals and the end of the app, for a program started in an
/// app container. It closes the GPU to none, so it always names [OpenPart::Gpu] and [OpenPart::Memory]; Linux names them of
/// a program with the GPU.
pub fn stays_open(confinement: &Confinement) -> Vec<OpenPart> {
    open::parts(&open::Closes::here(), confinement)
}

/// Whether this system closes the person's files to a confined program, to read and to write, whatever else stays open.
///
/// Where it does not, a module reaches all the person can, and only their own word starts one. True on Linux with Landlock
/// of version 3 or newer and on Windows, never on macOS.
pub fn closes_files() -> bool {
    open::Closes::here().files()
}

/// A process that limited itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confined {
    /// What this system could not close, and what was asked for.
    pub open: Vec<OpenPart>,
}

/// Why a process could not be confined.
#[derive(Debug)]
#[non_exhaustive]
pub enum ConfineError {
    /// This system has none of the limits asked for.
    Unsupported,
    /// The arguments of the relay are not those of a host.
    Args {
        /// The first wrong one.
        arg: OsString,
    },
    /// An argument the relay needs is not there.
    MissingArg {
        /// Which: `--parent`.
        option: &'static str,
    },
    /// The app ended before the module was started, or the parent given is not the one of this process.
    ParentEnded,
    /// A limit could not be set.
    Limit {
        /// Which: "memory", "open files".
        limit: &'static str,
        /// What the system said.
        cause: io::Error,
    },
    /// The rules on files and network could not be set.
    #[cfg(target_os = "linux")]
    Landlock(landlock::RulesetError),
    /// A file or folder the program may reach can't be opened, so no rule can name it.
    #[cfg(target_os = "linux")]
    Path(landlock::PathFdError),
    /// The filter that refuses system calls could not be set.
    #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
    Calls(seccompiler::Error),
    /// What the app has open could not be kept from the module, or the system does not tell.
    Inherited(io::Error),
    /// The module's program could not be started.
    Exec {
        /// The program.
        program: PathBuf,
        /// What the system said.
        cause: io::Error,
    },
}

impl fmt::Display for ConfineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => f.write_str("this system can't confine a program"),
            Self::Args { arg } => write!(f, "unexpected argument {arg:?} for the relay of a module"),
            Self::MissingArg { option } => write!(f, "the relay of a module needs the argument {option}"),
            Self::ParentEnded => f.write_str("the app that started this module has ended"),
            Self::Limit { limit, .. } => write!(f, "the limit of {limit} can't be set"),
            #[cfg(target_os = "linux")]
            Self::Landlock(_) => f.write_str("the rules on files and network can't be set"),
            #[cfg(target_os = "linux")]
            Self::Path(_) => f.write_str("a folder the module may use can't be opened"),
            #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
            Self::Calls(_) => f.write_str("the filter of system calls can't be set"),
            Self::Inherited(_) => f.write_str("what the app has open can't be kept from the module"),
            Self::Exec { program, .. } => write!(f, "{} can't be started", path_text(program)),
        }
    }
}

impl std::error::Error for ConfineError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Unsupported | Self::Args { .. } | Self::MissingArg { .. } | Self::ParentEnded => None,
            Self::Limit { cause, .. } | Self::Inherited(cause) | Self::Exec { cause, .. } => Some(cause),
            #[cfg(target_os = "linux")]
            Self::Landlock(cause) => Some(cause),
            #[cfg(target_os = "linux")]
            Self::Path(cause) => Some(cause),
            #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
            Self::Calls(cause) => Some(cause),
        }
    }
}
