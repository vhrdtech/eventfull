//! The test every module passes that is a program of its own.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use eventfull_export_client::{ExportClient, link};
use eventfull_export_module::api::{CONTRACT, ExportModule as _};
use eventfull_export_module::module_api::Module;
use eventfull_module_host::{client_config, read_module};
use tokio::process::Child;
use wire_weaver::CallContext;
use wire_weaver_client::WwClient as _;

use crate::check_module;

/// Longer than any call takes on a busy PC: only a hang reaches it.
const HANG_MAX: Duration = Duration::from_secs(60);

/// Checks that the module `program` keeps the contract: it writes a shape file an app accepts, says the same when it runs, passes
/// [check_module] over its standard input and output, and ends when its input closes.
///
/// Give the program by `Path::new(env!("CARGO_BIN_EXE_my_module"))`. It runs from a copy and without the confinement an app
/// gives it.
///
/// # Panics
///
/// When the module does otherwise, with what it did.
pub fn check_program(program: &Path) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let copy = folder.path().join(program.file_name().expect("a program has a name"));
    std::fs::copy(program, &copy).expect("a copy of the program");
    let written = Command::new(&copy).arg("--shape").status().expect("the program runs");
    assert!(written.success(), "--shape: {written}");
    let file = read_module(&copy).unwrap_or_else(|e| panic!("the shape file: {e}"));
    CONTRACT.check(&file.shape).unwrap_or_else(|e| panic!("the shape: {e}"));

    let threads = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build();
    let runtime = threads.expect("a runtime");
    let (mut child, client) = runtime.block_on(connected(&copy));
    let said = runtime
        .block_on(Module::shape(&client.module(), &CallContext::local()))
        .expect("the shape of the module");
    assert_eq!(said, file.shape, "the running module says something else than its shape file");
    {
        // the calls are polled on this thread, and their timers are the runtime's
        let _entered = runtime.enter();
        check_module(&client);
    }
    drop(client);
    let ended = runtime.block_on(async { tokio::time::timeout(HANG_MAX, child.wait()).await });
    let status = ended.expect("the program ends when its input closes").expect("its status");
    assert!(status.success(), "the program ended with {status}");
}

/// `program` started and connected. Killed when the child drops.
async fn connected(program: &Path) -> (Child, ExportClient) {
    let mut child = tokio::process::Command::new(program)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("the program starts");
    let output = child.stdout.take().expect("its output");
    let input = child.stdin.take().expect("its input");
    let config = ExportClient::default_config().default_timeout(HANG_MAX);
    let config = client_config(config, &CONTRACT, "the program", output, input, HANG_MAX);
    let client = link(config).await.unwrap_or_else(|e| panic!("no link to the program: {e}"));
    (child, client)
}
