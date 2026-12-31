//! The kit: the shape file and the options of a module (MOD-2).

use std::path::Path;
use std::pin::pin;
use std::process::{Output, Stdio};
use std::time::{Duration, Instant};

use eventfull_module::{ShapeFileError, check_shape_file, shape_file_of, write_shape_file};
use eventfull_module_api::{
    Contract, DeviceKind, DeviceOwned, GrantedOwned, Part, PermissionKindOwned, PermissionOwned, REASON_MAX, ReportOwned, SHAPE_MAX, Shape,
    ShapeError, ShapeOwned, Unfit,
};
use eventfull_module_host::client_config;
use eventfull_module_trial::{TrialClient, connect, shape};
use eventfull_module_trial_api::{CONTRACT, Taken, Trialled};
use exact_units::Millis;
use futures_lite::{StreamExt, future};
use shrink_wrap::{DeserializeShrinkWrapOwned, SerializeShrinkWrapOwned};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStderr, Command};
use tokio::task::JoinHandle;
use tokio::time::timeout;
use wire_weaver::CallContext;
use wire_weaver::call::{ErrorKind, ItemStream, item_source};
use wire_weaver::shrink_wrap::tail_bytes::TailBytesOwned;
use wire_weaver_client::WwClient;
use ww_version::WireVersion;

use crate::support::{HANG_MAX, HOSTILE, TRIAL, connected, install, shape_file};

/// The test to copy into a module's own crate: it fails when the shape file beside the built program is missing or out
/// of date. There `program` is `env!("CARGO_BIN_EXE_<program>")` or the program in the folder the
/// module ships from, and `CONTRACT` the constant of its contract.
fn assert_shape_file_in_date(program: &Path, shape: &ShapeOwned) {
    if let Err(error) = check_shape_file(program, shape, &CONTRACT) {
        panic!("{error}");
    }
}

/// `program` run to its end with `args`, its input closed from the start.
async fn output(program: &Path, args: &[&str]) -> Output {
    let run = Command::new(program).args(args).stdin(Stdio::null()).kill_on_drop(true).output();
    timeout(HANG_MAX, run).await.expect("it ends").expect("it runs")
}

/// What a failed run wrote to standard error. Nothing may be on standard output, which belongs to the contract.
fn failure(output: &Output) -> String {
    assert_eq!((output.status.code(), output.stdout.as_slice()), (Some(1), &b""[..]));
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Another shape than the trial module's: the one of an older build.
fn older() -> ShapeOwned {
    ShapeOwned { version: "0.9.0".into(), ..shape() }
}

/// The end of the shape file's path, as an error shows it. The start may be written in another way by the system.
fn shown(program: &Path) -> String {
    let file = shape_file(program);
    let name = file.file_name().expect("a file has a name");
    Path::new("trial").join(name).display().to_string()
}

#[tokio::test]
async fn shape_writes_the_file_a_host_reads_and_says_where() {
    let (_folder, installed) = install("trial", TRIAL);
    let output = output(&installed, &["--shape"]).await;
    assert!(output.status.success(), "{}", output.status);
    assert_eq!(output.stdout, b"");
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains(&shown(&installed)), "{said}");
    let bytes = std::fs::read(shape_file(&installed)).expect("its shape file");
    Shape::read(&bytes).expect("a host takes it");
    assert_eq!(ShapeOwned::from_ww_bytes_owned(&bytes).expect("a shape"), shape());
    assert_shape_file_in_date(&installed, &shape());
}

#[tokio::test]
async fn check_shape_passes_on_the_file_shape_wrote() {
    let (_folder, installed) = install("trial", TRIAL);
    assert!(output(&installed, &["--shape"]).await.status.success());
    let output = output(&installed, &["--check-shape"]).await;
    assert!(output.status.success(), "{}", output.status);
    assert_eq!((output.stdout, output.stderr), (vec![], vec![]));
}

#[tokio::test]
async fn check_shape_fails_on_a_missing_file_and_names_it() {
    let (_folder, installed) = install("trial", TRIAL);
    let said = failure(&output(&installed, &["--check-shape"]).await);
    assert!(said.contains(&shown(&installed)) && said.contains("missing"), "{said}");
}

#[tokio::test]
async fn check_shape_fails_on_a_cut_file_and_names_it() {
    let (_folder, installed) = install("trial", TRIAL);
    let file = write_shape_file(&installed, &shape(), &CONTRACT).expect("the shape file");
    let bytes = std::fs::read(&file).expect("its bytes");
    let half = bytes.get(..bytes.len() / 2).expect("half of them");
    std::fs::write(&file, half).expect("a cut file");
    let said = failure(&output(&installed, &["--check-shape"]).await);
    assert!(said.contains(&shown(&installed)) && said.contains("out of date"), "{said}");
}

#[tokio::test]
async fn check_shape_fails_on_an_older_file_until_shape_writes_it_again() {
    let (_folder, installed) = install("trial", TRIAL);
    write_shape_file(&installed, &older(), &CONTRACT).expect("the shape file of an older build");
    let said = failure(&output(&installed, &["--check-shape"]).await);
    assert!(said.contains(&shown(&installed)) && said.contains("run the program with --shape"), "{said}");
    assert!(output(&installed, &["--shape"]).await.status.success());
    assert!(output(&installed, &["--check-shape"]).await.status.success());
}

#[test]
fn a_file_longer_than_any_shape_is_out_of_date() {
    let (_folder, installed) = install("trial", TRIAL);
    std::fs::write(shape_file(&installed), vec![0; SHAPE_MAX + 2]).expect("a long file");
    let error = check_shape_file(&installed, &shape(), &CONTRACT).expect_err("it is no shape");
    assert!(matches!(error, ShapeFileError::OutOfDate { .. }), "{error}");
}

#[test]
fn the_kit_and_the_host_name_the_same_shape_file() {
    for program in [TRIAL, HOSTILE, "module.exe", "module.v1.2"] {
        assert_eq!(shape_file_of(Path::new(program)), shape_file(Path::new(program)));
    }
}

#[test]
fn a_shape_no_host_would_take_is_not_written() {
    let (_folder, installed) = install("trial", TRIAL);
    let refused = ShapeOwned { label: String::new(), ..shape() };
    let error = write_shape_file(&installed, &refused, &CONTRACT).expect_err("a host refuses it");
    assert!(matches!(error, ShapeFileError::Shape(_)), "{error}");
    assert!(!shape_file(&installed).exists());

    let file = write_shape_file(&installed, &shape(), &CONTRACT).expect("a good one");
    write_shape_file(&installed, &refused, &CONTRACT).expect_err("a host refuses it");
    assert_eq!(file, shape_file(&installed));
    assert_shape_file_in_date(&installed, &shape());
}

/// Shapes that are whole, but that every host refuses to start for the trial contract.
fn unfit() -> [(ShapeOwned, Unfit); 3] {
    let with = |change: fn(&mut ShapeOwned)| {
        let mut shape = shape();
        change(&mut shape);
        shape
    };
    [
        (
            with(|shape| {
                shape.needs.permissions = vec![PermissionOwned {
                    kind: PermissionKindOwned::Device(DeviceOwned { kind: DeviceKind::Serial, label: "Meter".into() }),
                    required: false,
                    reason: "Reads it.".into(),
                }];
            }),
            Unfit::Devices { contract: CONTRACT.id },
        ),
        (
            with(|shape| {
                shape.serves.truncate(1);
                for served in &mut shape.serves {
                    served.contract.crate_id = "another_api".into();
                }
                // an entry that runs a work of the trial contract would be the shape's first fault
                shape.entries.clear();
            }),
            Unfit::NotServed { contract: CONTRACT.id },
        ),
        (
            with(|shape| {
                for served in &mut shape.serves {
                    served.wire = WireVersion::new(9, 0);
                }
            }),
            Unfit::WireLine { module: WireVersion::new(9, 0), app: CONTRACT.wire },
        ),
    ]
}

#[test]
fn a_shape_no_host_would_start_is_not_written_and_fails_the_check() {
    for (refused, why) in unfit() {
        let (_folder, installed) = install("trial", TRIAL);
        let error = write_shape_file(&installed, &refused, &CONTRACT).expect_err("no host starts it");
        assert!(matches!(&error, ShapeFileError::Unfit(found) if *found == why), "{error:?} for {why}");
        assert!(!shape_file(&installed).exists(), "{why}");

        // a file with this shape, byte for byte
        std::fs::write(shape_file(&installed), refused.to_ww_bytes_owned().expect("its bytes")).expect("the file");
        let error = check_shape_file(&installed, &refused, &CONTRACT).expect_err("no host starts it");
        assert!(matches!(&error, ShapeFileError::Unfit(found) if *found == why), "{error:?} for {why}");
    }
}

/// Reasons a person can't be asked with. The trial shape asks for two permissions; the second one has the reason.
fn bad_reasons() -> [(String, ShapeError); 4] {
    let long = REASON_MAX + 1;
    [
        (String::new(), ShapeError::Empty(Part::Reason)),
        (" ".into(), ShapeError::Empty(Part::Reason)),
        ("a".repeat(long), ShapeError::TooLong { part: Part::Reason, len: long, max: REASON_MAX }),
        ("Reads.\nAllow".into(), ShapeError::Text(Part::Reason)),
    ]
}

#[test]
fn a_permission_with_a_bad_reason_is_refused_and_named() {
    for (reason, why) in bad_reasons() {
        let (_folder, installed) = install("trial", TRIAL);
        let mut refused = shape();
        refused.needs.permissions.last_mut().expect("the trial shape asks for something").reason = reason;
        let written = write_shape_file(&installed, &refused, &CONTRACT);
        assert!(!shape_file(&installed).exists(), "{why}");
        // a file with this shape, byte for byte
        std::fs::write(shape_file(&installed), refused.to_ww_bytes_owned().expect("its bytes")).expect("the file");
        let checked = check_shape_file(&installed, &refused, &CONTRACT);
        for error in [written.expect_err("a host refuses it"), checked.expect_err("a host refuses it")] {
            assert!(matches!(&error, ShapeFileError::Shape(found) if *found == why), "{error:?} for {why}");
            let cause = std::error::Error::source(&error).expect("the reason of the refusal").to_string();
            assert!(cause.contains("reason for a permission"), "{cause}");
        }
    }
}

#[test]
fn a_reason_as_long_as_allowed_is_written() {
    let (_folder, installed) = install("trial", TRIAL);
    let mut longest = shape();
    longest.needs.permissions.last_mut().expect("the trial shape asks for something").reason = "a".repeat(REASON_MAX);
    write_shape_file(&installed, &longest, &CONTRACT).expect("a host takes it");
    assert_shape_file_in_date(&installed, &longest);
}

#[test]
fn nothing_is_left_beside_the_program_when_the_file_can_not_be_written() {
    let (_folder, installed) = install("trial", TRIAL);
    // a folder in the place of the file: the rename fails, after the bytes were written beside
    let in_the_way = shape_file(&installed);
    std::fs::create_dir(&in_the_way).expect("a folder");
    std::fs::write(in_the_way.join("kept"), b"").expect("a file in it");
    let error = write_shape_file(&installed, &shape(), &CONTRACT).expect_err("a folder is in the way");
    assert!(matches!(error, ShapeFileError::Io { .. }), "{error}");
    let own = installed.parent().expect("the module's folder");
    assert_eq!(
        std::fs::read_dir(own).expect("the module's folder").count(),
        2,
        "the program and the folder in the way"
    );
}

/// On Windows a file that is open may refuse to be replaced, so the open reader is a Unix test.
#[cfg(unix)]
#[test]
fn a_reader_keeps_the_whole_old_file_while_a_new_one_is_written() {
    use std::io::Read;

    let (_folder, installed) = install("trial", TRIAL);
    let file = write_shape_file(&installed, &older(), &CONTRACT).expect("the older file");
    let whole = std::fs::read(&file).expect("its bytes");
    let mut reader = std::fs::File::open(&file).expect("a reader");
    write_shape_file(&installed, &shape(), &CONTRACT).expect("the new file");
    let mut read = vec![];
    reader.read_to_end(&mut read).expect("the reader goes on");
    assert_eq!(read, whole);
    assert_shape_file_in_date(&installed, &shape());
}

#[tokio::test]
async fn an_unknown_argument_is_refused_by_name() {
    for (args, named) in [
        (&["--serve"][..], "--serve"),
        (&["shape"], "shape"),
        (&["--shape", "--check-shape"], "--check-shape"),
    ] {
        let (_folder, installed) = install("trial", TRIAL);
        let said = failure(&output(&installed, args).await);
        assert!(said.contains(&format!("unexpected argument {named:?}")), "{said}");
        assert!(!shape_file(&installed).exists(), "nothing was done");
    }
}

#[tokio::test]
async fn a_module_whose_input_is_closed_from_the_start_ends() {
    let output = output(Path::new(TRIAL), &[]).await;
    assert!(output.status.success(), "{}", output.status);
    assert_eq!((output.stdout, output.stderr), (vec![], vec![]));
}

/// The input stays open: the module says why it ends, as nobody asked it to.
#[tokio::test]
async fn a_module_that_no_app_opens_ends_with_an_error() {
    for sent in [&b""[..], b"started by hand\n"] {
        let mut child = Command::new(TRIAL)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("the module starts");
        let mut stdin = child.stdin.take().expect("its input");
        stdin.write_all(sent).await.expect("the module reads its input");
        let mut said = BufReader::new(child.stderr.take().expect("its standard error"));
        let (code, text) = ended(&mut child, &mut said).await;
        assert_eq!(code, Some(1), "{text}");
        assert!(text.contains("no app opened the link"), "{text}");
        drop(stdin);
    }
}

/// The hostile module, whose calls go on for as long as asked. The test closes its input and reads its standard error.
struct Module {
    child: Child,
    client: TrialClient,
    /// Carries what the client writes to the module. Aborted, it closes the module's input under the client.
    input: JoinHandle<()>,
    said: BufReader<ChildStderr>,
}

impl Module {
    async fn connected() -> Self {
        let mut child = Command::new(HOSTILE)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("the module starts");
        let mut stdin = child.stdin.take().expect("its input");
        let stdout = child.stdout.take().expect("its output");
        let said = BufReader::new(child.stderr.take().expect("its standard error"));
        let (client_end, mut test_end) = tokio::io::duplex(64 << 10);
        let input = tokio::spawn(async move {
            tokio::io::copy(&mut test_end, &mut stdin).await.expect("the module reads its input");
        });
        let config = client_config(TrialClient::default_config(), &CONTRACT, "hostile", stdout, client_end, HANG_MAX);
        let (mut client, _) = connect(config).await.expect("the module answers");
        // a call must still run when the input closes, so the client does not give it up before
        client.cmd.set_local_timeout(HANG_MAX);
        Self { child, client, input, said }
    }
}

/// Closes the module's input, while the client is still there.
async fn close(input: JoinHandle<()>) {
    input.abort();
    let closed = input.await.expect_err("it carries on until it is stopped");
    assert!(closed.is_cancelled(), "{closed}");
}

/// Waits for the module's end: its exit code, and what it still wrote to standard error.
async fn ended(child: &mut Child, said: &mut BufReader<ChildStderr>) -> (Option<i32>, String) {
    let mut text = String::new();
    let end = async {
        said.read_to_string(&mut text).await.expect("its standard error");
        child.wait().await.expect("its status")
    };
    let status = timeout(HANG_MAX, end).await.expect("it ends");
    (status.code(), text)
}

/// How long a call that does not end by itself is left alone after the input closed. Then the module ends without it.
const CUT_AFTER: Duration = Duration::from_millis(150);
/// A module ends within this after its input closed, whatever its calls do.
const END_WITHIN: Duration = Duration::from_millis(300);
/// How often an end is measured before it counts as too slow: a busy PC may delay some, not all.
const RUNS_MAX: usize = 10;

/// Measures ends with `run` until one is sooner than `max`.
async fn assert_ends_within(max: Duration, run: impl AsyncFn() -> Duration) {
    let mut took = vec![];
    while took.len() < RUNS_MAX {
        let one = run().await;
        if one < max {
            return;
        }
        took.push(one);
    }
    panic!("no end within {max:?}: {took:?}");
}

/// Closes the input while a call waits. Gives the time to the module's end.
async fn end_while_a_call_waits() -> Duration {
    let Module { mut child, client, input, mut said } = Module::connected().await;
    let cx = CallContext::local();
    let mut hang = pin!(Trialled::act(&client, &cx, "hang".into()));
    // calls start in the order they came: the answer to the second says that the first one runs
    tokio::select! {
        biased;
        answer = &mut hang => panic!("the call hangs, but gave {answer:?}"),
        pong = Trialled::ping(&client, &cx, 7) => assert_eq!(pong.expect("ping"), 7),
    }
    let start = Instant::now();
    close(input).await;
    assert_eq!(ended(&mut child, &mut said).await, (Some(0), String::new()));
    let took = start.elapsed();
    timeout(HANG_MAX, hang).await.expect("the client sees the end").expect_err("no answer");
    took
}

/// Closes the input while a call blocks its thread. Gives the time to the module's end.
async fn end_while_a_call_blocks() -> Duration {
    let Module { mut child, client, input, mut said } = Module::connected().await;
    let cx = CallContext::local();
    let mut block = pin!(Trialled::act(&client, &cx, "block".into()));
    let mut line = String::new();
    tokio::select! {
        answer = &mut block => panic!("the call blocks, but gave {answer:?}"),
        read = timeout(HANG_MAX, said.read_line(&mut line)) => {
            read.expect("the module says that it blocks").expect("its standard error");
        }
    }
    assert!(line.starts_with("blocking"), "{line}");
    let start = Instant::now();
    close(input).await;
    assert_eq!(ended(&mut child, &mut said).await.0, Some(0));
    start.elapsed()
}

/// A module that cuts the call off can't end sooner than [CUT_AFTER], so one sooner end shows that the call was dropped.
#[tokio::test]
async fn a_call_that_waits_is_dropped_when_the_input_closes() {
    assert_ends_within(CUT_AFTER, end_while_a_call_waits).await;
}

#[tokio::test]
async fn the_program_ends_within_300_ms_of_its_input_while_a_call_blocks_its_thread() {
    assert_ends_within(END_WITHIN, end_while_a_call_blocks).await;
}

/// Longer than the 10 s after which a wire_weaver link counts a silent peer as gone.
#[tokio::test]
async fn a_call_that_blocks_for_12_s_is_answered_and_the_next_one_works() {
    let Module { mut child, client, input, mut said } = Module::connected().await;
    let cx = CallContext::local();
    let answer = timeout(HANG_MAX, Trialled::act(&client, &cx, "block 12".into())).await;
    assert!(answer.expect("it ends").expect("the link is still there"), "the module did as asked");
    let pong = timeout(HANG_MAX, Trialled::ping(&client, &cx, 7)).await;
    assert_eq!(pong.expect("it ends").expect("ping"), 7);
    close(input).await;
    assert_eq!(ended(&mut child, &mut said).await.0, Some(0));
}

#[tokio::test]
async fn a_panic_in_a_call_ends_the_program_without_an_answer() {
    // the input stays open: the module ends by itself
    let Module { mut child, client, input: _input, mut said } = Module::connected().await;
    let cx = CallContext::local();
    let answer = timeout(HANG_MAX, Trialled::act(&client, &cx, "panic".into())).await;
    answer.expect("the client sees the end").expect_err("no answer");
    let (code, text) = ended(&mut child, &mut said).await;
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("asked to panic") && text.contains("ended after a panic"), "{text}");
}

/// The reports of the module behind `client`, from now on.
async fn progress(client: &TrialClient) -> ItemStream<ReportOwned> {
    let level = Trialled::module(client);
    let opened = timeout(HANG_MAX, eventfull_module_api::Module::progress(&level, &CallContext::local())).await;
    opened.expect("it ends").expect("the module says what it does")
}

/// The next report.
async fn next(reports: &mut ItemStream<ReportOwned>) -> ReportOwned {
    let report = timeout(HANG_MAX, reports.next()).await.expect("a report comes");
    report.expect("the module is there").expect("a report")
}

/// The pause between two steps of the long call: more than the kit leaves between two reports.
const PAUSE: Millis<u32> = Millis::new(60);

#[tokio::test]
async fn a_ping_is_answered_while_long_work_runs() {
    let (_child, client) = connected(Path::new(TRIAL)).await;
    let cx = CallContext::local();
    let mut reports = progress(&client).await;
    let mut work = pin!(Trialled::work(&client, &cx, u16::MAX, PAUSE));
    let others = async {
        // the first report says that the work runs, and it has an hour to go
        assert_eq!(next(&mut reports).await.text, format!("Step 1 of {}", u16::MAX));
        assert_eq!(Trialled::ping(&client, &cx, 7).await.expect("ping"), 7);
        next(&mut reports).await;
    };
    tokio::select! {
        answer = &mut work => panic!("the work goes on, but gave {answer:?}"),
        () = others => {}
    }
}

/// Closes the input while long work runs, which nobody cancelled. Gives the time to the module's end.
async fn end_while_long_work_runs() -> Duration {
    let Module { mut child, client, input, mut said } = Module::connected().await;
    let cx = CallContext::local();
    let mut work = pin!(Trialled::work(&client, &cx, u16::MAX, PAUSE));
    // calls start in the order they came: the answer to the second says that the work runs
    tokio::select! {
        biased;
        answer = &mut work => panic!("the work goes on, but gave {answer:?}"),
        pong = Trialled::ping(&client, &cx, 7) => assert_eq!(pong.expect("ping"), 7),
    }
    let start = Instant::now();
    close(input).await;
    assert_eq!(ended(&mut child, &mut said).await, (Some(0), String::new()));
    start.elapsed()
}

#[tokio::test]
async fn the_program_ends_within_300_ms_of_its_input_while_long_work_runs() {
    assert_ends_within(END_WITHIN, end_while_long_work_runs).await;
}

#[tokio::test]
async fn cancelled_work_stops_and_the_next_call_shows_only_its_own_reports() {
    let (_child, client) = connected(Path::new(TRIAL)).await;
    let cx = CallContext::local();
    let mut reports = progress(&client).await;
    tokio::select! {
        answer = Trialled::work(&client, &cx, u16::MAX, PAUSE) => panic!("the work goes on, but gave {answer:?}"),
        _ = next(&mut reports) => {}
    }
    // the kit starts it once the cancelled work returned, which had an hour to go
    let second = timeout(HANG_MAX, Trialled::work(&client, &cx, 2, PAUSE));
    let said = async {
        loop {
            let report = next(&mut reports).await;
            // sent before the module read the cancel
            if !report.text.ends_with(&format!("of {}", u16::MAX)) {
                break report;
            }
        }
    };
    let (answer, first) = future::zip(second, said).await;
    assert_eq!(answer.expect("it ends").expect("the second call"), 2);
    assert_eq!(first.text, "Step 1 of 2");
    assert_eq!(next(&mut reports).await.text, "Step 2 of 2", "the last report arrives too");
}

#[tokio::test]
async fn settled_answers_once_the_cancelled_work_returned() {
    let (_child, client) = connected(Path::new(TRIAL)).await;
    let cx = CallContext::local();
    let level = Trialled::module(&client);
    let at_once = timeout(HANG_MAX, eventfull_module_api::Module::settled(&level, &cx)).await;
    at_once.expect("no work runs").expect("settled");
    let mut reports = progress(&client).await;
    let mut settled = pin!(eventfull_module_api::Module::settled(&level, &cx));
    let others = async {
        next(&mut reports).await;
        tokio::select! {
            biased;
            answer = &mut settled => panic!("the work goes on, but settled gave {answer:?}"),
            // asked after it, and answered before it
            pong = Trialled::ping(&client, &cx, 7) => assert_eq!(pong.expect("ping"), 7),
        }
    };
    tokio::select! {
        answer = Trialled::work(&client, &cx, u16::MAX, PAUSE) => panic!("the work goes on, but gave {answer:?}"),
        () = others => {}
    }
    // the work was cancelled with its call, and had an hour to go
    timeout(HANG_MAX, settled).await.expect("the work returns").expect("settled");
}

#[tokio::test]
async fn progress_asked_twice_gives_both_the_reports_from_then_on() {
    let (_child, client) = connected(Path::new(TRIAL)).await;
    let cx = CallContext::local();
    // nobody listens yet
    let answer = timeout(HANG_MAX, Trialled::work(&client, &cx, 3, Millis::new(1))).await;
    assert_eq!(answer.expect("it ends").expect("the work"), 3);
    let (mut first, mut second) = (progress(&client).await, progress(&client).await);
    let work = timeout(HANG_MAX, Trialled::work(&client, &cx, 1, Millis::new(1)));
    let (answer, said) = future::zip(work, future::zip(next(&mut first), next(&mut second))).await;
    assert_eq!(answer.expect("it ends").expect("the work"), 1);
    assert_eq!((said.0.text.as_str(), said.1.text.as_str()), ("Step 1 of 1", "Step 1 of 1"));
}

#[tokio::test]
async fn a_thousand_reports_a_second_are_few_on_the_link() {
    const STEPS: u16 = 1000;
    let (_child, client) = connected(Path::new(TRIAL)).await;
    let cx = CallContext::local();
    let mut reports = progress(&client).await;
    let last = format!("Step {STEPS} of {STEPS}");
    let count = async {
        let mut count = 1;
        while next(&mut reports).await.text != last {
            count += 1;
        }
        count
    };
    let work = timeout(HANG_MAX, Trialled::work(&client, &cx, STEPS, Millis::new(1)));
    let (answer, count) = future::zip(work, count).await;
    assert_eq!(answer.expect("it ends").expect("the work"), STEPS);
    assert!(count < usize::from(STEPS) / 2, "{count} reports of {STEPS} were sent");
}

#[tokio::test]
async fn the_grants_told_twice_are_an_error_and_the_module_goes_on() {
    let (_child, client) = connected(Path::new(TRIAL)).await;
    let cx = CallContext::local();
    let level = Trialled::module(&client);
    let granted = GrantedOwned { permissions: vec![PermissionKindOwned::Gpu] };
    eventfull_module_api::Module::granted(&level, &cx, granted.clone()).await.expect("the first time");
    let error = eventfull_module_api::Module::granted(&level, &cx, granted).await.expect_err("the second time");
    assert_eq!(error.kind(), ErrorKind::Denied, "{error}");
    assert_eq!(Trialled::ping(&client, &cx, 7).await.expect("ping"), 7);
}

/// The kit under a small limit of memory. Linux counts the whole stack of each thread.
#[cfg(target_os = "linux")]
mod memory {
    use rustix::process::{Pid, Resource, Rlimit, prlimit};

    use super::*;
    use crate::support::connected_by;

    /// The number in the line `name` of what the system says about `child`. A size is in KiB.
    fn status(child: &Child, name: &str) -> u64 {
        let id = child.id().expect("the module runs");
        let status = std::fs::read_to_string(format!("/proc/{id}/status")).expect("the system knows it");
        let line = status.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(':'));
        let number = line.and_then(|line| line.split_whitespace().next()).expect("the line is there");
        number.parse().expect("a number")
    }

    /// The main thread, those of the server, the input and the output, and one for spawned tasks.
    const THREADS: u64 = 5;

    #[tokio::test]
    async fn a_module_runs_with_48_mib_on_a_pc_with_any_number_of_cores() {
        let mut start = Command::new("sh");
        // in KiB
        start.args(["-c", "ulimit -d 49152 && exec \"$0\"", TRIAL]);
        let (child, client) = connected_by(start).await;
        let cx = CallContext::local();
        assert_eq!(Trialled::ping(&client, &cx, 7).await.expect("ping"), 7);
        assert_eq!(status(&child, "Threads"), THREADS);
        assert_eq!(Trialled::work(&client, &cx, 2, Millis::new(1)).await.expect("the work"), 2);
        assert_eq!(status(&child, "Threads"), THREADS + 1, "one more for long work");
    }

    /// Less than the stack of one more thread, and enough for a few messages.
    const LEFT: u64 = 4 << 20;

    #[tokio::test]
    async fn reports_and_answers_leave_when_no_thread_can_start_any_more() {
        let (child, client) = connected(Path::new(TRIAL)).await;
        let cx = CallContext::local();
        // the thread for long work is there from now on
        assert_eq!(Trialled::work(&client, &cx, 1, Millis::new(1)).await.expect("the work"), 1);
        let id = i32::try_from(child.id().expect("the module runs")).ok().and_then(Pid::from_raw);
        let max = Some(status(&child, "VmData") * 1024 + LEFT);
        prlimit(id, Resource::Data, Rlimit { current: max, maximum: max }).expect("a lower limit");

        let mut reports = progress(&client).await;
        let mut work = pin!(Trialled::work(&client, &cx, u16::MAX, PAUSE));
        let others = async {
            next(&mut reports).await;
            next(&mut reports).await;
            assert_eq!(Trialled::ping(&client, &cx, 7).await.expect("ping"), 7);
        };
        tokio::select! {
            answer = &mut work => panic!("the work goes on, but gave {answer:?}"),
            () = others => {}
        }
    }
}

/// Items larger than the credit a sink has by itself, many times what the contract gives.
#[tokio::test]
async fn a_credit_sink_takes_more_than_its_credit_beside_calls() {
    const ITEM: usize = 40 << 10;
    const ITEMS: usize = 100;
    let by_itself = Contract::new("other", CONTRACT.wire, CONTRACT.answer_max).credit;
    assert!(ITEM as u64 > by_itself.get().into(), "an item fits without the contract's credit");
    assert!((ITEM as u64) < CONTRACT.credit.get().into(), "an item never fits");
    let (_child, client) = connected(Path::new(TRIAL)).await;
    let cx = CallContext::local();
    let items = futures_lite::stream::iter((0..ITEMS).map(|n| TailBytesOwned(vec![n.to_le_bytes()[0]; ITEM])));
    let sent = async { Trialled::take(&client, &cx, item_source(items)).await.expect("the sink takes all") };
    let bytes = (ITEM * ITEMS) as u64;
    let counted = async {
        loop {
            let taken = Trialled::taken(&client, &cx).await.expect("a call beside the sink");
            if taken.bytes >= bytes {
                return taken;
            }
        }
    };
    let ((), taken) = timeout(HANG_MAX, future::zip(sent, counted)).await.expect("the credit comes back");
    assert_eq!(taken, Taken { bytes, sum: (ITEM * (0..ITEMS).sum::<usize>()) as u64 });
}

/// An open sink takes its items to the end while a call goes on that outlasts the test. Opening one waits for the calls before.
#[tokio::test]
async fn an_open_credit_sink_goes_on_while_a_long_call_runs() {
    const ITEM: usize = 16 << 10;
    const ITEMS: usize = 100;
    assert!((ITEM * ITEMS) as u64 > CONTRACT.credit.get().into(), "all fits without credit that comes back");
    let (_child, client) = connected(Path::new(TRIAL)).await;
    let cx = CallContext::local();
    let (call_runs, runs) = tokio::sync::oneshot::channel::<()>();
    let items = futures_lite::stream::unfold((0, Some(runs)), |(sent, mut runs)| async move {
        // the first item opens the sink, the others come beside the call
        if sent == 1
            && let Some(runs) = runs.take()
        {
            runs.await.expect("the call starts");
        }
        (sent < ITEMS).then(|| (TailBytesOwned(vec![1; ITEM]), (sent + 1, runs)))
    });
    let sent = async {
        Trialled::take(&client, &cx, item_source(items)).await.expect("the sink takes all");
        true
    };
    let called = async {
        while Trialled::taken(&client, &cx).await.expect("a call beside the sink").bytes == 0 {}
        let mut long = pin!(Trialled::work(&client, &cx, 1, Millis::new(3_600_000)));
        // the call is on its way before the second item
        assert!(future::poll_once(long.as_mut()).await.is_none(), "the long call ended at once");
        call_runs.send(()).expect("the items wait for it");
        let end = long.await;
        panic!("the long call ended before the sink: {end:?}")
    };
    assert!(timeout(HANG_MAX, future::or(sent, called)).await.expect("the credit comes back beside a call"));
}

#[tokio::test]
async fn a_module_asks_the_host_to_gather_no_messages() {
    let (_child, client) = connected(Path::new(TRIAL)).await;
    assert_eq!(client.cmd.info().accumulation_time, Duration::ZERO);
}
