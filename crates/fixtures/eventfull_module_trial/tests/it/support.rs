//! What the tests share: the programs, a folder of installed modules, and a module called without the host.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use eventfull_module_api::{Module, SHAPE_FILE_SUFFIX, Shape, ShapeOwned};
use eventfull_module_host::{Grants, client_config};
use eventfull_module_trial::{TrialClient, connect, shape};
use eventfull_module_trial_api::{CONTRACT, Trialled};
use exact_units::Bytes;
use shrink_wrap::DeserializeShrinkWrapOwned;
use tempfile::TempDir;
use tokio::process::{Child, Command};
use wire_weaver::CallContext;
use wire_weaver_client::WwClient;

/// The honest module's program.
pub const TRIAL: &str = env!("CARGO_BIN_EXE_module_trial");
/// The hostile module's program.
pub const HOSTILE: &str = env!("CARGO_BIN_EXE_module_hostile");
/// The app's own program as a relay, with the command `relay`.
pub const RELAY: &str = env!("CARGO_BIN_EXE_module_relay");
/// Longer than any test waits when all is well: only a hang reaches it.
pub const HANG_MAX: Duration = Duration::from_secs(20);

/// What the tests grant: files in the working folder, and a run also where this system protects nothing.
pub fn granted() -> Grants {
    Grants {
        temporary_files: Some(Bytes::new(16 << 20)),
        unprotected: true,
        ..Grants::default()
    }
}

/// A folder of modules with `program` installed as `<folder>/<name>/<program>`. No shape file is beside it yet.
pub fn install(name: &str, program: &str) -> (TempDir, PathBuf) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let own = folder.path().join(name);
    std::fs::create_dir(&own).expect("the module's folder");
    let file = Path::new(program).file_name().expect("a program has a name");
    let installed = own.join(file);
    std::fs::copy(program, &installed).expect("the program copied");
    (folder, installed)
}

/// The names of the variables a module `said` it has, without those that are not the host's doing.
pub fn variables(said: &str) -> Vec<&str> {
    let names = said.lines().filter_map(|line| line.strip_prefix("variable "));
    names.filter(|name| !is_set_by_the_system(name)).collect()
}

/// Windows opens no socket in a program that does not know where the system is, and tells each app container its own folders.
#[cfg(windows)]
fn is_set_by_the_system(name: &str) -> bool {
    ["SystemRoot", "LOCALAPPDATA", "TEMP", "TMP"].iter().any(|known| name.eq_ignore_ascii_case(known))
}

/// The runtime of a coverage build sets this one in the module itself, once it runs.
#[cfg(not(windows))]
fn is_set_by_the_system(name: &str) -> bool {
    cfg!(coverage) && name == "__LLVM_PROFILE_RT_INIT_ONCE"
}

/// The shape file of `program`.
pub fn shape_file(program: &Path) -> PathBuf {
    let mut name = program.as_os_str().to_owned();
    name.push(SHAPE_FILE_SUFFIX);
    name.into()
}

/// `program` started without the host and connected, for tests of the kit. Killed when the child drops.
pub async fn connected(program: &Path) -> (Child, TrialClient) {
    connected_by(Command::new(program)).await
}

/// The honest module that `start` starts, connected as [connected] does.
pub async fn connected_by(mut start: Command) -> (Child, TrialClient) {
    let mut child = start
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("the module starts");
    let output = child.stdout.take().expect("its output");
    let input = child.stdin.take().expect("its input");
    let config = client_config(TrialClient::default_config(), &CONTRACT, "trial", output, input, HANG_MAX);
    let (mut client, said) = connect(config).await.expect("the module answers");
    assert_eq!(said, shape());
    // a busy PC takes longer than the client's own limit for a call
    client.cmd.set_local_timeout(HANG_MAX);
    (child, client)
}

#[tokio::test]
async fn an_honest_module_answers_and_ends_with_its_input() {
    let (mut child, client) = connected(Path::new(TRIAL)).await;
    let cx = CallContext::local();
    assert_eq!(Trialled::ping(&client, &cx, 7).await.expect("ping"), 7);
    assert_eq!(Trialled::fill(&client, &cx, 100_000).await.expect("fill").len(), 100_000);
    assert!(!Trialled::act(&client, &cx, "crash".into()).await.expect("act"));
    assert_eq!(Module::shape(&Trialled::module(&client), &cx).await.expect("shape"), shape());
    drop(client);
    let status = tokio::time::timeout(HANG_MAX, child.wait()).await.expect("it ends").expect("its status");
    assert!(status.success(), "{status}");
}

#[tokio::test]
async fn an_installed_module_writes_its_shape_beside_itself() {
    for program in [TRIAL, HOSTILE] {
        let (_folder, installed) = install("trial", program);
        let status = Command::new(&installed).arg("--shape").status().await.expect("it runs");
        assert!(status.success(), "{status}");
        let bytes = std::fs::read(shape_file(&installed)).expect("its shape file");
        Shape::read(&bytes).expect("a shape");
        assert_eq!(ShapeOwned::from_ww_bytes_owned(&bytes).expect("a shape"), shape());
    }
}

#[tokio::test]
async fn the_relay_takes_only_its_command() {
    let output = Command::new(RELAY).output().await.expect("it runs");
    assert_eq!((output.status.code(), output.stderr.len()), (Some(1), 0));
}
