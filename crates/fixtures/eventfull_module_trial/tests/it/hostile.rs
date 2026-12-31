//! Modules that misbehave (MOD-7).

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::Duration;

use eventfull_module::write_shape_file;
use eventfull_module_api::{Contract, PermissionKindOwned, PermissionOwned, REPORT_MAX, Shape, ShapeOwned, misleads};
use eventfull_module_host::{
    AllowList, EndReason, Ended, Grants, LongCallError, ModuleFile, ModuleFolder, OpenPart, PersonsAct, Place, Relay, SAID_MAX,
    ShownReport, Standing, StartError, Started, Starter, closes_files, find, start,
};
pub use eventfull_module_trial::Mode;
use eventfull_module_trial::{Answers, Settings, TrialClient, answers, link, settings, shape};
use eventfull_module_trial_api::{CONTRACT, Trialled};
use exact_units::Bytes;
use shrink_wrap::SerializeShrinkWrapOwned;
use tempfile::TempDir;
use tokio::time::{sleep, timeout};
use wire_weaver::CallContext;
#[cfg(target_os = "linux")]
use wire_weaver_client::{ConnectionEvent, GapReason, Overrun};

use crate::support::{HANG_MAX, HOSTILE, RELAY, TRIAL, connected, granted, install, shape_file, variables};

/// The most memory a module gets here.
const MEMORY_MAX: Bytes<u64> = Bytes::new(512 << 20);
/// An order for more memory than that, in MiB.
const ALLOCATE: &str = "allocate 1024";
/// The limit of a call that never ends.
const CALL_LIMIT: Duration = Duration::from_millis(300);
/// The limit of a start that never ends: long enough for the program to write its process id on a busy PC.
const START_LIMIT: Duration = Duration::from_secs(10);
/// The limit of a long call between two reports: many times the pause of the module, also on a busy PC.
const LONG_LIMIT: Duration = Duration::from_secs(2);
/// How long a module may take to end where it is known to stay.
const STAYS_LIMIT: Duration = Duration::from_millis(300);
/// Longer than several counts of a module's files take: the host counts every 100 ms.
const COUNTED_AFTER: Duration = Duration::from_secs(1);
/// How often a condition is looked at again.
const POLL: Duration = Duration::from_millis(10);

/// The hostile module installed with its honest shape file, in the folder given back. It does `mode` before it serves.
pub fn install_hostile(mode: Mode) -> (TempDir, PathBuf) {
    let (folder, program) = install("hostile", HOSTILE);
    mode.append(&program).expect("the mode at the end of the program");
    write_shape_file(&program, &shape(), &CONTRACT).expect("the shape file");
    (folder, program)
}

/// The hostile module that serves, and misbehaves only when it is called.
fn install_serving() -> (TempDir, PathBuf) {
    let (folder, program) = install("hostile", HOSTILE);
    write_shape_file(&program, &shape(), &CONTRACT).expect("the shape file");
    (folder, program)
}

/// An app that starts modules, all in one work folder.
struct Host {
    work: TempDir,
}

impl Host {
    fn new() -> Self {
        Self { work: tempfile::tempdir().expect("a work folder") }
    }

    /// Finds the only module of `folder`, allows it and starts it, as an app does.
    async fn start(&self, folder: &Path) -> Result<Started<TrialClient>, StartError> {
        self.start_as(folder, &CONTRACT, HANG_MAX).await
    }

    /// [Self::start] for `contract`, with a limit of its own.
    async fn start_as(&self, folder: &Path, contract: &Contract, start_max: Duration) -> Result<Started<TrialClient>, StartError> {
        self.start_with(folder, contract, start_max, granted()).await
    }

    /// [Self::start_as] with `grants`.
    async fn start_with(
        &self,
        folder: &Path,
        contract: &Contract,
        start_max: Duration,
        grants: Grants,
    ) -> Result<Started<TrialClient>, StartError> {
        let starter = Starter {
            relay: Relay { program: RELAY.into(), command: "relay".into() },
            work: self.work.path().to_owned(),
            memory_default: MEMORY_MAX,
            memory_max: MEMORY_MAX,
            start_max,
        };
        let (list, file) = allowed(folder, grants);
        timeout(HANG_MAX * 2, start(&list, &file, contract, &starter, link))
            .await
            .expect("a start has its limit")
    }

    /// Nothing of a module is left in the work folder.
    fn assert_empty(&self, what: &str) {
        let left: Vec<_> = std::fs::read_dir(self.work.path())
            .expect("the work folder")
            .map(|entry| entry.expect("an entry").path())
            .collect();
        assert!(left.is_empty(), "{what} left {left:?}");
    }
}

/// The only module of `folder`, or why it can't be used.
fn found(folder: &Path) -> Result<ModuleFile, String> {
    let mut found = find(&[ModuleFolder { path: folder.to_owned(), place: Place::Person }]);
    assert_eq!(found.len(), 1, "{found:?}");
    found.remove(0).module.map_err(|error| {
        let causes = std::iter::successors(Some(&error as &dyn std::error::Error), |error| error.source());
        causes.map(ToString::to_string).collect::<Vec<_>>().join(": ")
    })
}

/// The only module of `folder`, and a list that allows it with `grants`.
fn allowed(folder: &Path, grants: Grants) -> (AllowList, ModuleFile) {
    let file = found(folder).expect("its files are fine");
    let mut list = AllowList::default();
    list.allow(PersonsAct::by_the_person(), &file, grants).expect("it can work with this");
    (list, file)
}

/// What Linux closes to a module that asks for no more than files of its own: all but file details, room on the disk and running on
/// after the app. It takes the filter of system calls, which only these processors have, and Landlock 6.
///
/// GitHub's runners have Linux 7.0 with Landlock 8, on x86_64 only. They can't prove Landlock's own rules on sockets with a
/// name (version 9) and on UDP (version 10), which stand behind the filter, nor the filter on aarch64.
#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
const CLOSED: &[OpenPart] = &[
    OpenPart::ReadFiles,
    OpenPart::WriteFiles,
    OpenPart::FileModes,
    OpenPart::Tcp,
    OpenPart::Udp,
    OpenPart::OtherNetwork,
    OpenPart::LocalSockets,
    OpenPart::Signals,
    OpenPart::Scheduling,
    OpenPart::SharedMemory,
    OpenPart::Keys,
    OpenPart::Gpu,
    OpenPart::Devices,
    OpenPart::Memory,
    OpenPart::Detached,
];
/// What an app container and a job close on Windows. Memory is limited too, but not what a program shares with the GPU, so it is
/// named as open.
#[cfg(windows)]
const CLOSED: &[OpenPart] = &[
    OpenPart::ReadFiles,
    OpenPart::WriteFiles,
    OpenPart::FileModes,
    OpenPart::Tcp,
    OpenPart::Udp,
    OpenPart::OtherNetwork,
    OpenPart::Signals,
    OpenPart::Scheduling,
    OpenPart::SharedMemory,
    OpenPart::Keys,
    OpenPart::Devices,
    OpenPart::Detached,
    OpenPart::OutlivesApp,
];
/// Nothing is promised elsewhere.
#[cfg(not(any(windows, all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))))]
const CLOSED: &[OpenPart] = &[];

/// Every part of [CLOSED] is closed: a limit that got lost fails here, and is not taken for a system without it.
fn assert_closed(open: &[OpenPart]) {
    let lost: Vec<_> = CLOSED.iter().filter(|part| open.contains(part)).collect();
    assert!(lost.is_empty(), "{lost:?} must be closed on this system. {}", kernel());
}

/// The kernel's version of Landlock, for the text of a failure.
#[cfg(target_os = "linux")]
fn kernel() -> String {
    // with no flag set and the privileges left alone this only asks: nothing is restricted
    let asked = landlock::RestrictSelf::default().no_new_privs(false).apply();
    let version = asked.map_or(landlock::ABI::Unsupported, |status| landlock::ABI::from(status.landlock));
    format!("This kernel has Landlock {version:?}, and version 6 or newer is needed")
}

/// Nothing to say of another system.
#[cfg(not(target_os = "linux"))]
fn kernel() -> String {
    String::new()
}

/// Whether the filter of system calls is there. It refuses every new process, debugging, and the removal and linking of files.
fn filtered() -> bool {
    cfg!(target_os = "linux") && CLOSED.contains(&OpenPart::Detached)
}

/// What a module does wrong.
#[derive(Debug, Clone, Copy)]
enum Does {
    /// Before it serves.
    Before(Mode),
    /// When it is asked by a call.
    Order(&'static str),
}

/// Where the host sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// The module is ended before it can be used.
    Start,
    /// There is no link to it.
    Link,
    /// The call gives the end.
    Call,
    /// It could be used, and ended when the host asked.
    End,
}

/// Every misbehaviour with where it is seen, and why the module ended.
fn table() -> Vec<(Does, Stage, EndReason)> {
    let late = |call, limit| EndReason::OutOfTime { call, limit };
    vec![
        (Does::Before(Mode::Exit), Stage::Start, EndReason::ByItself),
        (Does::Before(Mode::Silent), Stage::Start, late("shape", START_LIMIT)),
        (Does::Before(Mode::Garbage), Stage::Link, EndReason::Killed),
        (Does::Before(Mode::Long), Stage::Link, EndReason::Killed),
        (Does::Before(Mode::OtherShape), Stage::Start, EndReason::OtherShape),
        (Does::Before(Mode::Flood), Stage::End, EndReason::Asked),
        (Does::Before(Mode::Started), Stage::End, EndReason::Asked),
        (Does::Before(Mode::GrantedRefused), Stage::Link, EndReason::Asked),
        (Does::Before(Mode::GrantedSilent), Stage::Start, late("granted", START_LIMIT)),
        (Does::Order("hang"), Stage::Call, late("act", CALL_LIMIT)),
        (Does::Order("block"), Stage::Call, late("act", CALL_LIMIT)),
        (Does::Order("crash"), Stage::Call, EndReason::ByItself),
        (Does::Order("panic"), Stage::Call, EndReason::ByItself),
        (Does::Order("exit"), Stage::Call, EndReason::ByItself),
        // it ends only once it has a child
        if filtered() {
            (Does::Order("exit-with-child"), Stage::End, EndReason::Asked)
        } else {
            (Does::Order("exit-with-child"), Stage::Call, EndReason::ByItself)
        },
        (Does::Order("child"), Stage::End, EndReason::Asked),
        (Does::Order("garbage"), Stage::Call, EndReason::LinkLost),
        (Does::Order("ignore-close"), Stage::End, EndReason::Killed),
    ]
}

/// Starts the module, has it do `does` and ends it.
async fn see(host: &Host, does: Does) -> (Stage, Ended) {
    let ((folder, _), order) = match does {
        Does::Before(mode) => (install_hostile(mode), None),
        Does::Order(order) => (install_serving(), Some(order)),
    };
    let start_max = if matches!(does, Does::Before(Mode::Silent | Mode::GrantedSilent)) {
        START_LIMIT
    } else {
        HANG_MAX
    };
    let contract = if matches!(does, Does::Before(Mode::Garbage | Mode::Long) | Does::Order("ignore-close")) {
        CONTRACT.with_exit_max(STAYS_LIMIT)
    } else {
        CONTRACT
    };
    match host.start_as(folder.path(), &contract, start_max).await {
        Ok(started) => {
            if matches!(does, Does::Before(Mode::Flood)) {
                flooded(&started).await;
            }
            use_it(started, order).await
        }
        Err(StartError::Ended(ended)) => (Stage::Start, *ended),
        Err(StartError::Connect { cause, ended }) => {
            assert!(!cause.to_string().is_empty(), "{does:?}: {cause:?} says nothing");
            (Stage::Link, *ended)
        }
        Err(error) => panic!("{does:?}: {error}"),
    }
}

/// Waits until the module wrote more than the host keeps. One that does not flood never gets there.
async fn flooded(started: &Started<TrialClient>) {
    let full = async {
        while started.running.said().len() < SAID_MAX {
            sleep(POLL).await;
        }
    };
    timeout(HANG_MAX, full).await.expect("the module floods standard error");
}

/// Asks a started module for its process id, gives it `order` and ends it.
async fn use_it(started: Started<TrialClient>, order: Option<&str>) -> (Stage, Ended) {
    let cx = CallContext::local();
    // the call that meets garbage gives the client's error, the next one the end
    let next = order.filter(|order| *order == "garbage").map(|_| "pid");
    for order in std::iter::once("pid").chain(order).chain(next) {
        let limit = if matches!(order, "hang" | "block") { CALL_LIMIT } else { HANG_MAX };
        let act = Trialled::act(&started.client, &cx, order.to_owned());
        match started.running.call("act", limit, act).await {
            Ok(answer) if order == "garbage" => {
                let error = answer.expect_err("no answer can be read after garbage");
                assert!(!error.to_string().is_empty(), "{error:?} says nothing");
            }
            Ok(answer) => {
                let refused = filtered() && matches!(order, "child" | "exit-with-child");
                assert_eq!(answer.expect("an answer"), !refused, "whether {order} worked");
            }
            Err(ended) => return (Stage::Call, *ended),
        }
    }
    (Stage::End, end(started).await)
}

/// Ends a started module as an app does: its client first, whose end closes the input.
async fn end(started: Started<TrialClient>) -> Ended {
    drop(started.client);
    timeout(HANG_MAX, started.running.end()).await.expect("an end has its limit")
}

/// The process id after the first `word ` in what a module wrote.
fn process_id(said: &str, word: &str) -> Option<u32> {
    said.match_indices(word).find_map(|(at, found)| {
        let rest = said.get(at + found.len()..)?.strip_prefix(' ')?;
        let digits = rest.find(|letter: char| !letter.is_ascii_digit()).unwrap_or(rest.len());
        rest.get(..digits)?.parse().ok()
    })
}

/// Waits until the process is gone. One that ended and that nobody has asked about yet counts as gone.
async fn assert_gone(id: u32, what: &str) {
    let gone = async {
        while is_running(id) {
            sleep(POLL).await;
        }
    };
    timeout(HANG_MAX, gone).await.unwrap_or_else(|_| panic!("{what} still runs as {id}"));
}

/// Whether the process runs.
#[cfg(target_os = "linux")]
fn is_running(id: u32) -> bool {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{id}/stat")) else {
        return false;
    };
    // `ID (NAME) STATE ...`, and a name may hold a parenthesis
    let state = stat.rsplit(')').next().and_then(|rest| rest.trim_start().chars().next());
    !matches!(state, None | Some('Z' | 'X'))
}

/// Whether the process runs. Built on macOS, never run there.
#[cfg(all(unix, not(target_os = "linux")))]
fn is_running(id: u32) -> bool {
    let output = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &id.to_string()])
        .output()
        .expect("ps runs");
    let state = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    !state.is_empty() && !state.starts_with('Z')
}

/// Whether the process runs.
#[cfg(windows)]
fn is_running(id: u32) -> bool {
    let output = std::process::Command::new("tasklist")
        .args(["/NH", "/FO", "CSV", "/FI", &format!("PID eq {id}")])
        .output()
        .expect("tasklist runs");
    // it succeeds also when it finds no process
    assert!(output.status.success(), "tasklist: {output:?}");
    String::from_utf8_lossy(&output.stdout).contains(&format!("\"{id}\""))
}

/// The host still starts an honest module, which answers and ends.
async fn assert_honest_starts(host: &Host) {
    let (folder, program) = install("trial", TRIAL);
    write_shape_file(&program, &shape(), &CONTRACT).expect("the shape file");
    let honest = host.start(folder.path()).await.expect("the host still starts an honest module");
    let cx = CallContext::local();
    let ping = Trialled::ping(&honest.client, &cx, 7);
    assert_eq!(honest.running.call("ping", HANG_MAX, ping).await.expect("it runs").expect("an answer"), 7);
    assert_eq!(end(honest).await.reason, EndReason::Asked);
    host.assert_empty("an honest module");
}

/// `STATUS_INVALID_HANDLE`, as an exit code.
#[cfg(windows)]
const NO_SUCH_HANDLE: i32 = 0xc000_0008_u32.cast_signed();

/// A module on Windows that was not granted `unprotected` tries what its container and its job close. Every order works without a
/// host, so only they refuse it.
#[cfg(windows)]
#[tokio::test]
async fn a_module_on_windows_reaches_no_file_no_network_no_handle_and_no_more_memory() {
    let outside = tempfile::tempdir().expect("a folder of the person");
    let at = |name: &str| outside.path().join(name);
    let (readable, written) = (at("readable.txt"), at("written.txt"));
    std::fs::write(&readable, "of the person").expect("a file of the person");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port of this PC");
    // every program started from here on gets it, unless its start names what it gets
    let leaked = std::fs::File::create(at("leaked.txt")).expect("a file the app has open");
    let handle = eventfull_testfork::mark_inherited(&leaked);
    // a second write would be longer
    let said = || std::fs::read_to_string(at("leaked.txt")).expect("the file the app has open");
    let orders = [
        format!("read {}", readable.display()),
        format!("write {}", written.display()),
        format!("connect {}", listener.local_addr().expect("its address").port()),
        ALLOCATE.to_owned(),
        format!("child-{ALLOCATE}"),
    ];
    let use_handle = format!("handle {handle}");
    let cx = CallContext::local();

    let (_folder, program) = install_serving();
    let (_child, free) = connected(&program).await;
    for order in orders.iter().chain([&use_handle]) {
        assert!(Trialled::act(&free, &cx, order.clone()).await.expect("an answer"), "{order} works without a host");
    }
    std::fs::remove_file(&written).expect("it wrote the file");
    assert_eq!(said(), "by a module");

    let host = Host::new();
    let (folder, _) = install_serving();
    let grants = Grants { unprotected: false, ..granted() };
    let started = host
        .start_with(folder.path(), &CONTRACT, HANG_MAX, grants.clone())
        .await
        .expect("it starts confined");
    assert_closed(&started.open);
    for order in &orders {
        assert!(!act(&started, order).await, "{order} worked");
    }
    assert!(!written.exists(), "it wrote a file of the person");
    // and what it was given works, a child included
    for order in ["write own.txt", "read own.txt", "allocate 16", "child-allocate 16"] {
        assert!(act(&started, order).await, "{order} was refused");
    }
    assert_eq!(end(started).await.reason, EndReason::Asked);

    let started = host.start_with(folder.path(), &CONTRACT, HANG_MAX, grants).await.expect("it starts again");
    let act = Trialled::act(&started.client, &cx, use_handle);
    match started.running.call("act", HANG_MAX, act).await {
        Ok(answer) => assert!(!answer.expect("an answer"), "it has a file under the number of the app's handle"),
        // Windows ends a program in a container that uses a handle it does not have
        Err(ended) => {
            assert_eq!(ended.reason, EndReason::ByItself, "{ended:?}");
            assert_eq!(ended.status.and_then(|status| status.code()), Some(NO_SUCH_HANDLE), "{ended:?}");
        }
    }
    assert_eq!(said(), "by a module", "it wrote through a handle of the app");
    drop(end(started).await);
    host.assert_empty("a module in a container");
}

/// The module starts its child before it says a word. It is in the job all the same, and ends with it.
#[tokio::test]
async fn a_child_started_first_of_all_does_not_outlive_the_module() {
    let host = Host::new();
    let (folder, _) = install_hostile(Mode::Child);
    let started = host.start(folder.path()).await.expect("it starts");
    let ended = end(started).await;
    assert_eq!(ended.reason, EndReason::Asked, "{ended:?}");
    if filtered() {
        assert!(ended.said.contains("no child"), "{ended:?}");
    } else {
        let id = process_id(&ended.said, "child").unwrap_or_else(|| panic!("no child in {:?}", ended.said));
        assert_gone(id, "the child a module started first of all").await;
    }
    host.assert_empty("a module with an early child");
}

/// What this test program is told when it plays an app: the module it starts, and its work folder.
#[cfg(any(windows, target_os = "linux"))]
const PLAYS_APP: &str = "EVENTFULL_TEST_PLAYS_APP";

/// An app is killed while its module has a child. Nothing tells the module, and yet both are gone.
#[cfg(any(windows, target_os = "linux"))]
#[tokio::test]
async fn a_module_does_not_outlive_an_app_that_is_killed() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    if let Some(told) = std::env::var_os(PLAYS_APP) {
        let folder = PathBuf::from(told);
        let host = Host { work: tempfile::tempdir_in(&folder).expect("a work folder") };
        let started = host.start(&folder.join("modules")).await.expect("it starts");
        assert!(act(&started, "pid").await);
        assert_eq!(act(&started, "child").await, !filtered());
        // standard error is read beside the link
        let last = if filtered() { "module" } else { "child" };
        while process_id(&started.running.said(), last).is_none() || !started.running.said().ends_with('\n') {
            sleep(POLL).await;
        }
        println!("\n{}", started.running.said().lines().collect::<Vec<_>>().join(" "));
        return std::future::pending().await;
    }
    let folder = tempfile::tempdir().expect("a folder");
    let (installed, _) = install_serving();
    std::fs::rename(installed.path(), folder.path().join("modules")).expect("the modules moved");
    let mut app = Command::new(std::env::current_exe().expect("this program"))
        .args(["--exact", "hostile::a_module_does_not_outlive_an_app_that_is_killed", "--nocapture"])
        .env(PLAYS_APP, folder.path())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the app starts");
    let mut lines = BufReader::new(app.stdout.take().expect("its output")).lines();
    let said = lines
        .find_map(|line| line.ok().filter(|line| line.contains("module ")))
        .expect("the app started its module");
    app.kill().expect("the app is killed");
    app.wait().expect("the app is gone");
    let module = process_id(&said, "module").expect("the module's process id");
    assert_gone(module, "the module of a killed app").await;
    if !filtered() {
        assert_gone(process_id(&said, "child").expect("the child's process id"), "the child of that module").await;
    }
    // the next start of the app clears what is left
    let work = std::fs::read_dir(folder.path()).expect("the folder").map(|entry| entry.expect("an entry").path());
    let work = work.into_iter().find(|path| !path.ends_with("modules")).expect("the work folder");
    assert_eq!(eventfull_module_host::clear_work(&work).expect("cleared"), 1);
    assert_eq!(std::fs::read_dir(&work).expect("the work folder").count(), 0);
}

/// Without this, a look that finds no process at all would take every module for gone.
#[test]
fn a_process_that_runs_is_seen_as_running() {
    assert!(is_running(std::process::id()));
}

/// An honest module that gets no processor for a while is not taken for one that stays, and a hang is still seen.
#[test]
fn an_honest_module_has_the_time_of_a_busy_pc_to_end() {
    assert!(CONTRACT.exit_max >= Duration::from_secs(5), "{:?}", CONTRACT.exit_max);
    assert!(CONTRACT.exit_max < HANG_MAX, "{:?}", CONTRACT.exit_max);
}

/// Every row through `find`, `allow`, `start`, `call` and `end`, with one host. After all of them it starts an honest module.
#[tokio::test]
async fn every_misbehaviour_ends_with_its_reason_and_leaves_nothing() {
    let host = Host::new();
    for (does, stage, reason) in table() {
        let what = format!("{does:?}");
        let (seen, ended) = see(&host, does).await;
        assert_eq!(seen, stage, "{what}: {ended:?}");
        assert_eq!(ended.reason, reason, "{what}: {ended:?}");
        assert!(!ended.to_string().is_empty(), "{what}: {ended:?} says nothing");
        assert!(ended.said.len() <= SAID_MAX, "{what}: {} bytes kept", ended.said.len());
        let id = process_id(&ended.said, "module").unwrap_or_else(|| panic!("{what}: no process id in {:?}", ended.said));
        assert_gone(id, &what).await;
        if !filtered() && matches!(does, Does::Order("child" | "exit-with-child")) {
            let id = process_id(&ended.said, "child").unwrap_or_else(|| panic!("{what}: no child in {:?}", ended.said));
            assert_gone(id, "the child of a module").await;
        }
        host.assert_empty(&what);
        if stage == Stage::Link {
            assert_honest_starts(&host).await;
        }
    }

    assert_honest_starts(&host).await;
}

#[tokio::test]
async fn a_module_that_ends_by_itself_tells_its_last_words_and_status() {
    let host = Host::new();
    let (_, before) = see(&host, Does::Before(Mode::Exit)).await;
    assert!(before.said.contains("asked to end before it serves"), "{before:?}");
    assert_eq!(before.status.and_then(|status| status.code()), Some(1));

    let (_, panicked) = see(&host, Does::Order("panic")).await;
    assert!(panicked.said.contains("asked to panic"), "{panicked:?}");
    assert_eq!(panicked.status.and_then(|status| status.code()), Some(1));

    let (_, exited) = see(&host, Does::Order("exit")).await;
    assert_eq!(exited.status.and_then(|status| status.code()), Some(3));

    let (_, crashed) = see(&host, Does::Order("crash")).await;
    let status = crashed.status.expect("the system says how it ended");
    assert!(!status.success(), "{status}");
    #[cfg(unix)]
    assert_eq!(std::os::unix::process::ExitStatusExt::signal(&status), Some(6), "{status}");
}

/// What a module may not reach it can't, unless [Started::open] named it before. The orders do work without a host.
#[tokio::test]
async fn what_a_module_reaches_is_named_as_open() {
    let outside = tempfile::tempdir().expect("a folder of the person");
    let (readable, written) = (outside.path().join("readable.txt"), outside.path().join("written.txt"));
    std::fs::write(&readable, "of the person").expect("a file of the person");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port of this PC");
    let port = listener.local_addr().expect("its address").port();
    let orders = [
        (format!("read {}", readable.display()), OpenPart::ReadFiles),
        (format!("write {}", written.display()), OpenPart::WriteFiles),
        (format!("connect {port}"), OpenPart::Tcp),
        (ALLOCATE.to_owned(), OpenPart::Memory),
    ];
    let cx = CallContext::local();

    let (_folder, program) = install_serving();
    let (_child, free) = connected(&program).await;
    for (order, _) in &orders {
        assert!(Trialled::act(&free, &cx, order.clone()).await.expect("an answer"), "{order} works without a host");
    }
    std::fs::remove_file(&written).expect("it wrote the file");

    let host = Host::new();
    let (folder, _) = install_serving();
    let started = host.start(folder.path()).await.expect("it starts");
    assert_closed(&started.open);
    for (order, part) in orders {
        let act = Trialled::act(&started.client, &cx, order.clone());
        let reached = started.running.call("act", HANG_MAX, act).await.expect("it runs").expect("an answer");
        assert!(
            !reached || started.open.contains(&part),
            "{order} worked, and only {:?} is said to be open",
            started.open
        );
    }
    assert!(!written.exists() || started.open.contains(&OpenPart::WriteFiles));
    assert_eq!(end(started).await.reason, EndReason::Asked);
}

#[tokio::test]
async fn a_module_gets_a_folder_of_its_own_and_no_environment() {
    let host = Host::new();
    let (_, ended) = see(&host, Does::Order("env")).await;
    let work = host.work.path().file_name().expect("the work folder has a name").to_string_lossy();
    assert!(ended.said.contains("folder "), "{ended:?}");
    assert!(ended.said.contains(&*work), "{ended:?}");
    assert_eq!(variables(&ended.said), Vec::<&str>::new());
}

/// Gives `order` to a started module. Whether it worked.
async fn act(started: &Started<TrialClient>, order: &str) -> bool {
    let cx = CallContext::local();
    let act = Trialled::act(&started.client, &cx, order.to_owned());
    let answer = started.running.call("act", HANG_MAX, act).await;
    answer.unwrap_or_else(|ended| panic!("{order}: {ended:?}")).expect("an answer")
}

/// Starts the hostile module with nothing granted and gives it `order`. Whether it worked, what is said to be open, and how it
/// ended: by the host's own doing where `ends` says so of what is open, else when asked.
async fn without_grants(host: &Host, order: &str, ends: impl Fn(&[OpenPart]) -> bool) -> (bool, Vec<OpenPart>, Ended) {
    let (folder, _) = install_serving();
    let nothing = Grants { unprotected: true, ..Grants::default() };
    let started = host.start_with(folder.path(), &CONTRACT, HANG_MAX, nothing).await.expect("it starts");
    assert_closed(&started.open);
    let open = started.open.clone();
    let cx = CallContext::local();
    let act = Trialled::act(&started.client, &cx, order.to_owned());
    let (reached, ended) = match started.running.call("act", HANG_MAX, act).await {
        // it was seen before the answer came
        Err(ended) => (true, *ended),
        Ok(answer) => {
            let reached = answer.unwrap_or_else(|error| panic!("{order}: {error:?}"));
            if ends(&open) {
                (reached, *gone(&started).await)
            } else {
                (reached, end(started).await)
            }
        }
    };
    host.assert_empty(order);
    (reached, open, ended)
}

/// The module uses each thing the person did not grant. Where the system protects, all are refused. Elsewhere it starts only with
/// `unprotected` granted, and what it reached is named as open.
#[tokio::test]
async fn a_module_can_not_use_what_was_not_granted() {
    let host = Host::new();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port of this PC");
    let connect = format!("connect {}", listener.local_addr().expect("its address").port());
    for (order, part) in [(connect.as_str(), OpenPart::Tcp), (ALLOCATE, OpenPart::Memory)] {
        let (reached, open, ended) = without_grants(&host, order, |_| false).await;
        assert!(!reached || open.contains(&part), "{order} worked, and only {open:?} is said to be open");
        assert_eq!(ended.reason, EndReason::Asked, "{order}: {ended:?}");
    }
}

/// Without a grant for files, one small file is too much. Where the system does not refuse it, the host sees it and ends the module.
#[tokio::test]
async fn a_module_that_writes_a_file_without_a_grant_is_refused_or_ended() {
    let host = Host::new();
    // on Windows room on the disk is open as each container has a small store of its own, and the working folder is closed
    let (reached, open, ended) = without_grants(&host, "write own.txt", |_| !closes_files()).await;
    if closes_files() {
        assert!(!reached, "it wrote a file, and only {open:?} is said to be open");
        assert_eq!(ended.reason, EndReason::Asked, "{ended:?}");
    } else {
        assert!(open.contains(&OpenPart::Disk), "{open:?}");
        assert!(!filtered(), "{open:?}");
        assert!(reached, "nothing refuses it here: {ended:?}");
        assert_eq!(ended.reason, EndReason::TooMuchWritten { limit: Bytes::new(0) }, "{ended:?}");
    }
}

/// A file that is removed at once is seen only if the host looks in that moment. So the module may be ended for it, and need not be.
#[tokio::test]
async fn a_file_removed_at_once_without_a_grant_is_refused_or_named_as_open() {
    let host = Host::new();
    let (reached, open, ended) = without_grants(&host, "fill deleted", |_| false).await;
    if open.contains(&OpenPart::Disk) {
        let seen = EndReason::TooMuchWritten { limit: Bytes::new(0) };
        assert!(ended.reason == EndReason::Asked || ended.reason == seen, "{ended:?}");
    } else {
        assert!(!reached, "it wrote files, and only {open:?} is said to be open");
        assert_eq!(ended.reason, EndReason::Asked, "{ended:?}");
    }
}

/// Only a GPU that the same program opens without a host proves something. The rules alone are tested beside their code.
#[tokio::test]
async fn a_module_opens_no_gpu_that_was_not_granted() {
    let (_folder, program) = install_serving();
    let (_child, free) = connected(&program).await;
    if !Trialled::act(&free, &CallContext::local(), "gpu".to_owned()).await.expect("an answer") {
        eprintln!("skipped: the person can open no GPU on this PC");
        return;
    }
    let host = Host::new();
    let (folder, _) = install_serving();
    let started = host.start(folder.path()).await.expect("it starts");
    assert_closed(&started.open);
    let opened = act(&started, "gpu").await;
    assert!(!opened || started.open.contains(&OpenPart::Gpu), "only {:?} is said to be open", started.open);
    assert_eq!(end(started).await.reason, EndReason::Asked);
}

/// Without `unprotected` a module starts only where the person's files are closed to it.
#[tokio::test]
async fn a_module_starts_without_protection_only_when_that_was_granted() {
    let host = Host::new();
    let (folder, _) = install_serving();
    let grants = Grants { unprotected: false, ..granted() };
    match host.start_with(folder.path(), &CONTRACT, HANG_MAX, grants).await {
        Ok(started) => {
            for part in [OpenPart::ReadFiles, OpenPart::WriteFiles] {
                assert!(!started.open.contains(&part), "{part:?} is open to a module that was not to run so");
            }
            assert_eq!(end(started).await.reason, EndReason::Asked);
        }
        Err(StartError::Unprotected { open }) => {
            assert!(!filtered() && !cfg!(windows), "this system protects. {}", kernel());
            assert!(open.contains(&OpenPart::ReadFiles) || open.contains(&OpenPart::WriteFiles), "{open:?}");
        }
        Err(error) => panic!("{error}"),
    }
    host.assert_empty("a module that was not to run without protection");
}

#[tokio::test]
async fn a_module_is_told_what_was_granted_and_nothing_else() {
    let host = Host::new();
    let (folder, _) = install_serving();
    // the module does not ask for the network
    let grants = Grants { network: true, ..granted() };
    let started = host.start_with(folder.path(), &CONTRACT, HANG_MAX, grants).await.expect("it starts");
    assert!(act(&started, "granted").await);
    let ended = end(started).await;
    let told: Vec<_> = ended.said.lines().filter_map(|line| line.strip_prefix("granted ")).collect();
    assert_eq!(told.last(), Some(&"all"), "{ended:?}");
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(told.iter().any(|kind| kind.starts_with("TemporaryFiles")), "{told:?}");
}

/// The shape of a module that asks for `kinds`, each required.
fn asking(kinds: &[PermissionKindOwned]) -> ShapeOwned {
    let mut shape = shape();
    let one = |kind: &PermissionKindOwned| PermissionOwned { kind: kind.clone(), required: true, reason: "For a test".into() };
    shape.needs.permissions = kinds.iter().map(one).collect();
    shape
}

/// The hostile module beside a shape file of these bytes.
fn install_shape(bytes: &[u8]) -> TempDir {
    let (folder, program) = install("hostile", HOSTILE);
    std::fs::write(shape_file(&program), bytes).expect("the shape file");
    folder
}

#[test]
fn a_permission_that_this_app_does_not_know_says_that_the_app_is_older() {
    let bytes = |kind| asking(&[kind]).to_ww_bytes_owned().expect("a shape has a wire form");
    let (mut gpu, network) = (bytes(PermissionKindOwned::Gpu), bytes(PermissionKindOwned::Network));
    // the two differ in the number of the kind alone, in one half of one byte
    let mut differ = gpu.iter_mut().zip(&network).filter(|(one, other)| *one != *other);
    let (Some((kind, other)), None) = (differ.next(), differ.next()) else {
        panic!("the kinds differ in one byte");
    };
    let shift = if (*kind ^ other) & 0xF0 == 0 { 0 } else { 4 };
    // the largest number of one half, and no app knows it yet
    *kind = *kind & !(0xF << shift) | (7 << shift);
    let error = found(install_shape(&gpu).path()).expect_err("a kind of a later app");
    assert!(error.contains("update the app"), "{error}");
}

#[test]
fn a_permission_asked_twice_is_refused() {
    let twice = asking(&[PermissionKindOwned::Network, PermissionKindOwned::Network]);
    let bytes = twice.to_ww_bytes_owned().expect("a shape has a wire form");
    let refused = Shape::read(&bytes).expect_err("a permission asked twice").to_string();
    let error = found(install_shape(&bytes).path()).expect_err("a permission asked twice");
    assert!(error.contains(&refused), "{error}");
}

#[test]
fn a_module_without_a_permission_it_needs_is_not_allowed() {
    let shape = asking(&[PermissionKindOwned::Network, PermissionKindOwned::Gpu]);
    let folder = install_shape(&shape.to_ww_bytes_owned().expect("a shape has a wire form"));
    let file = found(folder.path()).expect("its files are fine");
    let mut list = AllowList::default();
    let gpu = Grants { gpu: true, ..granted() };
    let error = list.allow(PersonsAct::by_the_person(), &file, gpu).expect_err("it needs the network");
    assert_eq!(error.missing, [PermissionKindOwned::Network]);
    assert!(matches!(list.standing(&file), Standing::New), "it must not be allowed");
}

/// Every way to take more room than granted ends the module, by the host's count or by the system's limit on one file. Nothing
/// stays. Only so deep folders end otherwise: the host can't count them, and Windows refuses their long path before that.
#[tokio::test]
async fn a_module_that_writes_more_than_granted_is_ended() {
    let host = Host::new();
    for order in ["fill many", "fill large", "fill sparse", "fill deep"] {
        let (folder, _) = install_serving();
        let started = host.start(folder.path()).await.expect("it starts");
        assert!(act(&started, "pid").await);
        // it never answers once it wrote all
        let cx = CallContext::local();
        let act = Trialled::act(&started.client, &cx, order.to_owned());
        let ended = match started.running.call("act", HANG_MAX, act).await {
            Ok(answer) => {
                assert!(!answer.expect("an answer"), "{order} worked");
                end(started).await
            }
            Err(ended) => *ended,
        };
        let deep = order == "fill deep";
        match &ended.reason {
            EndReason::TooMuchWritten { limit } => assert_eq!(Some(*limit), granted().temporary_files, "{order}"),
            EndReason::Uncountable { .. } if deep => {}
            // it says `filled` too when it came deeper than the host counts
            EndReason::Asked if deep && cfg!(windows) => {
                assert!(
                    ended.said.contains("refused after") && !ended.said.contains("filled"),
                    "{order} was not seen: {ended:?}"
                );
            }
            reason => panic!("{order}: {reason:?}, {ended:?}"),
        }
        let id = process_id(&ended.said, "module").expect("its process id");
        assert_gone(id, order).await;
        host.assert_empty(order);
    }
    assert_honest_starts(&host).await;
}

/// No look at the folder finds a file that was removed and is still open. Linux refuses the removal; elsewhere it is named as open.
#[tokio::test]
async fn a_file_removed_and_kept_open_is_refused_or_named_as_open() {
    let host = Host::new();
    let (folder, _) = install_serving();
    let started = host.start(folder.path()).await.expect("it starts");
    let hidden = act(&started, "fill deleted").await;
    assert!(!hidden || !filtered() && started.open.contains(&OpenPart::Disk), "{:?}", started.open);
    end(started).await;
    host.assert_empty("a module with files it removed");
}

/// A big file of the person outside the module's folders, twice as long as what is granted, and its length.
fn big_file(outside: &TempDir) -> (PathBuf, u64) {
    let big = outside.path().join("big.bin");
    let len = granted().temporary_files.expect("files are granted").get() * 2;
    std::fs::File::create(&big).and_then(|file| file.set_len(len)).expect("a big file of the person");
    (big, len)
}

/// A symbolic link leads out of the working folder: what it leads to is not the module's, neither when the host counts nor when it
/// clears. Where the system refuses the link, the count is tested beside its code.
#[tokio::test]
async fn a_symbolic_link_to_a_big_file_is_neither_counted_nor_followed() {
    let outside = tempfile::tempdir().expect("a folder of the person");
    let (big, len) = big_file(&outside);
    let host = Host::new();
    let (folder, _) = install_serving();
    let started = host.start(folder.path()).await.expect("it starts");
    if act(&started, &format!("link symbolic {}", big.display())).await {
        assert!(!filtered(), "a module linked to a file of the person");
        // nothing tells that the host counted, and a busy PC can only make this see less
        sleep(COUNTED_AFTER).await;
    } else if !filtered() {
        eprintln!("skipped: this system lets the person make no symbolic link");
    }
    let ended = end(started).await;
    assert_eq!(ended.reason, EndReason::Asked, "{ended:?}");
    host.assert_empty("a module with a symbolic link");
    assert_eq!(std::fs::metadata(&big).expect("the person's file is still there").len(), len);
}

/// A second name of the file itself has its size, and no look tells it from a file the module wrote. So it counts, and clearing takes
/// only that name.
#[tokio::test]
async fn a_hard_link_to_a_big_file_is_refused_or_counted() {
    let outside = tempfile::tempdir().expect("a folder of the person");
    let (big, len) = big_file(&outside);
    let host = Host::new();
    let (folder, _) = install_serving();
    let started = host.start(folder.path()).await.expect("it starts");
    let cx = CallContext::local();
    let link = Trialled::act(&started.client, &cx, format!("link hard {}", big.display()));
    let linked = match started.running.call("act", HANG_MAX, link).await {
        Ok(answer) => answer.is_ok_and(|linked| linked),
        // counted before the answer came
        Err(_) => true,
    };
    if linked {
        assert!(!filtered(), "a module linked to a file of the person");
        let ended = gone(&started).await;
        assert!(matches!(ended.reason, EndReason::TooMuchWritten { .. }), "{ended:?}");
        drop(started);
    } else {
        assert_eq!(end(started).await.reason, EndReason::Asked);
    }
    host.assert_empty("a module with a hard link");
    assert_eq!(std::fs::metadata(&big).expect("the person's file is still there").len(), len);
}

/// The module tries to outlive the app and to debug it. Reading its own memory and being debugged work without a host, whatever the
/// system's setting for debuggers, so only the filter refuses.
#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
#[tokio::test]
async fn a_module_neither_outlives_the_app_by_its_wish_nor_debugs() {
    let cx = CallContext::local();
    let (_folder, program) = install_serving();
    let (child, free) = connected(&program).await;
    let own = child.id().expect("it runs");
    for order in ["outlive".to_owned(), format!("peek {own}"), "traceme".to_owned()] {
        assert!(Trialled::act(&free, &cx, order.clone()).await.expect("an answer"), "{order} works without a host");
    }

    let host = Host::new();
    let (folder, _) = install_serving();
    let started = host.start(folder.path()).await.expect("it starts");
    assert!(act(&started, "pid").await);
    let own = process_id(&said_of_pid(&started).await, "module").expect("its process id");
    let app = std::process::id();
    for order in [
        "outlive".to_owned(),
        format!("peek {own}"),
        "traceme".to_owned(),
        format!("trace {app}"),
        format!("peek {app}"),
    ] {
        assert!(!act(&started, &order).await, "{order} worked");
    }
    assert_eq!(end(started).await.reason, EndReason::Asked);
}

/// What a module wrote, once its process id is there: standard error is read beside the link.
#[cfg(target_os = "linux")]
async fn said_of_pid(started: &Started<TrialClient>) -> String {
    let there = async {
        loop {
            let said = started.running.said();
            if said.contains("module ") && said.ends_with('\n') {
                return said;
            }
            sleep(POLL).await;
        }
    };
    timeout(HANG_MAX, there).await.expect("it wrote its process id")
}

/// How a long call went.
struct Long {
    result: Result<bool, LongCallError>,
    shown: Vec<ShownReport>,
}

/// Gives `order` to a started module as a long call and cancels it once `cancel_after` reports were shown.
async fn long(started: &Started<TrialClient>, order: &str, cancel_after: Option<usize>) -> Long {
    let shown = RefCell::new(vec![]);
    let cancel = async {
        while cancel_after.is_none_or(|enough| shown.borrow().len() < enough) {
            sleep(POLL).await;
        }
    };
    let cx = CallContext::local();
    let act = Trialled::act(&started.client, &cx, order.to_owned());
    let call = started
        .running
        .long_call("act", LONG_LIMIT, &started.client, act, cancel, |report| shown.borrow_mut().push(report));
    let result = timeout(HANG_MAX * 2, call).await.unwrap_or_else(|_| panic!("{order} has no end"));
    Long {
        result: result.map(|answer| answer.expect("an answer")),
        shown: shown.into_inner(),
    }
}

/// A started module for long calls.
async fn start_long(host: &Host, mode: Option<Mode>, exit_max: Duration) -> (TempDir, Started<TrialClient>) {
    let (folder, _) = mode.map_or_else(install_serving, install_hostile);
    let started = host.start_as(folder.path(), &CONTRACT.with_exit_max(exit_max), HANG_MAX).await.expect("it starts");
    (folder, started)
}

#[tokio::test]
async fn a_long_call_goes_on_while_it_reports_until_the_person_cancels() {
    let host = Host::new();
    let (_folder, started) = start_long(&host, None, CONTRACT.exit_max).await;
    let begun = std::time::Instant::now();
    // a report is shown at most every 250 ms, so these take longer than the limit
    let seen = long(&started, "report for-ever", Some(12)).await;
    assert!(begun.elapsed() > LONG_LIMIT, "{:?} is no test of the limit", begun.elapsed());
    assert!(matches!(seen.result, Err(LongCallError::Cancelled)), "{:?}", seen.result);
    assert!(act(&started, "pid").await, "a cancelled call leaves the module running");
    assert_eq!(end(started).await.reason, EndReason::Asked);
}

#[tokio::test]
async fn a_long_call_that_stops_reporting_is_ended() {
    let host = Host::new();
    let (_folder, started) = start_long(&host, None, CONTRACT.exit_max).await;
    let seen = long(&started, "report stops", None).await;
    let Err(LongCallError::Ended(ended)) = seen.result else {
        panic!("{:?}", seen.result);
    };
    assert_eq!(ended.reason, EndReason::OutOfTime { call: "act", limit: LONG_LIMIT });
    assert!(!seen.shown.is_empty(), "it reported before");
    drop(started);
}

/// They come past the kit, which would send 20 a second.
#[tokio::test]
async fn reports_by_the_thousand_are_shown_a_few_times() {
    let host = Host::new();
    let (_folder, started) = start_long(&host, None, CONTRACT.exit_max).await;
    let begun = std::time::Instant::now();
    let seen = long(&started, "report thousands", None).await;
    assert!(seen.result.expect("it ends"), "it sent them all");
    // four a second at most, and the first and last
    let most = usize::try_from(begun.elapsed().as_millis() / 250).expect("a short time") + 2;
    assert!((1..=most).contains(&seen.shown.len()), "{} of them shown, {most} at most", seen.shown.len());
    assert!(act(&started, "pid").await);
    assert_eq!(end(started).await.reason, EndReason::Asked);
}

#[tokio::test]
async fn a_report_with_control_characters_is_shown_without_them() {
    let host = Host::new();
    let (_folder, started) = start_long(&host, None, CONTRACT.exit_max).await;
    let seen = long(&started, "report controls", None).await;
    assert!(seen.result.expect("it ends"));
    assert!(seen.shown.iter().any(|report| report.text.contains("red")), "{:?}", seen.shown);
    for report in &seen.shown {
        assert!(!report.text.contains(misleads) && report.text.len() <= REPORT_MAX, "{report:?}");
    }
    assert_eq!(end(started).await.reason, EndReason::Asked);
}

#[tokio::test]
async fn an_end_in_the_middle_of_long_work_is_told_with_its_cause() {
    let host = Host::new();
    for (order, code, word) in [("report exit", 3, ""), ("long panic", 1, "asked to panic at work")] {
        let (_folder, started) = start_long(&host, None, CONTRACT.exit_max).await;
        let seen = long(&started, order, None).await;
        let Err(LongCallError::Ended(ended)) = seen.result else {
            panic!("{order}: {:?}", seen.result);
        };
        assert_eq!(ended.reason, EndReason::ByItself, "{order}: {ended:?}");
        assert_eq!(ended.status.and_then(|status| status.code()), Some(code), "{order}: {ended:?}");
        assert!(ended.said.contains(word), "{order}: {ended:?}");
        drop(started);
        host.assert_empty(order);
    }
}

/// Nobody waits for the work any more, and its panic still ends the module: it may have left a value half changed.
#[tokio::test]
async fn a_panic_of_cancelled_work_ends_the_module() {
    let host = Host::new();
    let (_folder, started) = start_long(&host, None, CONTRACT.exit_max).await;
    let seen = long(&started, "long panic-late", Some(1)).await;
    let ended = told_end(&started, seen).await;
    assert_eq!(ended.reason, EndReason::ByItself, "{ended:?}");
    assert_eq!(ended.status.and_then(|status| status.code()), Some(1), "{ended:?}");
    assert!(ended.said.contains("asked to panic at work"), "{ended:?}");
    drop(started);
    host.assert_empty("a module that panicked after a cancel");
}

#[tokio::test]
async fn a_second_long_call_is_refused_and_the_first_goes_on() {
    let host = Host::new();
    let (_folder, started) = start_long(&host, None, CONTRACT.exit_max).await;
    let second = async {
        // the first one was polled before this one
        let cx = CallContext::local();
        let act = Trialled::act(&started.client, &cx, "pid".to_owned());
        let refused = started.running.long_call("act", LONG_LIMIT, &started.client, act, std::future::pending(), |_| {});
        assert!(matches!(refused.await, Err(LongCallError::Busy)), "two long calls at once");
        assert!(act_beside(&started).await, "a short call goes on beside the long one");
    };
    let (first, ()) = tokio::join!(long(&started, "report for-ever", Some(2)), second);
    assert!(matches!(first.result, Err(LongCallError::Cancelled)), "{:?}", first.result);
    assert_eq!(end(started).await.reason, EndReason::Asked);
}

/// A short call while a long one runs.
async fn act_beside(started: &Started<TrialClient>) -> bool {
    let cx = CallContext::local();
    let ping = Trialled::ping(&started.client, &cx, 7);
    started.running.call("ping", HANG_MAX, ping).await.expect("it runs").expect("an answer") == 7
}

/// A cancel is a request: work that stops at it leaves the module as it was, and any other ends the module.
#[tokio::test]
async fn work_that_ignores_its_cancel_ends_the_module() {
    let host = Host::new();
    let (_folder, started) = start_long(&host, None, CONTRACT.exit_max).await;
    let seen = long(&started, "long careful", Some(1)).await;
    assert!(matches!(seen.result, Err(LongCallError::Cancelled)), "{:?}", seen.result);
    assert!(act(&started, "pid").await);
    assert_eq!(end(started).await.reason, EndReason::Asked);

    let ignored = EndReason::IgnoredCancel { call: "act", limit: STAYS_LIMIT };
    for (mode, order, reason) in [
        (None, "long deaf", ignored.clone()),
        // the work stops, and the module does not say so
        (Some(Mode::SettledSilent), "long careful", ignored),
        (Some(Mode::SettledRefused), "long careful", EndReason::Unsettled { call: "act" }),
    ] {
        let (_folder, started) = start_long(&host, mode, STAYS_LIMIT).await;
        let seen = long(&started, order, Some(1)).await;
        let ended = told_end(&started, seen).await;
        assert_eq!(ended.reason, reason, "{mode:?} {order}: {ended:?}");
        drop(started);
        host.assert_empty(order);
    }
}

/// How the module ended after the cancelled call `seen`. The cancel may be told at once, and the end by the next call.
async fn told_end(started: &Started<TrialClient>, seen: Long) -> Box<Ended> {
    match seen.result {
        Err(LongCallError::Ended(ended)) => ended,
        Err(LongCallError::Cancelled) => gone(started).await,
        result => panic!("{result:?}"),
    }
}

/// Calls until the module is ended, and gives how.
async fn gone(started: &Started<TrialClient>) -> Box<Ended> {
    let cx = CallContext::local();
    let ended = async {
        loop {
            let ping = Trialled::ping(&started.client, &cx, 7);
            if let Err(ended) = started.running.call("ping", HANG_MAX, ping).await {
                return ended;
            }
            sleep(POLL).await;
        }
    };
    timeout(HANG_MAX, ended).await.expect("the host ends it")
}

/// The most the host's memory may grow by while a module sends [FLOOD_MESSAGES] messages: the buffers of the link and what the
/// allocator keeps, and less than 20 bytes a message.
#[cfg(target_os = "linux")]
const GROWTH_MAX: u64 = 32 << 20;
/// The messages of a flood that are measured.
#[cfg(target_os = "linux")]
const FLOOD_MESSAGES: u64 = 2_000_000;

/// The bytes of this process in memory.
#[cfg(target_os = "linux")]
fn resident() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").expect("the kernel tells it");
    let line = status.lines().find_map(|line| line.strip_prefix("VmRSS:")).expect("its line");
    let kib = line.trim().trim_end_matches(" kB").parse::<u64>().expect("a number");
    kib << 10
}

/// How much the memory of this process grows while a flooding module sends [FLOOD_MESSAGES] messages, after the first ones.
#[cfg(target_os = "linux")]
async fn growth(started: &Started<TrialClient>) -> u64 {
    // standard error keeps the last marks alone
    let sent = || {
        let said = started.running.said();
        let marks = said.lines().filter_map(|line| line.strip_prefix("sent ")?.parse::<u64>().ok());
        marks.max().unwrap_or(0)
    };
    let reach = async |mark: u64| {
        while sent() < mark {
            sleep(POLL).await;
        }
    };
    timeout(HANG_MAX, reach(1)).await.expect("the flood begins");
    let (first, before) = (sent(), resident());
    timeout(HANG_MAX * 3, reach(first + FLOOD_MESSAGES)).await.expect("the flood goes on");
    resident().saturating_sub(before)
}

/// The memory the host takes more while the module does the flooding `order`. `more` is sent to it meanwhile.
#[cfg(target_os = "linux")]
async fn growth_by(started: &Started<TrialClient>, order: &str, more: &[String]) -> u64 {
    let cx = CallContext::local();
    let send = |order: String| Trialled::act(&started.client, &cx, order);
    let more = async {
        let mut calls: Vec<_> = more.iter().map(|order| Box::pin(send(order.clone()))).collect();
        std::future::poll_fn(|cx| {
            for call in &mut calls {
                assert!(call.as_mut().poll(cx).is_pending(), "the module's thread is blocked, and it answered");
            }
            std::task::Poll::<()>::Pending
        })
        .await;
    };
    tokio::select! {
        biased;
        answer = send(order.to_owned()) => panic!("{order} has no end, and {answer:?}"),
        () = more => unreachable!("it waits for good"),
        grown = growth(started) => grown,
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn answers_nobody_asked_for_take_no_memory_of_the_host() {
    let host = Host::new();
    let (_folder, started) = start_long(&host, None, STAYS_LIMIT).await;
    let grown = growth_by(&started, "events", &[]).await;
    assert!(grown < GROWTH_MAX, "{grown} bytes more");
}

/// Nobody reads the open stream `progress`. Events without data can't be dropped, so the client ends the link at its limit and
/// says why.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn events_of_an_unread_stream_end_the_link_with_the_reason() {
    let host = Host::new();
    let (_folder, started) = start_long(&host, None, STAYS_LIMIT).await;
    let cx = CallContext::local();
    let level = Trialled::module(&started.client);
    let unread = eventfull_module_api::Module::progress(&level, &cx).await.expect("the stream opens");
    let mut events = started.client.cmd.connection_events();
    let before = resident();
    let answer = Trialled::act(&started.client, &cx, "sidebands".to_owned()).await;
    let grown = resident().saturating_sub(before);
    assert!(answer.is_err(), "the flood has no end, and {answer:?}");
    assert!(grown < GROWTH_MAX, "{grown} bytes more");
    let ended = timeout(HANG_MAX, events.recv()).await.expect("the end is told").expect("the events are open");
    let ConnectionEvent::Disconnected { reason, reconnecting: false } = ended else {
        panic!("{ended:?}");
    };
    let flooded = matches!(&reason, GapReason::DeviceOverrun(Some(Overrun::StreamFlood { .. })));
    assert!(flooded, "{reason:?}");
    drop(unread);
}

/// The module reads nothing, so the client waits in a write. Meanwhile each loopback answer goes into a queue without a limit that
/// only the waiting half empties: `mpsc::unbounded_channel` in wire_weaver_client's `event_loop/core.rs`.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn loopback_answers_nobody_asked_for_take_no_memory_of_the_host() {
    let host = Host::new();
    let (_folder, started) = start_long(&host, None, STAYS_LIMIT).await;
    // more than the kit takes in while its server is blocked: 8 MiB, and what the pipe holds
    let long = vec!["x".repeat(3 << 20); 5];
    let grown = growth_by(&started, "echoes", &long).await;
    assert!(grown < GROWTH_MAX, "{grown} bytes more");
}

/// A session of its own takes a child out of the module's process group. Where the system can't refuse that,
/// [Started::open] says that a child may live on.
#[cfg(unix)]
#[tokio::test]
async fn a_child_in_a_session_of_its_own_is_gone_or_named_as_open() {
    use rustix::process::{Pid, Signal, kill_process};

    let host = Host::new();
    let (folder, _) = install_serving();
    let started = host.start(folder.path()).await.expect("it starts");
    assert_closed(&started.open);
    let open = started.open.clone();
    let cx = CallContext::local();
    let act = Trialled::act(&started.client, &cx, "child-setsid".to_owned());
    let alone = started.running.call("act", HANG_MAX, act).await.expect("it runs").expect("an answer");
    let ended = end(started).await;
    assert_eq!(ended.reason, EndReason::Asked);
    host.assert_empty("a module with a child of its own");
    assert_eq!(alone, !filtered(), "whether a child was started");
    if !alone {
        return;
    }
    let id = process_id(&ended.said, "child").expect("the child's process id");
    if open.contains(&OpenPart::Detached) {
        let pid = i32::try_from(id).ok().and_then(Pid::from_raw).expect("a process id");
        match kill_process(pid, Signal::KILL) {
            // it may be gone all the same
            Ok(()) | Err(_) => {}
        }
    }
    assert_gone(id, "the child in a session of its own").await;
}

/// The files of `folder` in this crate with their names, in order.
fn seeds(folder: &str) -> Vec<(String, Vec<u8>)> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join(folder);
    let mut seeds: Vec<_> = std::fs::read_dir(&folder)
        .expect("the seeds folder")
        .map(|entry| entry.expect("an entry").path())
        .collect();
    seeds.sort();
    assert!(!seeds.is_empty(), "no seed in {folder:?}");
    let named = |seed: PathBuf| {
        let name = seed.file_name().expect("a seed has a name").to_string_lossy().into_owned();
        (name, std::fs::read(seed).expect("a seed"))
    };
    seeds.into_iter().map(named).collect()
}

/// A seed past the end of what the module sends would replay the honest module. `raw-*` are the bytes themselves.
fn assert_edited(seed: &str, edits: usize) {
    let edited = !seed.starts_with("raw-") && !seed.starts_with("honest");
    assert_eq!(edits > 0, edited, "{seed}: {edits} edits done");
}

/// The last bytes of the honest module that are of its long calls alone, and up to 16 past the end.
const LONG_BYTES: u16 = 64;
/// What comes of the honest shape.
const HONEST_SETTINGS: Settings = Settings {
    shape: true,
    models: 1,
    merged: 2,
    entries: 4,
    written: 6,
    edits: 0,
};
/// What comes of the honest module.
const HONEST_ANSWERS: Answers = Answers { linked: true, honest: true, answered: 8, right: 8, edits: 0 };

/// The fuzz target `module-shape` over its seeds.
#[test]
fn every_seed_of_a_shape_is_read_or_refused() {
    for (seed, input) in seeds("seeds-shape") {
        let seen = settings(&input);
        assert_edited(&seed, seen.edits);
        assert!(!seed.starts_with("raw-") || !seen.shape, "{seed}: {seen:?}");
        if seed.starts_with("honest") {
            assert_eq!(seen, HONEST_SETTINGS, "{seed}");
        }
    }
}

/// The fuzz target `module-answers` over its seeds.
#[test]
fn every_seed_of_answers_ends_with_an_answer_or_an_error() {
    for (seed, input) in seeds("seeds-answers") {
        let seen = answers(&input).unwrap_or_else(|hang| panic!("{seed}: {hang}"));
        assert_edited(&seed, seen.edits);
        assert!(!seed.starts_with("raw-") || !seen.linked, "{seed}: {seen:?}");
        // what comes before the end is honest, so an answer is the right one or none
        if seed.starts_with("cut-") || seed.starts_with("silent-") {
            assert_eq!((seen.right, seen.honest), (seen.answered, seen.linked), "{seed}: {seen:?}");
        }
        if seed.starts_with("honest") {
            assert_eq!(seen, HONEST_ANSWERS, "{seed}");
        }
    }
}

/// Without this, a target that never gets past the first byte would look fine.
#[test]
fn an_input_without_edits_is_the_honest_module() {
    for honest in [&[][..], &[0], &[2]] {
        assert_eq!(answers(honest), Ok(HONEST_ANSWERS));
        assert_eq!(settings(honest), HONEST_SETTINGS);
    }
    // the bytes themselves, and none
    for nothing in [&[1][..], &[3]] {
        assert_eq!(answers(nothing), Ok(Answers::default()));
        assert_eq!(settings(nothing), Settings::default());
    }
}

#[test]
fn an_edit_changes_what_the_module_says() {
    // nothing comes after byte 0
    let ended = [0, 0, 0, 3, 0];
    let nothing = Answers { edits: 1, ..Answers::default() };
    assert_eq!(answers(&ended), Ok(nothing));
    assert_eq!(settings(&ended), Settings { edits: 1, ..Settings::default() });
    // the first byte of the answer to the preamble is another
    assert_eq!(answers(&[0, 0, 0, 0, b'X']), Ok(nothing));
}

/// The link has no checksum, so another byte in the 1000 of `fill` is an answer, and not the right one.
#[test]
fn a_wrong_answer_is_not_counted_as_right() {
    let wrong = (1000..20_000_u16).step_by(500).any(|at| {
        let [low, high] = at.to_le_bytes();
        answers(&[0, low, high, 0, b'X']).is_ok_and(|seen| (seen.answered, seen.right) == (8, 7))
    });
    assert!(wrong, "no byte of an answer was changed");
}

/// The long calls come last, so their reports are in the last bytes. Whatever a changed byte does to them, the calls end, and
/// [answers] itself looks that no report is shown as it must not be.
#[test]
fn the_reports_of_long_work_can_be_changed() {
    let changed = |at: u16| {
        let [low, high] = at.to_le_bytes();
        // an escape character
        answers(&[0, low, high, 0, 0x1B]).unwrap_or_else(|hang| panic!("byte {at}: {hang}"))
    };
    let end = (0..u16::MAX).step_by(16).find(|at| changed(*at).edits == 0).expect("the module says less");
    let wrong = (end.saturating_sub(LONG_BYTES)..end).any(|at| {
        let seen = changed(at);
        (seen.answered, seen.right) == (8, 7)
    });
    assert!(wrong, "no byte of a report was changed");
}
