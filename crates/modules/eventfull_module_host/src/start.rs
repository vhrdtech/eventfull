//! Starting a module.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use std::{fmt, io, thread};

use eventfull_module_api::{Contract, GrantedOwned, Module, PermissionKindOwned, SHAPE_MAX, ShapeOwned, Unfit};
use exact_units::Bytes;
use tokio::sync::oneshot;
use wire_weaver::CallContext;
use wire_weaver_client::ClientConfig;

use crate::confine::closes_files;
use crate::end::{FAR, Launched, Limits, launch};
use crate::folder::PrivateFolder;
use crate::layers::shown as one_line;
use crate::link::{ModuleInput, ModuleOutput, shown};
use crate::shape_file::{PROGRAM_MAX, open_plain, shape_file_of};
use crate::{
    AllowList, Confinement, EndReason, Ended, Grants, ModuleFile, ModuleFileError, OpenPart, Relay, Running, Standing, client_config,
    path_text, read_module, stays_open,
};
#[cfg(windows)]
use crate::{ContainedCommand as Command, Container};

/// The name of the wait for the shape, as [EndReason::OutOfTime] gives it.
const SHAPE_CALL: &str = "shape";
/// The name of the wait until the module took what it was granted.
const GRANTED_CALL: &str = "granted";
/// How much later than [Starter::start_max] the client itself gives up its link, so that the limit here comes first and
/// the error says so.
const LINK_LATER: Duration = Duration::from_secs(10);
/// The client's own limit of a call, out of the way: the limits of [Running::call] and [Running::long_call] count, and a
/// long call that reports may take days. A module that ended closes the link.
const CLIENT_CALL_MAX: Duration = FAR;

/// How an app starts modules, the same for each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Starter {
    /// The app's own program as the relay that confines a module. Unused on Windows.
    pub relay: Relay,
    /// The folder in which every started module gets a folder of its own, removed after its end. It must be there, and no
    /// other person of this PC may write in it.
    pub work: PathBuf,
    /// The memory a module gets without asking the person.
    pub memory_default: Bytes<u64>,
    /// The most memory a module gets, whatever the person granted. A module that can't work with so little is not started.
    pub memory_max: Bytes<u64>,
    /// How long a module has from the start of its process until it said its shape and took what it was granted.
    /// [START_MAX](Self::START_MAX) suits a PC under full load.
    ///
    /// The copy of the program before that has a limit of size, 1 GiB, and none of time: it takes as long as the disk
    /// needs. Drop the future of [start] to give up earlier: the copy then ends on its own thread, and nothing is started.
    pub start_max: Duration,
}

impl Starter {
    /// The [start_max](Self::start_max) to take where nothing asks for another. The system may check a new program for
    /// many seconds before it runs, and a PC under full load is slow by itself.
    pub const START_MAX: Duration = Duration::from_secs(30);

    /// The memory a module with `grants` gets.
    fn memory(&self, grants: &Grants) -> Bytes<u64> {
        grants
            .memory
            .map_or(self.memory_default, |granted| granted.max(self.memory_default))
            .min(self.memory_max)
    }

    /// `grants` as far as this app gives them: no more memory than [Self::memory_max].
    fn cut(&self, grants: Grants) -> Grants {
        Grants {
            memory: grants.memory.map(|granted| granted.min(self.memory_max)),
            ..grants
        }
    }
}

/// A module that may be started now. Made only by [start], and never given to the app: what the person takes back would
/// stay in a kept one.
#[derive(Debug, Clone)]
struct Allowed {
    /// The files as they were when allowed.
    file: ModuleFile,
    /// What it gets: what the person granted, cut to what the app gives.
    grants: Grants,
}

impl Allowed {
    /// `file` as it stands in `list` at this moment.
    fn of(list: &AllowList, file: &ModuleFile, starter: &Starter) -> Result<Self, StartError> {
        let grants = match list.standing(file) {
            Standing::Allowed(grants) => starter.cut(grants),
            standing => return Err(StartError::NotAllowed(Box::new(standing))),
        };
        let missing = grants.missing(&file.shape);
        if !missing.is_empty() {
            return Err(StartError::TooLittle { missing });
        }
        Ok(Self { file: file.clone(), grants })
    }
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
    /// What it was told that the person granted. None for a process of the [app's own](crate::over), which nobody was asked for.
    pub granted: Option<Vec<PermissionKindOwned>>,
}

/// The client of a contract, as the app has it generated. The host makes the calls every module answers through it.
pub trait ModuleClient {
    /// The module level of the contract, as its local trait gives it.
    type Level<'a>: Module
    where
        Self: 'a;

    /// The module level.
    fn level(&self) -> Self::Level<'_>;
}

/// What a contract's client fails with.
pub type ClientError = Box<dyn std::error::Error + Send + Sync>;

/// Starts the module of `file` for `contract` and connects its client, if `list` allows it.
///
/// The list is asked when this is called, not when the future is first polled, so what the person took back before the call
/// counts. The future borrows nothing: an app may keep its list behind a lock and let go of it before it waits.
///
/// Where this system can't close the person's files, only [Grants::unprotected] starts it. Without that it is refused before
/// anything is copied.
///
/// The program and its shape file are first copied into a new folder that only the host writes in. The copy is hashed,
/// compared with what was allowed, and started: a file swapped later is never run. So a module is one program file.
/// Nothing beside it is copied or loaded, and no library can be planted there.
///
/// The program gets no environment (on Windows `SystemRoot` and the folders of its container alone), an empty working
/// folder, a process group (a job on Windows) of its own and the [Confinement] of its grants. `connect` makes the contract's client over the config it gets.
/// Then the module is asked for its shape and told what the person granted, all within [Starter::start_max]. A module that
/// answers with another shape than its file has is ended.
///
/// A thread of its own copies and starts the module and lives until its end: Linux ends a module with the thread that
/// started it. When the app itself ends without a word, the folders of its modules stay in [Starter::work] until the
/// next [clear_work](crate::clear_work).
///
/// While it runs, its files are counted about ten times a second. A module whose files take more than
/// [Grants::temporary_files], or can't be counted, is ended, whether a call waits or not. Where the system keeps it from
/// writing anything at all, nothing is counted.
///
/// The client's calls go through [Running::call] or [Running::long_call], which have their limits: the client itself waits as
/// good as for ever.
///
/// macOS does not keep a module out of the folder of its own copy, so there it can change that copy while it runs. The
/// next start copies and checks the allowed file again.
///
/// On Windows the module runs in an app container of its own and in its job from its first instruction, and gets no handle
/// of the app but the ends of its three pipes. Where Windows refuses any of that, nothing is started. An app that ended
/// without a word leaves the container too: [clear_work](crate::clear_work) removes it with the folder.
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
pub fn start<C, F, Fut>(
    list: &AllowList,
    file: &ModuleFile,
    contract: &Contract,
    starter: &Starter,
    connect: F,
) -> impl Future<Output = Result<Started<C>, StartError>> + use<C, F, Fut>
where
    F: FnOnce(ClientConfig) -> Fut,
    Fut: Future<Output = Result<C, ClientError>>,
    C: ModuleClient,
{
    let allowed = Allowed::of(list, file, starter);
    let (contract, starter) = (*contract, starter.clone());
    // the client's setup makes a future of 20 KB, kept out of the caller's
    Box::pin(async move { started(allowed?, contract, starter, connect).await })
}

/// [start] itself.
async fn started<C, F, Fut>(module: Allowed, contract: Contract, starter: Starter, connect: F) -> Result<Started<C>, StartError>
where
    F: FnOnce(ClientConfig) -> Fut,
    Fut: Future<Output = Result<C, ClientError>>,
    C: ModuleClient,
{
    let start_max = starter.start_max;
    let (launched, open) = launched(module.clone(), contract, starter).await?;
    let Allowed { file, grants } = module;
    let begun = launched.started;
    let granted = grants.given(&file.shape);
    let (running, output, input) = match Running::of(launched, contract.exit_max).await {
        Ok(connected) => connected,
        Err(cause) => return Err(StartError::Io { what: "the link", cause }),
    };
    let expected = Expected {
        link: ClientConfig::new(),
        name: &shown(&file.program),
        shape: &file.shape,
        other: EndReason::OtherShape,
        permissions: granted.clone(),
        begun,
        start_max,
    };
    let (client, running) = greet(running, output, input, &contract, expected, connect).await?;
    Ok(Started { client, running, open, granted: Some(granted) })
}

/// What a process must say about itself, and what it is told.
pub(crate) struct Expected<'a> {
    /// What the client asks of it when the link opens.
    pub(crate) link: ClientConfig,
    /// Its name in errors.
    pub(crate) name: &'a str,
    pub(crate) shape: &'a ShapeOwned,
    /// Why it is ended when it says another shape.
    pub(crate) other: EndReason,
    /// What it was granted.
    pub(crate) permissions: Vec<PermissionKindOwned>,
    /// When it was started.
    pub(crate) begun: Instant,
    /// How long it has from then until it took what it was granted.
    pub(crate) start_max: Duration,
}

/// Connects the client of `contract` over `output` and `input`, asks the process for its shape and tells it what it was granted.
/// After an error the process is gone.
pub(crate) async fn greet<C, F, Fut>(
    running: Running,
    output: ModuleOutput,
    input: ModuleInput,
    contract: &Contract,
    expected: Expected<'_>,
    connect: F,
) -> Result<(C, Running), StartError>
where
    F: FnOnce(ClientConfig) -> Fut,
    Fut: Future<Output = Result<C, ClientError>>,
    C: ModuleClient,
{
    let Expected { link, name, shape, other, permissions, begun, start_max } = expected;
    let config = link.default_timeout(CLIENT_CALL_MAX);
    let config = client_config(config, contract, name, output, input, start_max.saturating_add(LINK_LATER));
    let first = Greeting { running: &running, begun, start_max };
    let (client, said) = match first.wait(SHAPE_CALL, connected(connect(config))).await {
        Ok(Ok(connected)) => connected,
        Ok(Err(cause)) => {
            return Err(StartError::Connect {
                cause: LinkError::of(cause.as_ref()),
                ended: Box::new(running.end().await),
            });
        }
        Err(ended) => return Err(StartError::Ended(ended)),
    };
    if said != *shape {
        drop(client);
        return Err(StartError::Ended(Box::new(running.finish(other).await)));
    }
    let told = async {
        client.level().granted(&CallContext::local(), GrantedOwned { permissions }).await?;
        Ok::<_, ClientError>(())
    };
    match first.wait(GRANTED_CALL, told).await {
        Ok(Ok(())) => Ok((client, running)),
        Ok(Err(cause)) => {
            drop(client);
            Err(StartError::Connect {
                cause: LinkError::of(cause.as_ref()),
                ended: Box::new(running.end().await),
            })
        }
        Err(ended) => Err(StartError::Ended(ended)),
    }
}

/// The first calls of a module, which share one limit.
struct Greeting<'a> {
    running: &'a Running,
    /// When its process was started.
    begun: Instant,
    start_max: Duration,
}

impl Greeting<'_> {
    /// Waits for `call`, named `name`, in what is left of the limit. When the client lets go of the link, its error is the
    /// reason to tell, so this is not [Running::call].
    async fn wait<T>(
        &self,
        name: &'static str,
        call: impl Future<Output = Result<T, ClientError>>,
    ) -> Result<Result<T, ClientError>, Box<Ended>> {
        let left = self.start_max.saturating_sub(self.begun.elapsed());
        let late = EndReason::OutOfTime { call: name, limit: self.start_max };
        self.running.race(async { tokio::time::timeout(left, call).await.ok() }, late).await
    }
}

/// The client once it is connected, and the shape its module says.
async fn connected<C: ModuleClient>(connecting: impl Future<Output = Result<C, ClientError>>) -> Result<(C, ShapeOwned), ClientError> {
    let client = connecting.await?;
    let shape = client.level().shape(&CallContext::local()).await?;
    Ok((client, shape))
}

/// The started process of `module` and what stays open to it, made on a thread of its own that lives until its end.
async fn launched(module: Allowed, contract: Contract, starter: Starter) -> Result<(Launched, Vec<OpenPart>), StartError> {
    let (reply, answer) = oneshot::channel();
    let watching = thread::Builder::new()
        .name("module".into())
        .spawn(move || supervise(&module, &contract, &starter, reply));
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
fn supervise(module: &Allowed, contract: &Contract, starter: &Starter, reply: Reply) {
    let prepared = match prepare(module, contract, starter) {
        Ok(prepared) => prepared,
        Err(error) => return drop(reply.send(Err(error))),
    };
    if reply.is_closed() {
        return;
    }
    let Prepared { command, confinement, work, folders } = prepared;
    let open = stays_open(&confinement);
    let limits = Limits {
        #[cfg(target_os = "macos")]
        memory: confinement.memory,
        files: module.grants.temporary_files.unwrap_or(Bytes::new(0)),
        work,
        files_closed: closes_files(),
    };
    match launch(command, shown(&module.file.program), limits, folders) {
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
    /// Its working folder, inside `folders`.
    work: PathBuf,
    folders: PrivateFolder,
}

/// Copies the files of the allowed `module`, checks the copy and makes the command that starts it.
fn prepare(module: &Allowed, contract: &Contract, starter: &Starter) -> Result<Prepared, StartError> {
    let Allowed { file, grants } = module;
    if !grants.unprotected && !closes_files() {
        let open = stays_open(&Confinement::of(file, grants, starter.work.clone(), starter.memory(grants)));
        return Err(StartError::Unprotected { open });
    }
    let folders = PrivateFolder::make(&starter.work).map_err(|cause| StartError::Io { what: "the private folder", cause })?;
    // apart from each other: the module writes in its working folder, and never beside its program
    let (own, work) = (folders.path().join("program"), work_of(&folders));
    for folder in [&own, &work] {
        fs::create_dir(folder).map_err(|cause| StartError::Io { what: "the working folder", cause })?;
    }
    let program = copy_module(&file.program, &own).map_err(|cause| StartError::Io { what: "the private copy", cause })?;
    let copy = match read_module(&program) {
        Ok(copy) if copy.hash == file.hash => copy,
        Ok(_) => return Err(StartError::Changed { program: file.program.clone(), cause: None }),
        Err(cause) => return Err(StartError::Changed { program: file.program.clone(), cause: Some(Box::new(cause)) }),
    };
    contract.check(&copy.shape).map_err(StartError::Unfit)?;
    let confinement = Confinement::of(&copy, grants, work.clone(), starter.memory(grants));
    let command = command(starter, &confinement, &program, &folders).map_err(|cause| StartError::Io { what: "the command", cause })?;
    Ok(Prepared { command, confinement, work, folders })
}

/// The command that starts `program` through the relay, which confines it, in the working folder of `folders`.
#[cfg(unix)]
fn command(starter: &Starter, confinement: &Confinement, program: &Path, folders: &PrivateFolder) -> io::Result<Command> {
    // the relay starts in the module's folder, where another path would mean another file
    let mut command = Command::new(std::path::absolute(&starter.relay.program)?);
    command
        .arg(&starter.relay.command)
        .args(confinement.to_relay_args(program))
        .env_clear()
        .current_dir(work_of(folders))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    Ok(command)
}

/// The command that starts `program` in a container of its own, in the working folder of `folders`.
#[cfg(windows)]
fn command(_starter: &Starter, confinement: &Confinement, program: &Path, folders: &PrivateFolder) -> io::Result<Command> {
    let container = Container::passing(&folders.container(), confinement.network)?;
    Command::new(container, program, confinement, &work_of(folders))
}

/// The working folder of a module, inside its private `folders`.
fn work_of(folders: &PrivateFolder) -> PathBuf {
    folders.path().join("work")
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
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            format!("{} has more than {max} bytes", path_text(from)),
        ));
    }
    #[cfg(unix)]
    target.set_permissions(<fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(if runs { 0o500 } else { 0o400 }))?;
    Ok(())
}

/// What a client failed with, as text to show: one line, cut, without the characters that mislead.
///
/// The error itself is not kept, for it may hold words of the module as they came.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkError {
    text: String,
}

/// The most characters of a [LinkError].
const LINK_ERROR_MAX: usize = 500;

impl LinkError {
    /// The texts of `error` and of what caused it.
    pub(crate) fn of(error: &(dyn std::error::Error + 'static)) -> Self {
        let causes = std::iter::successors(Some(error), |error| error.source()).take(LINK_CAUSES_MAX);
        let text = causes.map(ToString::to_string).collect::<Vec<_>>().join(": ");
        Self { text: one_line(&text, LINK_ERROR_MAX) }
    }
}

/// The most causes a [LinkError] tells.
const LINK_CAUSES_MAX: usize = 8;

impl fmt::Display for LinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for LinkError {}

/// Why a module was not started, or was ended before it could be used.
#[derive(Debug)]
#[non_exhaustive]
pub enum StartError {
    /// The person does not allow these files to run now. Nothing was copied.
    NotAllowed(
        /// How they stand instead. Never [Standing::Allowed].
        Box<Standing>,
    ),
    /// The app gives less than the module can't work without: [Starter::memory_max] is below what the person granted.
    /// Nothing was copied.
    TooLittle {
        /// What it can't work without and would not get.
        missing: Vec<PermissionKindOwned>,
    },
    /// The program or its shape file changed since the person allowed it.
    Changed {
        /// The program.
        program: PathBuf,
        /// Why its files are no module any more. `None`: they are another one.
        cause: Option<Box<ModuleFileError>>,
    },
    /// No host starts such a module for the contract.
    Unfit(Unfit),
    /// This system can't keep it out of the person's files, and its grants have no [Grants::unprotected].
    Unprotected {
        /// All that stays open to it.
        open: Vec<OpenPart>,
    },
    /// A folder, the copy of the files, the process or its link could not be made.
    Io {
        /// What: "the private copy", "the process".
        what: &'static str,
        /// What the system said.
        cause: io::Error,
    },
    /// The client got no link or no shape, or the module refused what it was granted. `ended` has what the module wrote. So
    /// does a relay that could not confine the module: it writes why and ends, which is told here or as [Self::Ended].
    Connect {
        /// What the client said.
        cause: LinkError,
        /// How the module ended.
        ended: Box<Ended>,
    },
    /// The module was ended before its shape came or before it took what it was granted, or answered with another shape.
    Ended(Box<Ended>),
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAllowed(standing) => f.write_str(match **standing {
                Standing::Changed { .. } => "the module is not allowed with these files",
                Standing::Lacking { .. } => "the module can't work without a permission it does not have",
                Standing::New | Standing::Overlapping { .. } | Standing::Allowed(_) => "the module is not allowed",
            }),
            Self::TooLittle { .. } => f.write_str("the module needs more memory than this app gives to one"),
            Self::Changed { program, .. } => write!(f, "{} changed since it was allowed", path_text(program)),
            Self::Unfit(unfit) => unfit.fmt(f),
            Self::Unprotected { .. } => {
                f.write_str("this system can't keep the module out of your files, and you did not allow it to run so")
            }
            Self::Io { what, .. } => write!(f, "{what} of the module can't be made"),
            Self::Connect { ended, .. } => write!(f, "no link to the module: {ended}"),
            Self::Ended(ended) => ended.fmt(f),
        }
    }
}

impl std::error::Error for StartError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { cause, .. } => Some(cause),
            Self::Connect { cause, .. } => Some(cause),
            Self::Changed { cause, .. } => cause.as_deref().map(|cause| cause as _),
            // their own text is the message already
            Self::NotAllowed(_) | Self::TooLittle { .. } | Self::Unfit(_) | Self::Unprotected { .. } | Self::Ended(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A long call that reports has no limit of its own, so the client must not bring one.
    #[test]
    fn the_client_never_gives_up_a_call_first() {
        const YEAR: Duration = Duration::from_hours(24 * 365);
        assert!(CLIENT_CALL_MAX > YEAR);
        // the client adds its limit to its clock, and keeps the number of the call for a while after that
        let late = Instant::now().checked_add(CLIENT_CALL_MAX);
        assert!(late.and_then(|late| late.checked_add(YEAR)).is_some());
    }
}
