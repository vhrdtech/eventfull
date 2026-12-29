//! Readers of a process that the test started itself, as an app starts its own program (MOD-28).

use std::pin::{Pin, pin};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker, ready};
use std::time::Duration;

use eventfull_module_host::{EndReason, Ended, OwnEnd, OwnProcess, StartError};
use eventfull_reader_module::Module;
use eventfull_step_module::value;
use eventfull_table_client::ReaderProgram;
use eventfull_table_host::RunError;
use eventfull_table_testkit::read_all;
use eventfull_table_trial::{CountsSettings, faulty_readers, readers};
use tokio::io::{AsyncRead, ReadBuf};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::runtime::Runtime;
use tokio::sync::watch;

use crate::file;

const READERS: &str = env!("CARGO_BIN_EXE_trial_readers");
const STEPS: &str = env!("CARGO_BIN_EXE_trial_steps");
const FAULTY: &str = env!("CARGO_BIN_EXE_faulty_readers_program");
const OTHER_WIRE: &str = env!("CARGO_BIN_EXE_other_wire_readers");

/// The limit of a call that is meant to be reached.
const SHORT: Duration = Duration::from_millis(300);

/// The end of a child, as an app tells it.
struct OwnChild {
    child: Mutex<Child>,
    /// Whether the system said that it is gone.
    gone: watch::Sender<bool>,
}

impl OwnEnd for OwnChild {
    fn poll_ended(&self, cx: &mut Context<'_>) -> Poll<String> {
        let mut child = self.child.lock().unwrap();
        let status = ready!(pin!(child.wait()).poll(cx));
        self.gone.send_replace(true);
        Poll::Ready(status.map_or_else(|error| error.to_string(), |status| status.to_string()))
    }

    fn kill(&self) {
        // an error says that it ended already
        drop(self.child.lock().unwrap().start_kill());
    }
}

/// Says whether a started process is gone.
pub type Gone = watch::Receiver<bool>;

/// `program` started without any confinement. Call it on a tokio runtime.
pub fn started(program: &str) -> (OwnProcess<ChildStdout, ChildStdin>, Gone) {
    let mut command = Command::new(program);
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    let mut child = command.spawn().unwrap();
    let (output, input) = (child.stdout.take().unwrap(), child.stdin.take().unwrap());
    let (gone, is_gone) = watch::channel(false);
    let process = Box::new(OwnChild { child: Mutex::new(child), gone });
    (OwnProcess { name: "own readers".to_owned(), output, input, process }, is_gone)
}

pub fn runtime() -> Runtime {
    tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap()
}

/// `program` as the readers of `module`.
fn over(runtime: &Runtime, program: &str, module: &Module) -> (Result<ReaderProgram, StartError>, Gone) {
    let shape = module.shape().unwrap();
    runtime.block_on(async {
        let (own, gone) = started(program);
        (ReaderProgram::over(own, &shape).await, gone)
    })
}

/// The program of [faulty_readers], started.
fn faulty(runtime: &Runtime) -> (ReaderProgram, Gone) {
    let (program, gone) = over(runtime, FAULTY, &faulty_readers());
    (program.unwrap(), gone)
}

/// How `program` ends when its faulty reader `id` reads.
fn ended(program: &ReaderProgram, id: &str) -> Ended {
    match read(program, id) {
        RunError::Call(error) => error.cause().and_then(|cause| cause.downcast_ref::<Ended>()).unwrap().clone(),
        other => panic!("not the end of the program: {other:?}"),
    }
}

/// Why the faulty reader `id` reads nothing.
fn read(program: &ReaderProgram, id: &str) -> RunError {
    let info = faulty_readers().readers().readers.into_iter().find(|info| info.id == id).unwrap();
    read_all(program, &info, "a", &file(), vec![]).unwrap_err()
}

#[test]
fn an_own_process_reads_as_the_readers_in_the_app() {
    let runtime = runtime();
    let module = readers();
    let (program, gone) = over(&runtime, READERS, &module);
    let program = program.unwrap();
    let info = &module.readers().readers[0];
    let settings = || vec![value(&CountsSettings::default()).unwrap()];
    let there = read_all(&program, info, "a.cnt", &file(), settings()).unwrap();
    assert_eq!(there, read_all(&module, info, "a.cnt", &file(), settings()).unwrap());
    assert_eq!(program.open(), []);
    let ended = runtime.block_on(program.end());
    assert_eq!((ended.reason, ended.status, ended.said), (EndReason::Asked, None, String::new()));
    assert!(ended.told.is_some_and(|told| told.contains('0')), "the exit code");
    assert!(*gone.borrow());
}

#[test]
fn an_own_process_of_another_version_is_ended() {
    let (program, gone) = over(&runtime(), READERS, &faulty_readers());
    let Err(StartError::Ended(ended)) = program else {
        panic!("{program:?}");
    };
    assert_eq!(ended.reason, EndReason::OtherOwnShape);
    assert!(ended.to_string().contains("another version"), "{ended}");
    assert!(*gone.borrow(), "it still runs");
}

#[test]
fn another_contract_or_wire_line_gives_no_link() {
    for (program, why) in [(OTHER_WIRE, "another wire line"), (STEPS, "runs the API eventfull_step_api")] {
        let (over, gone) = over(&runtime(), program, &readers());
        let Err(StartError::Connect { cause, ended }) = over else {
            panic!("{program}: {over:?}");
        };
        assert!(cause.to_string().contains(why), "{program}: {cause}");
        assert!(ended.told.is_some(), "{program}: {ended:?}");
        assert!(*gone.borrow(), "{program} still runs");
    }
}

#[test]
fn an_own_process_that_is_silent_in_a_call_is_killed() {
    let runtime = runtime();
    let (program, gone) = faulty(&runtime);
    let ended = ended(&program.with_answer_max(SHORT), "hangs");
    assert_eq!(ended.reason, EndReason::OutOfTime { call: "take", limit: SHORT });
    assert!(*gone.borrow(), "it still runs");
}

#[test]
fn the_sudden_end_of_an_own_process_is_told_as_its_app_says_it() {
    let runtime = runtime();
    let (program, gone) = faulty(&runtime);
    let ended = ended(&program, "panics");
    assert_eq!(ended.reason, EndReason::ByItself);
    let told = ended.told.clone().unwrap();
    assert!(told.contains('1'), "the exit code of a panic: {told}");
    assert_eq!(ended.to_string(), format!("the module ended by itself: {told}"));
    assert!(*gone.borrow(), "it still runs");
}

#[test]
fn a_dropped_program_kills_its_own_process() {
    let runtime = runtime();
    let (program, mut gone) = faulty(&runtime);
    assert!(!*gone.borrow());
    drop(program);
    runtime.block_on(gone.wait_for(|gone| *gone)).unwrap();
}

/// The output of a program, into which the test puts the length of a message of 4 GiB.
struct Lengthened {
    output: ChildStdout,
    order: Arc<Order>,
}

/// Tells [Lengthened] when.
#[derive(Default)]
struct Order {
    given: AtomicBool,
    reader: Mutex<Option<Waker>>,
}

impl Order {
    fn give(&self) {
        self.given.store(true, Ordering::SeqCst);
        if let Some(reader) = self.reader.lock().unwrap().take() {
            reader.wake();
        }
    }
}

impl AsyncRead for Lengthened {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        *self.order.reader.lock().unwrap() = Some(cx.waker().clone());
        if self.order.given.swap(false, Ordering::SeqCst) {
            buf.put_slice(&u32::MAX.to_le_bytes());
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.output).poll_read(cx, buf)
    }
}

/// Nothing is under way when the length comes, so it stands where a message begins.
#[test]
fn a_message_over_the_limit_ends_an_own_process() {
    let runtime = runtime();
    let order = Arc::new(Order::default());
    let shape = faulty_readers().shape().unwrap();
    let (program, mut gone) = runtime.block_on(async {
        let (OwnProcess { name, output, input, process }, gone) = started(FAULTY);
        let output = Lengthened { output, order: Arc::clone(&order) };
        (ReaderProgram::over(OwnProcess { name, output, input, process }, &shape).await.unwrap(), gone)
    });
    order.give();
    // the call that meets it gives the client's error, every later one the end
    let first = read(&program, "idle");
    assert!(matches!(first, RunError::Call(_)), "{first:?}");
    runtime.block_on(gone.wait_for(|gone| *gone)).unwrap();
    assert_eq!(ended(&program, "idle").reason, EndReason::LinkLost);
}
