//! Export modules as programs, started as an app starts them: what they write, and what happens to one that never answers.
#![expect(clippy::unwrap_used, reason = "a helper of a test fails the test")]
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod faulty;
mod program;

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use eventfull_export_client::ExportProgram;
use eventfull_module_host::{AllowList, AllowedModule, Grants, PersonsAct, Relay, Standing, Starter, read_module};
use exact_units::Bytes;
use tempfile::TempDir;
use tokio::runtime::Runtime;

/// The honest module's program.
const TRIAL: &str = env!("CARGO_BIN_EXE_export_trial");
/// The program whose formats never answer or panic.
const FAULTY: &str = env!("CARGO_BIN_EXE_export_faulty");
/// The app's own program as a relay, with the command `relay`.
const RELAY: &str = env!("CARGO_BIN_EXE_export_relay");

/// A started program and all it needs. The program goes first, the runtime last.
struct Bench {
    program: ExportProgram,
    _folders: [TempDir; 2],
    runtime: Runtime,
}

impl Bench {
    /// `program` installed, its shape file written by itself, allowed and started.
    fn new(program: &str) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        let (modules, work) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let installed = modules.path().join(Path::new(program).file_name().unwrap());
        std::fs::copy(program, &installed).unwrap();
        assert!(Command::new(&installed).arg("--shape").status().unwrap().success());
        let starter = Starter {
            relay: Relay { program: RELAY.into(), command: "relay".into() },
            work: work.path().to_owned(),
            memory_default: Bytes::new(1 << 30),
            memory_max: Bytes::new(1 << 30),
            start_max: Starter::START_MAX,
        };
        let program = runtime.block_on(ExportProgram::start(&allowed(&installed), &starter)).unwrap();
        Self { program, _folders: [modules, work], runtime }
    }

    /// With `answer_max` as the limit of each call.
    fn with_answer_max(self, answer_max: Duration) -> Self {
        let program = self.program.with_answer_max(answer_max);
        Self { program, ..self }
    }
}

/// `program` as the person allows it, also where this system protects nothing.
fn allowed(program: &Path) -> AllowedModule {
    let file = read_module(program).unwrap();
    let mut list = AllowList::default();
    let grants = Grants { unprotected: true, ..Grants::default() };
    list.allow(&PersonsAct::by_the_person(), &file, grants).unwrap();
    match list.standing(&file) {
        Standing::Allowed(module) => *module,
        other => panic!("just allowed, and yet {other:?}"),
    }
}
