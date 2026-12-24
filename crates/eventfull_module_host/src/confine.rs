//! What a module may reach: memory, files, network.
//!
//! On Linux and macOS the app starts its own program again as a relay. The relay limits itself, then becomes the module
//! by `exec`: no `unsafe` and no window in which the module runs free. On Windows the job object limits it a moment
//! after its start.

use std::ffi::OsString;
use std::path::PathBuf;
use std::{fmt, io};

use exact_units::Bytes;

use crate::ModuleFile;

/// What a program may reach. A function of its own, so a program that is no module, such as a worker of the app, is
/// confined the same way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confinement {
    /// The most memory it may have. `None`: as much as the system gives.
    pub memory: Option<Bytes<u64>>,
    /// Files and folders it may read and run, besides the system's libraries.
    pub read: Vec<PathBuf>,
    /// Folders it may write in, such as its own working folder.
    pub write: Vec<PathBuf>,
    /// Whether it may use the network.
    pub network: bool,
    /// Whether it may open devices.
    pub devices: bool,
}

impl Confinement {
    /// The confinement of a module: it reads its own folder, writes in `work` only, and has the memory its shape
    /// asks for, at most `memory_max`. A shape that names no memory gets `memory_max`.
    pub fn of(module: &ModuleFile, work: PathBuf, memory_max: Bytes<u64>) -> Self {
        let needs = &module.shape.needs;
        let memory = needs.memory.map_or(memory_max, |asked| asked.min(memory_max));
        Self {
            memory: Some(memory),
            read: module.program.parent().map(PathBuf::from).into_iter().collect(),
            write: vec![work],
            network: needs.network,
            devices: !needs.devices.is_empty(),
        }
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
/// # Errors
///
/// A limit this system has and could not set: the caller must not go on.
pub fn confine_self(confinement: &Confinement) -> Result<Confined, ConfineError> {
    // TODO(MOD-5): rustix's limits, Landlock on Linux
    let _ = confinement;
    Err(ConfineError::Unsupported)
}

/// The relay: reads what [start](crate::start) put after [Relay::command], confines this process and becomes the
/// module.
///
/// Comes back only with an error. The app calls it first of all, before it opens a file or starts a thread.
///
/// # Errors
///
/// Arguments no host wrote, a limit that could not be set, or a program that can't be started.
pub fn relay_main(args: impl IntoIterator<Item = OsString>) -> ConfineError {
    // TODO(MOD-5): the confinement and the program from args, confine_self, exec
    drop(args.into_iter());
    ConfineError::Unsupported
}

/// What stays open to a program confined as `confinement` says on this system: the dialog that allows a module says
/// so before anything is started.
pub fn stays_open(confinement: &Confinement) -> Vec<OpenPart> {
    // TODO(MOD-5): asks the kernel for its Landlock version
    let _ = confinement;
    vec![
        OpenPart::ReadFiles,
        OpenPart::WriteFiles,
        OpenPart::Tcp,
        OpenPart::Udp,
        OpenPart::Memory,
    ]
}

/// A process that limited itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confined {
    /// What this system could not close.
    pub open: Vec<OpenPart>,
}

/// Something a confined program can still reach, with the person's own rights.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum OpenPart {
    /// Reading the person's files.
    ReadFiles,
    /// Writing the person's files.
    WriteFiles,
    /// TCP connections.
    Tcp,
    /// UDP packets.
    Udp,
    /// Sockets of other programs of this PC, named without a file.
    LocalSockets,
    /// Memory without a limit.
    Memory,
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
            Self::Limit { limit, .. } => write!(f, "the limit of {limit} can't be set"),
            #[cfg(target_os = "linux")]
            Self::Landlock(_) => f.write_str("the rules on files and network can't be set"),
            Self::Exec { program, .. } => write!(f, "{} can't be started", program.display()),
        }
    }
}

impl std::error::Error for ConfineError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Unsupported | Self::Args { .. } => None,
            Self::Limit { cause, .. } | Self::Exec { cause, .. } => Some(cause),
            #[cfg(target_os = "linux")]
            Self::Landlock(cause) => Some(cause),
        }
    }
}
