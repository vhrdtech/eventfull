//! Starting a module.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use std::{fmt, io, thread};

use eventfull_module_api::{Contract, SHAPE_MAX, ShapeOwned};
use exact_units::Bytes;
use tokio::sync::oneshot;
use wire_weaver_client::ClientConfig;
use ww_version::WireVersion;

use crate::end::{Launched, launch};
use crate::folder::PrivateFolder;
use crate::link::shown;
use crate::shape_file::{PROGRAM_MAX, open_plain, shape_file_of};
use crate::{
    AllowedModule, ConfineError, Confinement, EndReason, Ended, ModuleFile, ModuleFileError, OpenPart, Relay, Running, client_config,
    read_module, stays_open,
};

/// The name of the wait for the shape, as [EndReason::OutOfTime] gives it.
const SHAPE_CALL: &str = "shape";
/// How much later than [Starter::start_max] the client itself gives up its link, so that the limit here comes first and
/// the error says so.
const LINK_LATER: Duration = Duration::from_secs(10);
/// The client's own limit of a call, out of the way: the limit of [Running::call] counts, and a module that ended
/// closes the link.
const CLIENT_CALL_MAX: Duration = Duration::from_hours(24);

/// The variables a program needs to load at all, the only ones a module gets. Windows finds its own libraries, such as
/// those of the network, by `SystemRoot`.
#[cfg(windows)]
const VARIABLES: &[&str] = &["SystemRoot"];
/// The variables a program needs to load at all: none.
#[cfg(not(windows))]
const VARIABLES: &[&str] = &[];

/// How an app starts modules, the same for each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Starter {
    /// The app's own program as the relay that confines a module. Unused on Windows.
    pub relay: Relay,
    /// The folder in which every started module gets a folder of its own, removed after its end. It must be there, and no
    /// other person of this PC may write in it.
    pub work: PathBuf,
    /// The most memory a module gets, whatever its shape asks for.
    pub memory_max: Bytes<u64>,
    /// How long a module has from its start to its shape.
    pub start_max: Duration,
}

/// A started module that answered with the shape it was allowed with.
#[derive(Debug)]
pub struct Started<C> {
    /// The contract's client.
    pub client: C,
    /// The process, its limits and its end.
    pub running: Running,
    /// What this system leaves open to it.
    pub open: Vec<OpenPart>,
}

/// What a contract's client fails with.
pub type ClientError = Box<dyn std::error::Error + Send + Sync>;

/// Starts `module` for `contract` and connects its client.
///
/// The program and its shape file are first copied into a new folder that only the host writes in. The copy is hashed,
/// compared with what was allowed, and started: a file swapped later is never run. So a module is one program file.
/// Nothing beside it is copied or loaded, and no library can be planted there.
///
/// The program gets no environment (on Windows `SystemRoot` alone), an empty working folder, a process group (a job on
/// Windows) of its own and the [Confinement] of its shape. `connect` makes the contract's client over the config it gets
/// and asks for the shape, within [Starter::start_max]. A module that answers with another shape than its file has is
/// ended.
///
/// A thread of its own copies and starts the module and lives until its end: Linux ends a module with the thread that
/// started it. When the app itself ends without a word, the folders of its modules stay in [Starter::work] until the
/// next [clear_work](crate::clear_work).
///
/// The client's calls go through [Running::call], which has their limit: the client itself waits for a day.
///
/// macOS does not keep a module out of the folder of its own copy, so there it can change that copy while it runs. The
/// next start copies and checks the allowed file again.
///
/// On Windows the module also gets every handle of the app that is marked to be inherited, whoever made it: the
/// standard library starts a program with all of them, and has no stable way to name only some. What the standard
/// library opens is not marked, so these are mostly handles of C libraries. The app's ends of the pipes are not marked
/// either: no module holds the input of another one open.
///
/// This future dropped, the module is killed.
///
/// # Errors
///
/// Nothing is left running after any of them, as far as [Running::end] can tell.
///
/// # Panics
///
/// Outside a tokio runtime with its I/O and its time on.
pub async fn start<C, F, Fut>(module: &AllowedModule, contract: &Contract, starter: &Starter, connect: F) -> Result<Started<C>, StartError>
where
    F: FnOnce(ClientConfig) -> Fut,
    Fut: Future<Output = Result<(C, ShapeOwned), ClientError>>,
{
    // the client's setup makes a future of 20 KB, kept out of the caller's
    Box::pin(started(module, contract, starter, connect)).await
}

/// [start] itself.
async fn started<C, F, Fut>(module: &AllowedModule, contract: &Contract, starter: &Starter, connect: F) -> Result<Started<C>, StartError>
where
    F: FnOnce(ClientConfig) -> Fut,
    Fut: Future<Output = Result<(C, ShapeOwned), ClientError>>,
{
    let file = module.file();
    let (launched, open) = launched(file.clone(), *contract, starter.clone()).await?;
    let (mut running, output, input) = match Running::of(launched, contract.exit_max).await {
        Ok(connected) => connected,
        Err(cause) => return Err(StartError::Io { what: "the link", cause }),
    };
    let config = ClientConfig::new().default_timeout(CLIENT_CALL_MAX);
    let link_max = starter.start_max.saturating_add(LINK_LATER);
    let config = client_config(config, contract, &shown(&file.program), output, input, link_max);
    match running.call(SHAPE_CALL, starter.start_max, connect(config)).await {
        Ok(Ok((client, shape))) if shape == file.shape => Ok(Started { client, running, open }),
        Ok(Ok((client, _))) => {
            drop(client);
            Err(StartError::Ended(Box::new(running.finish(EndReason::OtherShape).await)))
        }
        Ok(Err(cause)) => Err(StartError::Connect { cause, ended: Box::new(running.end().await) }),
        Err(ended) => Err(StartError::Ended(ended)),
    }
}

/// The started process of `file` and what stays open to it, made on a thread of its own that lives until its end.
async fn launched(file: ModuleFile, contract: Contract, starter: Starter) -> Result<(Launched, Vec<OpenPart>), StartError> {
    let (reply, answer) = oneshot::channel();
    let watching = thread::Builder::new()
        .name("module".into())
        .spawn(move || supervise(&file, &contract, &starter, reply));
    if let Err(cause) = watching {
        return Err(StartError::Io { what: "the thread", cause });
    }
    match answer.await {
        Ok(answer) => answer,
        Err(cause) => Err(StartError::Io { what: "the process", cause: io::Error::other(cause) }),
    }
}

/// What [launched] gets back.
type Reply = oneshot::Sender<Result<(Launched, Vec<OpenPart>), StartError>>;

/// Prepares and starts the module, answers `reply`, and stays until the end of the module.
///
/// An answer nobody takes any more is dropped, and with it a started module is killed.
fn supervise(file: &ModuleFile, contract: &Contract, starter: &Starter, reply: Reply) {
    let prepared = match prepare(file, contract, starter) {
        Ok(prepared) => prepared,
        Err(error) => return drop(reply.send(Err(error))),
    };
    if reply.is_closed() {
        return;
    }
    let Prepared { command, confinement, folders } = prepared;
    let open = stays_open(&confinement);
    match launch(command, shown(&file.program), confinement.memory, folders) {
        Ok((launched, watched)) => {
            drop(reply.send(Ok((launched, open))));
            watched.run();
        }
        Err(cause) => drop(reply.send(Err(StartError::Io { what: "the process", cause }))),
    }
}

/// A module ready to be started. Its folders go when this drops.
struct Prepared {
    command: Command,
    confinement: Confinement,
    folders: PrivateFolder,
}

/// Copies the files of the allowed `file`, checks the copy and makes the command that starts it.
fn prepare(file: &ModuleFile, contract: &Contract, starter: &Starter) -> Result<Prepared, StartError> {
    let folders = PrivateFolder::make(&starter.work).map_err(|cause| StartError::Io { what: "the private folder", cause })?;
    // apart from each other: the module writes in its working folder, and never beside its program
    let (own, work) = (folders.path().join("program"), folders.path().join("work"));
    for folder in [&own, &work] {
        fs::create_dir(folder).map_err(|cause| StartError::Io { what: "the working folder", cause })?;
    }
    let program = copy_module(&file.program, &own).map_err(|cause| StartError::Io { what: "the private copy", cause })?;
    let copy = match read_module(&program) {
        Ok(copy) if copy.hash == file.hash => copy,
        Ok(_) => return Err(StartError::Changed { program: file.program.clone(), cause: None }),
        Err(cause) => return Err(StartError::Changed { program: file.program.clone(), cause: Some(Box::new(cause)) }),
    };
    check(&copy.shape, contract)?;
    let confinement = Confinement::of(&copy, work.clone(), starter.memory_max);
    let mut command = command(starter, &confinement, &program).map_err(|cause| StartError::Io { what: "the command", cause })?;
    command
        .env_clear()
        .envs(VARIABLES.iter().filter_map(|name| Some((name, std::env::var_os(name)?))))
        .current_dir(&work)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    Ok(Prepared { command, confinement, folders })
}

/// The command that starts `program` through the relay, which confines it.
#[cfg(unix)]
fn command(starter: &Starter, confinement: &Confinement, program: &Path) -> io::Result<Command> {
    // the relay starts in the module's folder, where another path would mean another file
    let mut command = Command::new(std::path::absolute(&starter.relay.program)?);
    command.arg(&starter.relay.command).args(confinement.to_relay_args(program));
    Ok(command)
}

/// The command that starts `program`. Its job confines it.
#[cfg(windows)]
#[expect(clippy::unnecessary_wraps, reason = "the relay of the other systems may have no absolute path")]
fn command(_starter: &Starter, _confinement: &Confinement, program: &Path) -> io::Result<Command> {
    Ok(Command::new(program))
}

/// Copies `program` and its shape file into `folder` under their own names. Gives the program's copy.
fn copy_module(program: &Path, folder: &Path) -> io::Result<PathBuf> {
    let name = program.file_name().map(OsString::from).ok_or_else(|| io::Error::other("the program has no name"))?;
    let copy = folder.join(name);
    copy_plain(program, &copy, PROGRAM_MAX.get())?;
    // the most a shape may have fits in any u64
    copy_plain(&shape_file_of(program), &shape_file_of(&copy), SHAPE_MAX as u64)?;
    Ok(copy)
}

/// Copies the plain file `from` of at most `max` bytes to `to`, a new file nobody can write to later.
fn copy_plain(from: &Path, to: &Path, max: u64) -> io::Result<()> {
    let source = open_plain(from)?;
    #[cfg(unix)]
    let runs = std::os::unix::fs::PermissionsExt::mode(&source.metadata()?.permissions()) & 0o111 != 0;
    let mut target = File::options().write(true).create_new(true).open(to)?;
    // one byte more tells a file that is too long
    let copied = io::copy(&mut source.take(max.saturating_add(1)), &mut target)?;
    if copied > max {
        return Err(io::Error::new(io::ErrorKind::FileTooLarge, format!("{} has more than {max} bytes", from.display())));
    }
    #[cfg(unix)]
    target.set_permissions(<fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(if runs { 0o500 } else { 0o400 }))?;
    Ok(())
}

/// Whether a module of `shape` can be started for `contract`.
fn check(shape: &ShapeOwned, contract: &Contract) -> Result<(), StartError> {
    let wires = || {
        shape
            .serves
            .iter()
            .filter(|served| served.contract.crate_id == contract.id)
            .map(|served| served.wire)
    };
    let Some(first) = wires().next() else {
        return Err(StartError::NotServed { contract: contract.id });
    };
    if !wires().any(|wire| wire.same_line(&contract.wire)) {
        return Err(StartError::WireLine { module: first, app: contract.wire });
    }
    if !contract.devices && !shape.needs.devices.is_empty() {
        return Err(StartError::Devices { contract: contract.id });
    }
    if shape.needs.gpu {
        return Err(StartError::Gpu);
    }
    Ok(())
}

/// Why a module was not started, or was ended before it could be used.
#[derive(Debug)]
#[non_exhaustive]
pub enum StartError {
    /// The program or its shape file changed since the person allowed it.
    Changed {
        /// The program.
        program: PathBuf,
        /// Why its files are no module any more. `None`: they are another one.
        cause: Option<Box<ModuleFileError>>,
    },
    /// The module does not serve the contract.
    NotServed {
        /// The contract's id.
        contract: &'static str,
    },
    /// The module serves the contract in another wire line. The older side needs an update.
    WireLine {
        /// The module's.
        module: WireVersion,
        /// The app's.
        app: WireVersion,
    },
    /// The module asks for devices, and the contract gives none.
    Devices {
        /// The contract's id.
        contract: &'static str,
    },
    /// The module asks for the GPU, which no confinement gives yet.
    Gpu,
    /// A folder, the copy of the files, the process or its link could not be made.
    Io {
        /// What: "the private copy", "the process".
        what: &'static str,
        /// What the system said.
        cause: io::Error,
    },
    /// The module could not be confined.
    Confine(ConfineError),
    /// The client got no link or no shape. `ended` has what the module wrote.
    Connect {
        /// What the client said.
        cause: ClientError,
        /// How the module ended.
        ended: Box<Ended>,
    },
    /// The module was ended before its shape came, or answered with another one.
    Ended(Box<Ended>),
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Changed { program, .. } => write!(f, "{} changed since it was allowed", program.display()),
            Self::NotServed { contract } => write!(f, "the module does not serve {contract}"),
            Self::WireLine { module, app } => {
                let older = if (module.line, module.revision) < (app.line, app.revision) {
                    "module"
                } else {
                    "app"
                };
                write!(f, "the module speaks {module} and the app {app}: update the {older}")
            }
            Self::Devices { contract } => write!(f, "the module asks for devices, which {contract} does not give"),
            Self::Gpu => f.write_str("the module asks for the GPU, which is not supported yet"),
            Self::Io { what, .. } => write!(f, "{what} of the module can't be made"),
            Self::Confine(_) => f.write_str("the module can't be confined"),
            Self::Connect { ended, .. } => write!(f, "no link to the module: {ended}"),
            Self::Ended(ended) => ended.fmt(f),
        }
    }
}

impl std::error::Error for StartError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { cause, .. } => Some(cause),
            Self::Confine(cause) => Some(cause),
            Self::Connect { cause, .. } => Some(cause.as_ref()),
            Self::Changed { cause, .. } => cause.as_deref().map(|cause| cause as _),
            Self::NotServed { .. } | Self::WireLine { .. } | Self::Devices { .. } | Self::Gpu | Self::Ended(_) => None,
        }
    }
}
