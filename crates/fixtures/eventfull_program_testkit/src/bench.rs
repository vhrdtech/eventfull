//! A program started as an app starts it.

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, ExitCode};

use eventfull_module_api::{SHAPE_FILE_SUFFIX, ShapeOwned};
use eventfull_module_host::{AllowList, Ended, Grants, ModuleFile, PersonsAct, Relay, StartError, Starter, read_module, relay_main};
use exact_units::Bytes;
use tempfile::TempDir;
use tokio::runtime::Runtime;
use wire_weaver::shrink_wrap::prelude::*;

/// The hidden subcommand of a relay.
const COMMAND: &str = "relay";

/// A program installed as an app has it, with its shape file and what the person allowed. Nothing is started.
pub struct Installed {
    /// The person's list, with the program allowed in it.
    pub list: AllowList,
    /// The program and what its shape file says.
    pub file: ModuleFile,
    /// How it is started.
    pub starter: Starter,
    folders: [TempDir; 2],
}

impl Installed {
    /// `program` copied into a folder of its own, its shape file written by itself, and allowed, also where this system protects
    /// nothing. `relay` is a program whose `main` is [relay].
    ///
    /// # Panics
    ///
    /// When it does not run or its shape file is refused.
    pub fn new(program: &str, relay: &str) -> Self {
        let folder = || tempfile::tempdir().expect("a temporary folder");
        let (modules, work) = (folder(), folder());
        let installed = modules.path().join(Path::new(program).file_name().expect("a program has a name"));
        std::fs::copy(program, &installed).expect("a copy of the program");
        let written = Command::new(&installed).arg("--shape").status().expect("the program runs");
        assert!(written.success(), "--shape: {written}");
        let starter = Starter {
            relay: Relay { program: relay.into(), command: COMMAND.into() },
            work: work.path().to_owned(),
            memory_default: Bytes::new(1 << 30),
            memory_max: Bytes::new(1 << 30),
            start_max: Starter::START_MAX,
        };
        let (list, file) = allowed(&installed);
        Self { list, file, starter, folders: [modules, work] }
    }

    /// The same program with `shape` in its shape file, and allowed with it: a module whose file says something else than it does.
    ///
    /// # Panics
    ///
    /// When no app takes such a shape file.
    #[must_use]
    pub fn with_shape(self, shape: &ShapeOwned) -> Self {
        let mut file = self.file.program.clone().into_os_string();
        file.push(SHAPE_FILE_SUFFIX);
        let bytes = shape.to_ww_bytes_owned().expect("the shape as bytes");
        std::fs::write(file, bytes).expect("the shape file");
        let (list, file) = allowed(&self.file.program);
        Self { list, file, ..self }
    }
}

/// The runtime a program's link runs on.
///
/// # Panics
///
/// When the system gives no thread.
pub fn runtime() -> Runtime {
    let threads = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build();
    threads.expect("a runtime")
}

/// A started program `P` and all it needs. The program goes first, the runtime last.
pub struct Bench<P> {
    /// The started program.
    pub program: P,
    folders: [TempDir; 2],
    runtime: Runtime,
}

impl<P> Bench<P> {
    /// `program` [installed](Installed::new) and started by `start`, such as the `start` of an `ExportProgram`. `relay` is a program
    /// whose `main` is [relay].
    ///
    /// # Panics
    ///
    /// When it does not start.
    pub fn new<F: Future<Output = Result<P, StartError>>>(
        program: &str,
        relay: &str,
        start: impl FnOnce(&AllowList, &ModuleFile, &Starter) -> F,
    ) -> Self {
        let runtime = runtime();
        let Installed { list, file, starter, folders } = Installed::new(program, relay);
        let started = runtime.block_on(async { start(&list, &file, &starter).await });
        let program = started.unwrap_or_else(|e| panic!("the program does not start: {e}"));
        Self { program, folders, runtime }
    }

    /// The same with the program changed by `change`, such as another limit of a call.
    #[must_use]
    pub fn map(self, change: impl FnOnce(P) -> P) -> Self {
        Self { program: change(self.program), ..self }
    }

    /// Lets `work` use the program, on the runtime that serves its link.
    pub fn run<T>(&self, work: impl AsyncFnOnce(&P) -> T) -> T {
        self.runtime.block_on(work(&self.program))
    }

    /// Ends the program by `end`, and says how it ended.
    pub fn end<F: Future<Output = Ended>>(self, end: impl FnOnce(P) -> F) -> Ended {
        let Self { program, folders, runtime } = self;
        let ended = runtime.block_on(end(program));
        drop(folders);
        ended
    }
}

/// `program` and the list of the person who allows it, also where this system protects nothing.
fn allowed(program: &Path) -> (AllowList, ModuleFile) {
    let file = read_module(program).unwrap_or_else(|e| panic!("the shape file: {e}"));
    let mut list = AllowList::default();
    let grants = Grants { unprotected: true, ..Grants::default() };
    list.allow(PersonsAct::by_the_person(), &file, grants).expect("the person may allow it");
    (list, file)
}

/// The `main` of the tests' app as a relay: `PROGRAM relay ARGS` confines itself and becomes a module.
pub fn relay() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|command| command != COMMAND) {
        return ExitCode::FAILURE;
    }
    let error = relay_main(args);
    let mut said = error.to_string();
    let mut cause = std::error::Error::source(&error);
    while let Some(error) = cause {
        said.push_str(": ");
        said.push_str(&error.to_string());
        cause = error.source();
    }
    // nobody listens: the exit code still says it
    drop(writeln!(std::io::stderr(), "{said}"));
    ExitCode::FAILURE
}
