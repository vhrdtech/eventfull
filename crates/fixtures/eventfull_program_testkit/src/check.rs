//! The test every module passes that is a program of its own.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use eventfull_module_api::{Contract, Module, Shape, ShapeOwned};
use eventfull_module_client::link;
use eventfull_module_host::{GroupModel, ModuleClient, client_config, read_module};
use tokio::process::Child;
use wire_weaver::CallContext;
use wire_weaver::shrink_wrap::prelude::*;
use wire_weaver_client::WwClient;

/// Longer than any call takes on a busy PC: only a hang reaches it.
const HANG_MAX: Duration = Duration::from_secs(60);

/// Checks that the module `program` serves `contract`, whose client is `C`.
///
/// It writes a shape file an app accepts, says the same when it runs, passes `check` over its standard input and output, and
/// ends when its input closes. It runs from a copy and without the confinement an app gives it.
///
/// # Panics
///
/// When the module does otherwise, with what it did.
pub fn check_program<C: WwClient + ModuleClient>(program: &Path, contract: &Contract, check: impl FnOnce(&C)) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let copy = folder.path().join(program.file_name().expect("a program has a name"));
    std::fs::copy(program, &copy).expect("a copy of the program");
    let written = Command::new(&copy).arg("--shape").status().expect("the program runs");
    assert!(written.success(), "--shape: {written}");
    let file = read_module(&copy).unwrap_or_else(|e| panic!("the shape file: {e}"));
    contract.check(&file.shape).unwrap_or_else(|e| panic!("the shape: {e}"));

    let threads = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build();
    let runtime = threads.expect("a runtime");
    let (mut child, client) = runtime.block_on(connected::<C>(&copy, contract));
    let said = runtime.block_on(Module::shape(&client.level(), &CallContext::local()));
    let said = said.expect("the shape of the module");
    assert_eq!(said, file.shape, "the running module says something else than its shape file");
    {
        // the calls are polled on this thread, and their timers are the runtime's
        let _entered = runtime.enter();
        check(&client);
    }
    drop(client);
    let ended = runtime.block_on(async { tokio::time::timeout(HANG_MAX, child.wait()).await });
    let status = ended.expect("the program ends when its input closes").expect("its status");
    assert!(status.success(), "the program ended with {status}");
}

/// Checks that an app accepts `shape`, and can read the model of every settings group in it.
///
/// # Panics
///
/// When it can't, with the reason.
pub fn check_shape(shape: &ShapeOwned) {
    let bytes = shape.to_ww_bytes_owned().expect("the shape as bytes");
    Shape::read(&bytes).unwrap_or_else(|e| panic!("a shape no app accepts: {e}"));
    for group in &shape.groups {
        GroupModel::read(group).unwrap_or_else(|e| panic!("the settings group {}: {e}: {e:?}", group.id));
    }
}

/// `program` started and connected. Killed when the child drops.
async fn connected<C: WwClient>(program: &Path, contract: &Contract) -> (Child, C) {
    let mut child = tokio::process::Command::new(program)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("the program starts");
    let output = child.stdout.take().expect("its output");
    let input = child.stdin.take().expect("its input");
    let config = C::default_config().default_timeout(HANG_MAX);
    let config = client_config(config, contract, "the program", output, input, HANG_MAX);
    let client = link(config).await.unwrap_or_else(|e| panic!("no link to the program: {e}"));
    (child, client)
}
