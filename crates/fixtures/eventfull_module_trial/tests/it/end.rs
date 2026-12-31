//! Time limits and the end of a module (MOD-4).

use std::convert::Infallible;
use std::future::pending;
use std::path::PathBuf;
use std::time::Duration;

use eventfull_module_host::{EndReason, Grants, LongCallError, OpenPart, Running, Started, closes_files};
use eventfull_module_trial::{TrialClient, shape};
use eventfull_module_trial_api::Trialled;
use exact_units::{Bytes, Millis};
use tokio::sync::Notify;
use wire_weaver::CallContext;

use crate::start::{Bench, act, end};
use crate::support::{HANG_MAX, HOSTILE, TRIAL, granted};

/// The limit of a call that is meant to be too slow.
const SHORT: Duration = Duration::from_millis(200);
/// The time between two looks at something the system gives no event for.
const LOOK_AGAIN: Duration = Duration::from_millis(5);

/// Waits until `done`, named `what` when it never comes.
async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let waited = tokio::time::timeout(HANG_MAX, async {
        while !done() {
            tokio::time::sleep(LOOK_AGAIN).await;
        }
    });
    assert!(waited.await.is_ok(), "{what}");
}

/// The process id the module wrote after `word`, once it came.
async fn id_after(running: &Running, word: &str) -> u32 {
    let find = || running.said().lines().find_map(|line| line.strip_prefix(word)?.strip_prefix(' ')?.parse().ok());
    until(&format!("{word} and its id on standard error"), || find().is_some()).await;
    find().expect("found before")
}

/// Whether a process of this id is there, one that ended and was not waited for included.
#[cfg(unix)]
fn is_there(id: u32) -> bool {
    let id = i32::try_from(id).ok().and_then(rustix::process::Pid::from_raw).expect("a process id");
    rustix::process::test_kill_process(id).is_ok()
}

/// Whether a process of this id is there.
#[cfg(windows)]
fn is_there(id: u32) -> bool {
    let listed = std::process::Command::new("tasklist")
        .args(["/NH", "/FO", "CSV", "/FI", &format!("PID eq {id}")])
        .output()
        .expect("the list of processes");
    String::from_utf8_lossy(&listed.stdout).contains(&format!("\"{id}\""))
}

/// Whether this system lets a module start a process at all. Where Linux refuses it, no child can leave the module.
fn may_have_child(open: &[OpenPart]) -> bool {
    !cfg!(target_os = "linux") || open.contains(&OpenPart::Detached)
}

/// Asks for a child process, and gives its id where the system lets the module have one.
async fn child(client: &TrialClient, running: &Running, open: &[OpenPart]) -> Option<u32> {
    let started = act(client, "child").await;
    assert_eq!(started, may_have_child(open), "{open:?}");
    if started { Some(id_after(running, "child").await) } else { None }
}

#[tokio::test]
async fn an_honest_module_ends_by_itself_when_asked() {
    let bench = Bench::new(TRIAL, None, &shape());
    let Started { client, running, .. } = bench.start().await.expect("it starts");
    assert_eq!(bench.left().len(), 1);
    drop(client);
    let ended = end(running).await;
    assert_eq!(ended.reason, EndReason::Asked);
    assert!(ended.status.is_some_and(|status| status.success()), "{ended:?}");
    assert_eq!(bench.left(), Vec::<PathBuf>::new(), "its folders are gone");
}

/// A module that had the app's end of another one's input would keep that one running past its end.
#[tokio::test]
async fn modules_started_at_once_do_not_hold_the_input_of_each_other() {
    let bench = Bench::new(TRIAL, None, &shape());
    let started = tokio::join!(bench.start(), bench.start(), bench.start(), bench.start());
    let mut modules: Vec<_> = [started.0, started.1, started.2, started.3]
        .into_iter()
        .map(|started| started.expect("it starts"))
        .collect();
    while let Some(Started { client, running, .. }) = modules.pop() {
        drop(client);
        assert_eq!(end(running).await.reason, EndReason::Asked, "with {} others running", modules.len());
        // the others still run, or they could hold nothing
        for Started { client, running, .. } in &mut modules {
            let cx = CallContext::local();
            let answer = running.call("ping", HANG_MAX, Trialled::ping(client, &cx, 7)).await.expect("it runs");
            assert_eq!(answer.expect("an answer"), 7);
        }
    }
}

#[tokio::test]
async fn a_client_that_is_kept_does_not_hold_up_the_end() {
    let bench = Bench::new(TRIAL, None, &shape());
    let Started { client, running, .. } = bench.start().await.expect("it starts");
    assert_eq!(end(running).await.reason, EndReason::Asked);
    let answer = tokio::time::timeout(HANG_MAX, Trialled::ping(&client, &CallContext::local(), 1)).await;
    assert!(answer.expect("a call after the end fails at once").is_err());
}

#[tokio::test]
async fn a_module_that_ignores_its_closed_input_is_killed() {
    let bench = Bench::new(HOSTILE, None, &shape());
    let Started { client, running, .. } = bench.start().await.expect("it starts");
    assert!(act(&client, "ignore-close").await);
    assert!(act(&client, "pid").await);
    let module = id_after(&running, "module").await;
    drop(client);
    let ended = end(running).await;
    assert_eq!(ended.reason, EndReason::Killed);
    // Windows has no status for it, and must not give one that reads as a success
    assert_eq!(
        ended.status.map(|status| status.success()),
        if cfg!(windows) { None } else { Some(false) },
        "{ended:?}"
    );
    until("the module is gone", || !is_there(module)).await;
    assert_eq!(bench.left(), Vec::<PathBuf>::new());
}

#[tokio::test]
async fn a_call_out_of_time_ends_the_module_and_names_the_call() {
    for order in ["hang", "block"] {
        let bench = Bench::new(HOSTILE, None, &shape());
        let Started { client, running, .. } = bench.start().await.expect("it starts");
        let cx = CallContext::local();
        let ended = running.call("act", SHORT, Trialled::act(&client, &cx, order.into())).await;
        let ended = ended.expect_err("it never answers");
        let reason = EndReason::OutOfTime { call: "act", limit: SHORT };
        assert_eq!(ended.reason, reason, "{order}");
        assert_eq!(ended.to_string(), "the module did not answer act within 200 ms and was ended");
        assert_eq!(bench.left(), Vec::<PathBuf>::new(), "{order}");
        // nothing can be called any more, and the end stays the same
        let again = running.call("ping", HANG_MAX, async { Ok::<_, Infallible>(()) }).await.expect_err("it is gone");
        assert_eq!(again.reason, reason);
        assert_eq!(end(running).await.reason, reason);
    }
}

#[tokio::test]
async fn an_exit_during_a_call_ends_the_wait() {
    let bench = Bench::new(HOSTILE, None, &shape());
    let Started { client, running, .. } = bench.start().await.expect("it starts");
    let cx = CallContext::local();
    let exit = running.call("act", HANG_MAX, Trialled::act(&client, &cx, "exit".into()));
    let ended = exit.await.expect_err("it ended");
    assert_eq!(ended.reason, EndReason::ByItself);
    assert_eq!(ended.status.and_then(|status| status.code()), Some(3));
}

/// A module may answer its last call and end at once, as after the safe stop of a contract.
#[tokio::test]
async fn a_good_answer_is_kept_when_the_module_ends_right_after_it() {
    let bench = Bench::new(HOSTILE, None, &shape());
    let Started { client, running, .. } = bench.start().await.expect("it starts");
    assert!(act(&client, "pid").await);
    let module = id_after(&running, "module").await;
    let answer = running.call("stop", HANG_MAX, async {
        let exit = Trialled::act(&client, &CallContext::local(), "exit".into()).await;
        assert!(exit.is_err(), "{exit:?}");
        until("the module is gone", || !is_there(module)).await;
        Ok::<_, Infallible>(7)
    });
    assert_eq!(answer.await.expect("it answered first"), Ok(7));
    // and the end is told by what comes after
    let ended = running.call("ping", HANG_MAX, Trialled::ping(&client, &CallContext::local(), 1)).await;
    assert_eq!(ended.expect_err("it is gone").reason, EndReason::ByItself);
}

/// The client lets go of the link by itself after a message it can't read. Dropped here, it does the same.
#[tokio::test]
async fn a_client_that_let_go_of_the_link_ends_the_module() {
    let bench = Bench::new(HOSTILE, None, &shape());
    let Started { client, running, .. } = bench.start().await.expect("it starts");
    assert!(act(&client, "ignore-close").await);
    drop(client);
    // the client's own task lets go a moment after the drop
    let mut told = false;
    let ended = tokio::time::timeout(HANG_MAX, async {
        loop {
            match running.call("ping", HANG_MAX, async { Err::<(), _>("no link") }).await {
                Ok(answer) => {
                    assert_eq!(answer, Err("no link"));
                    told = true;
                }
                Err(ended) => break ended,
            }
            tokio::time::sleep(LOOK_AGAIN).await;
        }
    });
    assert_eq!(ended.await.expect("the calls do not fail for ever").reason, EndReason::LinkLost);
    assert!(told, "the client's error came first");
    assert_eq!(end(running).await.reason, EndReason::LinkLost);
    assert_eq!(bench.left(), Vec::<PathBuf>::new());
}

#[tokio::test]
async fn a_crash_before_the_end_is_not_taken_for_an_answer_to_it() {
    let bench = Bench::new(HOSTILE, None, &shape());
    let Started { client, running, .. } = bench.start().await.expect("it starts");
    assert!(act(&client, "pid").await);
    let module = id_after(&running, "module").await;
    let crash = Trialled::act(&client, &CallContext::local(), "crash".into()).await;
    assert!(crash.is_err(), "{crash:?}");
    until("the module is gone", || !is_there(module)).await;
    until("its folders are gone", || bench.left().is_empty()).await;
    assert_eq!(end(running).await.reason, EndReason::ByItself);
}

#[tokio::test]
async fn a_call_the_caller_gives_up_leaves_the_module_running() {
    let bench = Bench::new(HOSTILE, None, &shape());
    let Started { client, running, .. } = bench.start().await.expect("it starts");
    let cx = CallContext::local();
    {
        let call = running.call("act", HANG_MAX, Trialled::act(&client, &cx, "hang".into()));
        assert!(tokio::time::timeout(SHORT, call).await.is_err(), "given up before its limit");
    }
    assert!(act(&client, "pid").await);
    let module = id_after(&running, "module").await;
    assert!(is_there(module));
    drop(client);
    end(running).await;
}

#[tokio::test]
async fn a_child_left_running_is_gone_after_the_end() {
    let bench = Bench::new(HOSTILE, None, &shape());
    let Started { client, running, open, .. } = bench.start().await.expect("it starts");
    let child = child(&client, &running, &open).await;
    assert!(child.is_none_or(is_there));
    drop(client);
    end(running).await;
    until("the child is gone", || !child.is_some_and(is_there)).await;
    assert_eq!(bench.left(), Vec::<PathBuf>::new());
}

#[tokio::test]
async fn a_child_that_holds_standard_error_open_does_not_hold_up_the_end() {
    let bench = Bench::new(HOSTILE, None, &shape());
    let Started { client, running, open, .. } = bench.start().await.expect("it starts");
    if !may_have_child(&open) {
        assert!(!act(&client, "exit-with-child").await, "it stays without its child");
        return;
    }
    let cx = CallContext::local();
    let exit = running.call("act", HANG_MAX, Trialled::act(&client, &cx, "exit-with-child".into()));
    let ended = tokio::time::timeout(HANG_MAX, exit).await.expect("no hang").expect_err("it ended");
    assert_eq!(ended.reason, EndReason::ByItself);
    assert!(ended.status.is_some_and(|status| status.success()), "{ended:?}");
    let child = id_after(&running, "child").await;
    until("the child is gone", || !is_there(child)).await;
}

/// The child left the module's group, so it lives on and still holds standard error: the end comes all the same.
#[cfg(unix)]
#[tokio::test]
async fn a_child_in_a_session_of_its_own_does_not_hold_up_the_end() {
    let bench = Bench::new(HOSTILE, None, &shape());
    let Started { client, running, open, .. } = bench.start().await.expect("it starts");
    // a child may live on only where the host says so
    assert_eq!(act(&client, "child-setsid").await, open.contains(&OpenPart::Detached), "{open:?}");
    if !open.contains(&OpenPart::Detached) {
        return;
    }
    let child = id_after(&running, "child").await;
    drop(client);
    let ended = end(running).await;
    let id = i32::try_from(child).ok().and_then(rustix::process::Pid::from_raw).expect("a process id");
    // the test's own child: nothing else clears it up
    if let Err(error) = rustix::process::kill_process(id, rustix::process::Signal::KILL) {
        assert_eq!(error, rustix::io::Errno::SRCH);
    }
    assert_eq!(ended.reason, EndReason::Asked);
    assert_eq!(bench.left(), Vec::<PathBuf>::new());
}

#[tokio::test]
async fn a_dropped_module_is_killed_with_its_child() {
    let bench = Bench::new(HOSTILE, None, &shape());
    let Started { client, running, open, .. } = bench.start().await.expect("it starts");
    assert!(act(&client, "ignore-close").await);
    assert!(act(&client, "pid").await);
    let module = id_after(&running, "module").await;
    let child = child(&client, &running, &open).await;
    drop(running);
    until("the module and its child are gone", || !is_there(module) && !child.is_some_and(is_there)).await;
    until("its folders are gone", || bench.left().is_empty()).await;
}

#[test]
fn a_drop_outside_a_runtime_kills_too() {
    let bench = Bench::new(HOSTILE, None, &shape());
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("a runtime");
    let (running, module) = runtime.block_on(async {
        let Started { client, running, .. } = bench.start().await.expect("it starts");
        assert!(act(&client, "ignore-close").await);
        assert!(act(&client, "pid").await);
        let module = id_after(&running, "module").await;
        (running, module)
    });
    drop(running);
    wait_until_gone(&bench, module);
    drop(runtime);
}

/// On Windows the runtime waits for the reads of the pipes, which end only with the module.
#[test]
fn a_dropped_runtime_kills_its_modules() {
    let bench = Bench::new(HOSTILE, None, &shape());
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("a runtime");
    let (running, module) = runtime.block_on(async {
        let Started { client, running, .. } = bench.start().await.expect("it starts");
        assert!(act(&client, "ignore-close").await);
        assert!(act(&client, "pid").await);
        let module = id_after(&running, "module").await;
        (running, module)
    });
    let (dropped, seen) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        drop(runtime);
        dropped.send(()).expect("the test waits");
    });
    seen.recv_timeout(HANG_MAX).expect("the runtime does not wait for ever");
    // `running` is still held: only the end of the runtime killed the module
    wait_until_gone(&bench, module);
    drop(running);
}

/// Waits without a runtime until `module` and its folders are gone.
fn wait_until_gone(bench: &Bench, module: u32) {
    let start = std::time::Instant::now();
    while is_there(module) || !bench.left().is_empty() {
        assert!(start.elapsed() < HANG_MAX, "the module is gone");
        std::thread::sleep(LOOK_AGAIN);
    }
}

#[tokio::test]
async fn a_running_module_shows_only_its_name_and_id() {
    let bench = Bench::new(HOSTILE, None, &shape());
    let Started { client, running, .. } = bench.start().await.expect("it starts");
    assert!(act(&client, "pid").await);
    let module = id_after(&running, "module").await;
    let name = bench.program.file_name().expect("a name").to_str().expect("plain text");
    assert_eq!(format!("{running:?}"), format!("Running {{ name: {name:?}, id: {module}, .. }}"));
}

#[tokio::test]
async fn a_long_call_answers_and_shows_its_reports() {
    let bench = Bench::new(TRIAL, None, &shape());
    let Started { client, running, .. } = bench.start().await.expect("it starts");
    let cx = CallContext::local();
    let mut shown = vec![];
    let work = Trialled::work(&client, &cx, 3, Millis::new(1));
    let answer = running.long_call("work", HANG_MAX, &client, work, pending(), |report| shown.push(report.text));
    assert_eq!(answer.await.expect("it runs").expect("an answer"), 3);
    assert!(!shown.is_empty(), "the first report shows at once");
    assert!(shown.iter().all(|text| text.starts_with("Step ") && text.ends_with(" of 3")), "{shown:?}");
}

#[tokio::test]
async fn a_cancelled_long_call_leaves_the_module_and_no_report_to_the_next() {
    let bench = Bench::new(TRIAL, None, &shape());
    let Started { client, running, .. } = bench.start().await.expect("it starts");
    let cx = CallContext::local();
    let reported = Notify::new();
    // it would take minutes
    let work = Trialled::work(&client, &cx, u16::MAX, Millis::new(5));
    let first = running.long_call("work", HANG_MAX, &client, work, reported.notified(), |_| reported.notify_one());
    assert_eq!(first.await.expect_err("cancelled"), LongCallError::Cancelled);
    let mut shown = vec![];
    let work = Trialled::work(&client, &cx, 2, Millis::new(1));
    let second = running.long_call("work", HANG_MAX, &client, work, pending(), |report| shown.push(report.text));
    assert_eq!(second.await.expect("it still runs").expect("an answer"), 2);
    assert!(!shown.is_empty() && shown.iter().all(|text| text.ends_with(" of 2")), "{shown:?}");
}

#[tokio::test]
async fn a_dropped_long_call_leaves_the_module_for_the_next() {
    let bench = Bench::new(TRIAL, None, &shape());
    let Started { client, running, .. } = bench.start().await.expect("it starts");
    let cx = CallContext::local();
    let reported = Notify::new();
    let work = Trialled::work(&client, &cx, u16::MAX, Millis::new(5));
    tokio::select! {
        answer = running.long_call("work", HANG_MAX, &client, work, pending(), |_| reported.notify_one()) => panic!("{answer:?}"),
        () = reported.notified() => {}
    }
    let mut shown = vec![];
    let work = Trialled::work(&client, &cx, 2, Millis::new(1));
    let second = running.long_call("work", HANG_MAX, &client, work, pending(), |report| shown.push(report.text));
    assert_eq!(second.await.expect("it still runs").expect("an answer"), 2);
    assert!(!shown.is_empty() && shown.iter().all(|text| text.ends_with(" of 2")), "{shown:?}");
}

/// Each file is small enough: only the count of them all finds it.
#[tokio::test]
async fn a_module_that_writes_more_than_granted_is_ended() {
    let limit = Bytes::new(8 << 10);
    let bench = Bench::new(HOSTILE, None, &shape());
    let grants = Grants { temporary_files: Some(limit), ..granted() };
    let Started { client, running, .. } = bench.start_with(grants).await.expect("it starts");
    let cx = CallContext::local();
    let ended = running.call("act", HANG_MAX, async {
        for name in ["write a", "write b", "write c"] {
            // the last answer may already be lost with the module
            drop(Trialled::act(&client, &cx, name.into()).await);
        }
        Trialled::act(&client, &cx, "hang".into()).await
    });
    assert_eq!(ended.await.expect_err("it wrote too much").reason, EndReason::TooMuchWritten { limit });
    assert_eq!(bench.left(), Vec::<PathBuf>::new());
}

#[tokio::test]
async fn a_module_writes_within_its_grant() {
    let bench = Bench::new(HOSTILE, None, &shape());
    let Started { client, running, .. } = bench.start().await.expect("it starts");
    assert!(act(&client, "write a").await);
    drop(client);
    assert_eq!(end(running).await.reason, EndReason::Asked);
}

/// Where the system does not refuse the file, the count ends the module.
#[tokio::test]
async fn a_module_without_the_permission_writes_no_file() {
    let bench = Bench::new(HOSTILE, None, &shape());
    let grants = Grants { temporary_files: None, ..granted() };
    let Started { client, running, .. } = bench.start_with(grants).await.expect("it starts");
    if closes_files() {
        assert!(!act(&client, "write a").await, "refused");
        drop(client);
        assert_eq!(end(running).await.reason, EndReason::Asked);
        return;
    }
    let cx = CallContext::local();
    let ended = running.call("act", HANG_MAX, async {
        drop(Trialled::act(&client, &cx, "write a".into()).await);
        Trialled::act(&client, &cx, "hang".into()).await
    });
    let reason = EndReason::TooMuchWritten { limit: Bytes::new(0) };
    assert_eq!(ended.await.expect_err("it wrote").reason, reason);
}
