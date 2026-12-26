//! A program confined by Windows from its first instruction, for a module and for a program of the app alike.
//!
//! One `CreateProcess` gives it all there is, through the crate win-custody:
//!
//! - an app container without capabilities, which closes files, network, devices and other programs to it. It reaches
//!   what a rule names for the container, and what Windows opens to every app container: its own libraries and settings,
//!   and as a rule the folder of installed programs.
//! - a job, which limits its memory together with that of the programs it starts, and ends them all with the app.
//! - a list of three handles: its input, its output and its standard error. No other handle of the app reaches it.
//!
//! It is made suspended and runs only once Windows confirmed the container. Any step that fails ends the start with an
//! error: nothing runs without its limits.
//!
//! A restricted token is not needed: every folder a program gets is one the app may write rules for.

use std::ffi::OsString;
use std::fmt;
use std::io::{self, PipeReader, PipeWriter};
use std::os::windows::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::time::{Duration, Instant};

use win_custody::{AppContainerAccess, AppContainerProfile, Job, JobLimits, Launch, Process};

use super::Confinement;

/// What Windows shows of a container, as its name and its description.
const SHOWN: &str = "A confined program of eventfull";
/// The capabilities that open the network: the internet, and the devices of the local network.
const NETWORK: [&str; 2] = ["internetClient", "privateNetworkClientServer"];
/// The variable by which Windows finds its own libraries, such as those of the network.
const SYSTEM: &str = "SystemRoot";
/// The variables of a container's own folders. Windows sets them to its folders as it starts a program in one, and may
/// refuse to start a program that has none. The program's working folder stands in them until then.
const FOLDERS: [&str; 3] = ["LOCALAPPDATA", "TEMP", "TMP"];
/// How long the removal of a container is tried again: a program of it that was just ended may still hold its settings.
const REMOVE_MAX: Duration = Duration::from_secs(1);
/// The time between two such tries.
const REMOVE_PAUSE: Duration = Duration::from_millis(10);
/// The exit code of a program that is ended.
const ENDED: u32 = 1;

/// Who a confined program is to Windows. Windows keeps a container by its name, with a small folder of its own.
#[derive(Debug)]
pub struct Container {
    profile: AppContainerProfile,
    /// The name of one that goes when this drops.
    passing: Option<String>,
}

impl Container {
    /// A new container that goes when this drops, for one program that shares nothing with any other. With `network` it
    /// reaches the internet and the devices of the local network, but no program of this PC.
    ///
    /// `name` has 1 to 64 letters, upper and lower case alike.
    ///
    /// # Errors
    ///
    /// There is one of this name, or Windows makes none.
    pub fn passing(name: &str, network: bool) -> io::Result<Self> {
        let capabilities: &[&str] = if network { &NETWORK } else { &[] };
        let profile = AppContainerProfile::create_or_open_with_capabilities(name, SHOWN, SHOWN, capabilities)?;
        if !profile.was_created() {
            // its rules may open to this program what was opened to another
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("there is a container {name} already")));
        }
        Ok(Self { profile, passing: Some(name.to_owned()) })
    }

    /// The container `name` without the network, made where there is none, which stays. For programs that are started often
    /// from the same place: the rule on their files is written once.
    ///
    /// All programs in it are one to Windows: they reach each other, and what was opened to one is open to all.
    ///
    /// # Errors
    ///
    /// Windows makes none.
    pub fn lasting(name: &str) -> io::Result<Self> {
        let profile = AppContainerProfile::create_or_open(name, SHOWN, SHOWN)?;
        Ok(Self { profile, passing: None })
    }

    /// Removes the container `name`, if there is one.
    ///
    /// # Errors
    ///
    /// Windows still refuses after a second.
    pub(crate) fn remove(name: &str) -> io::Result<()> {
        let start = Instant::now();
        loop {
            // no call removes by name alone, so one that is not there is made first
            let removed = AppContainerProfile::create_or_open(name, SHOWN, SHOWN).and_then(AppContainerProfile::delete);
            match removed {
                Err(_) if start.elapsed() < REMOVE_MAX => std::thread::sleep(REMOVE_PAUSE),
                removed => return removed,
            }
        }
    }

    /// Opens `path` and all in it to the programs of this container. Nothing is written where that is open already.
    fn open(&self, path: &Path, access: AppContainerAccess) -> io::Result<()> {
        match self.profile.ensure_path_access(path, access) {
            Ok(_) => Ok(()),
            Err(cause) => Err(io::Error::new(cause.kind(), format!("{} can't be opened to the program: {cause}", path.display()))),
        }
    }
}

impl Drop for Container {
    fn drop(&mut self) {
        if let Some(name) = &self.passing {
            // one that stays is empty and nobody's
            drop(Self::remove(name));
        }
    }
}

/// A program to be started confined.
#[derive(Debug)]
pub struct ContainedCommand {
    container: Container,
    program: PathBuf,
    args: Vec<OsString>,
    folder: PathBuf,
    limits: JobLimits,
}

impl ContainedCommand {
    /// `program` in `container`, confined as `confinement` says, with `folder` as its working folder. Its files are opened to
    /// the container here: [Confinement::read] to read and run, [Confinement::write] to write as well.
    ///
    /// The [network](Confinement::network) is the container's. Windows closes no GPU, and [Confinement::written] is left to
    /// whoever counts the files.
    ///
    /// # Errors
    ///
    /// A path can't be opened to the container, or a device is asked for: a container gets none.
    pub fn new(container: Container, program: &Path, confinement: &Confinement, folder: &Path) -> io::Result<Self> {
        if !confinement.devices.is_empty() {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "a confined program gets no device on Windows"));
        }
        for path in &confinement.read {
            container.open(path, AppContainerAccess::ReadExecute)?;
        }
        // a working folder must be open to go into, which Windows counts as running
        for path in &confinement.write {
            container.open(path, AppContainerAccess::ReadWriteExecute)?;
        }
        let mut limits = JobLimits::new().kill_on_close(true).die_on_unhandled_exception(true);
        if let Some(memory) = confinement.memory {
            limits = limits.job_memory(usize::try_from(memory.get()).unwrap_or(usize::MAX));
        }
        Ok(Self {
            container,
            program: program.to_owned(),
            args: Vec::new(),
            folder: folder.to_owned(),
            limits,
        })
    }

    /// Adds arguments.
    #[must_use]
    pub fn args(mut self, args: impl IntoIterator<Item = impl Into<OsString>>) -> Self {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    /// Starts the program, without a window and without the app's environment, and gives the job that holds it.
    ///
    /// The three handles it gets can be inherited while the call lasts, as with the standard library. So a program without a
    /// handle list that another thread starts in that moment may get them too; one started here never gets another's.
    ///
    /// # Errors
    ///
    /// Windows refuses a step. Then nothing runs.
    pub fn spawn(self) -> io::Result<(Contained, ContainedJob)> {
        let Self { container, program, args, folder, limits } = self;
        let job = Job::create(&limits)?;
        let ((its_input, input), (output, its_output)) = (io::pipe()?, io::pipe()?);
        let (errors, its_errors) = io::pipe()?;
        let mut launch = Launch::new(&program);
        launch
            .args(&args)
            .env_clear()
            .current_dir(&folder)
            .create_no_window(true)
            .stdin(&its_input)
            .stdout(&its_output)
            .stderr(&its_errors)
            .app_container(&container.profile);
        if let Some(system) = std::env::var_os(SYSTEM) {
            launch.env(SYSTEM, system);
        }
        for name in FOLDERS {
            launch.env(name, &folder);
        }
        // dropped before it is resumed, the program is ended
        let suspended = launch.spawn_suspended_in_job(&job)?;
        if !suspended.process().is_app_container()? {
            return Err(io::Error::other("Windows started the program outside its container"));
        }
        let id = suspended.pid();
        let process = suspended.resume()?;
        let program = Contained {
            stdin: Some(input),
            stdout: Some(output),
            stderr: Some(errors),
            id,
            process,
            _container: container,
        };
        Ok((program, ContainedJob(job)))
    }
}

/// A confined program that was started, as [std::process::Child] is one that is not. Its container goes with it.
pub struct Contained {
    /// The end of its input.
    pub stdin: Option<PipeWriter>,
    /// The end of its output.
    pub stdout: Option<PipeReader>,
    /// The end of its standard error.
    pub stderr: Option<PipeReader>,
    id: u32,
    process: Process,
    _container: Container,
}

impl fmt::Debug for Contained {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Contained").field("id", &self.id).finish_non_exhaustive()
    }
}

impl Contained {
    /// Its process id.
    pub fn id(&self) -> u32 {
        self.id
    }

    /// Waits for its end.
    ///
    /// # Errors
    ///
    /// Windows does not tell.
    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        // held open, its input would keep a program that reads it to the end
        drop(self.stdin.take());
        self.process.wait(None)?;
        self.try_wait()?.ok_or_else(|| io::Error::other("the program ended without an exit code"))
    }

    /// How it ended. `None`: it runs.
    ///
    /// # Errors
    ///
    /// Windows does not tell.
    pub fn try_wait(&self) -> io::Result<Option<ExitStatus>> {
        Ok(self.process.exit_code()?.map(ExitStatus::from_raw))
    }

    /// Ends it, and not the programs it started: [ContainedJob] does.
    ///
    /// # Errors
    ///
    /// Windows refuses, as for one that ended.
    pub fn kill(&mut self) -> io::Result<()> {
        self.process.terminate(ENDED)
    }
}

/// The job of a confined program. Dropped, it ends the program and all it started, also when the app ends without a word.
#[derive(Debug)]
pub struct ContainedJob(#[expect(dead_code, reason = "held for its end")] Job);

#[cfg(test)]
mod tests {
    use super::*;

    /// A name no other test and no other run has.
    fn name(of: &str) -> String {
        format!("eventfull-test-{}-{of}", std::process::id())
    }

    #[test]
    fn a_passing_container_is_new_and_goes() {
        let name = name("passing");
        let container = Container::passing(&name, false).expect("a new one");
        let taken = Container::passing(&name, false).expect_err("it is there already");
        assert_eq!(taken.kind(), io::ErrorKind::AlreadyExists);
        drop(container);
        // and the refused one took nothing with it
        drop(Container::passing(&name, false).expect("it is gone"));
    }

    #[test]
    fn a_lasting_container_stays_until_it_is_removed() {
        let name = name("lasting");
        drop(Container::lasting(&name).expect("a container"));
        Container::passing(&name, false).expect_err("it stays");
        Container::remove(&name).expect("removed");
        drop(Container::passing(&name, true).expect("it is gone"));
        Container::remove(&name).expect("none is no error");
    }

    #[test]
    fn a_device_is_refused_before_anything_is_started() {
        let work = tempfile::tempdir().expect("a folder");
        let container = Container::passing(&name("device"), false).expect("a new one");
        let confinement = Confinement {
            memory: None,
            read: Vec::new(),
            write: Vec::new(),
            written: None,
            network: false,
            gpu: false,
            devices: vec!["COM3".into()],
        };
        let refused = ContainedCommand::new(container, Path::new("none.exe"), &confinement, work.path()).expect_err("a device");
        assert_eq!(refused.kind(), io::ErrorKind::Unsupported);
    }
}
