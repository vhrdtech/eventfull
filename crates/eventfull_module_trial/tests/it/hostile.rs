//! Modules that misbehave (MOD-7).

use std::path::{Path, PathBuf};
use std::time::Duration;

use eventfull_module::write_shape_file;
use eventfull_module_api::Contract;
use eventfull_module_host::{
    AllowList, AllowedModule, EndReason, Ended, ModuleFolder, OpenPart, Place, Relay, SAID_MAX, Standing, StartError, Started, Starter,
    find, start,
};
pub use eventfull_module_trial::Mode;
use eventfull_module_trial::{Answers, Settings, TrialClient, answers, connect, settings, shape};
use eventfull_module_trial_api::{CONTRACT, Trialled};
use exact_units::Bytes;
use tempfile::TempDir;
use tokio::time::{sleep, timeout};
use wire_weaver::CallContext;

use crate::support::{HANG_MAX, HOSTILE, RELAY, TRIAL, connected, install};

/// The most memory a module gets here.
const MEMORY_MAX: Bytes<u64> = Bytes::new(512 << 20);
/// An order for more memory than that, in MiB.
const ALLOCATE: &str = "allocate 1024";
/// The limit of a call that never ends.
const CALL_LIMIT: Duration = Duration::from_millis(300);
/// The limit of a start that never ends: long enough for the program to write its process id on a busy PC.
const START_LIMIT: Duration = Duration::from_secs(10);
/// How long a module may take to end where it is known to stay.
const STAYS_LIMIT: Duration = Duration::from_millis(300);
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
        let starter = Starter {
            relay: Relay { program: RELAY.into(), command: "relay".into() },
            work: self.work.path().to_owned(),
            memory_max: MEMORY_MAX,
            start_max,
        };
        let module = allowed(folder);
        timeout(HANG_MAX * 2, start(&module, contract, &starter, connect))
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

/// The only module of `folder`, found and allowed.
fn allowed(folder: &Path) -> AllowedModule {
    let mut found = find(&[ModuleFolder { path: folder.to_owned(), place: Place::Person }]);
    assert_eq!(found.len(), 1, "{found:?}");
    let file = found.remove(0).module.expect("its files are fine");
    let mut list = AllowList::default();
    list.allow(&file);
    match list.standing(&file) {
        Standing::Allowed(module) => *module,
        standing => panic!("just allowed, and {standing:?}"),
    }
}

/// What Linux closes to a module that asks for nothing: all but file details and scheduling. It takes the filter of system
/// calls, which only these processors have, and Landlock 6.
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
    OpenPart::SharedMemory,
    OpenPart::Keys,
    OpenPart::Devices,
    OpenPart::Memory,
    OpenPart::Detached,
];
/// Nothing is promised elsewhere. On Windows a child started before the job object applies escapes its limits, so a hostile
/// module can get past both the limit on memory and the end of its children.
#[cfg(not(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64"))))]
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

/// Whether a module can start no other program here: Linux closes [OpenPart::Detached] by refusing every new process.
fn child_refused() -> bool {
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
        (Does::Order("hang"), Stage::Call, late("act", CALL_LIMIT)),
        (Does::Order("block"), Stage::Call, late("act", CALL_LIMIT)),
        (Does::Order("crash"), Stage::Call, EndReason::ByItself),
        (Does::Order("panic"), Stage::Call, EndReason::ByItself),
        (Does::Order("exit"), Stage::Call, EndReason::ByItself),
        // it ends only once it has a child
        if child_refused() {
            (Does::Order("exit-with-child"), Stage::End, EndReason::Asked)
        } else {
            (Does::Order("exit-with-child"), Stage::Call, EndReason::ByItself)
        },
        (Does::Order("child"), Stage::End, EndReason::Asked),
        (Does::Order("ignore-close"), Stage::End, EndReason::Killed),
    ]
}

/// Starts the module, has it do `does` and ends it.
async fn see(host: &Host, does: Does) -> (Stage, Ended) {
    let ((folder, _), order) = match does {
        Does::Before(mode) => (install_hostile(mode), None),
        Does::Order(order) => (install_serving(), Some(order)),
    };
    let start_max = if matches!(does, Does::Before(Mode::Silent)) {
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
async fn use_it(mut started: Started<TrialClient>, order: Option<&str>) -> (Stage, Ended) {
    let cx = CallContext::local();
    for order in std::iter::once("pid").chain(order) {
        let limit = if matches!(order, "hang" | "block") { CALL_LIMIT } else { HANG_MAX };
        let act = Trialled::act(&started.client, &cx, order.to_owned());
        match started.running.call("act", limit, act).await {
            Ok(answer) => {
                let refused = child_refused() && matches!(order, "child" | "exit-with-child");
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
    let mut honest = host.start(folder.path()).await.expect("the host still starts an honest module");
    let cx = CallContext::local();
    let ping = Trialled::ping(&honest.client, &cx, 7);
    assert_eq!(honest.running.call("ping", HANG_MAX, ping).await.expect("it runs").expect("an answer"), 7);
    assert_eq!(end(honest).await.reason, EndReason::Asked);
    host.assert_empty("an honest module");
}

/// The job object works on a module that starts its child only when asked, long after the job applies. This is no proof against
/// a hostile module, which can start one before: [Started::open] names both parts for that.
#[cfg(windows)]
#[tokio::test]
async fn the_job_limits_memory_and_ends_children_of_a_module_that_does_not_race_it() {
    let host = Host::new();
    let (folder, _) = install_serving();
    let mut started = host.start(folder.path()).await.expect("it starts");
    let cx = CallContext::local();
    for (order, works) in [("child", true), (ALLOCATE, false)] {
        let act = Trialled::act(&started.client, &cx, order.to_owned());
        let worked = started.running.call("act", HANG_MAX, act).await.expect("it runs").expect("an answer");
        assert_eq!(worked, works, "whether {order} worked");
    }
    let ended = end(started).await;
    let id = process_id(&ended.said, "child").expect("the child's process id");
    assert_gone(id, "the child of a module that does not race the job").await;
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
/// The children here are started only when asked: on Windows that says nothing of one started before the job applies.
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
        if !child_refused() && matches!(does, Does::Order("child" | "exit-with-child")) {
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
    let mut started = host.start(folder.path()).await.expect("it starts");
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
    // Windows opens no socket in a program that does not know where the system is
    let variables: Vec<_> = ended
        .said
        .split("variable ")
        .skip(1)
        .filter(|rest| !cfg!(windows) || !rest.to_lowercase().starts_with("systemroot"))
        .collect();
    assert!(variables.is_empty(), "{variables:?}");
}

/// A session of its own takes a child out of the module's process group. Where the system can't refuse that,
/// [Started::open] says that a child may live on.
#[cfg(unix)]
#[tokio::test]
async fn a_child_in_a_session_of_its_own_is_gone_or_named_as_open() {
    use rustix::process::{Pid, Signal, kill_process};

    let host = Host::new();
    let (folder, _) = install_serving();
    let mut started = host.start(folder.path()).await.expect("it starts");
    assert_closed(&started.open);
    let open = started.open.clone();
    let cx = CallContext::local();
    let act = Trialled::act(&started.client, &cx, "child-setsid".to_owned());
    let alone = started.running.call("act", HANG_MAX, act).await.expect("it runs").expect("an answer");
    let ended = end(started).await;
    assert_eq!(ended.reason, EndReason::Asked);
    host.assert_empty("a module with a child of its own");
    assert_eq!(alone, !child_refused(), "whether a child was started");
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

/// What comes of the honest shape.
const HONEST_SETTINGS: Settings = Settings { shape: true, models: 1, merged: 2, edits: 0 };
/// What comes of the honest module.
const HONEST_ANSWERS: Answers = Answers { linked: true, honest: true, answered: 3, right: 3, edits: 0 };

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
    let wrong = (1200..1500_u16).step_by(50).any(|at| {
        let [low, high] = at.to_le_bytes();
        answers(&[0, low, high, 0, b'X']).is_ok_and(|seen| (seen.answered, seen.right) == (3, 2))
    });
    assert!(wrong, "no byte of an answer was changed");
}
