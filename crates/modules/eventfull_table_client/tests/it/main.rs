//! Processes of the app's own program that fail before they can be used (MOD-28). They are pipes in memory and a made-up end, so
//! that the clock of the tests can run ahead.
#![expect(clippy::unwrap_used, reason = "a helper of a test fails the test")]

use std::future::poll_fn;
use std::pin::{Pin, pin};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use eventfull_module_api::{ShapeOwned, Unfit};
use eventfull_module_host::{EndReason, OwnEnd, OwnProcess, StartError, Starter};
use eventfull_table_client::ReaderProgram;
use tokio::io::{AsyncWriteExt, DuplexStream, ReadHalf, WriteHalf, duplex, split};

/// The answer to the preamble: magic, version 2, accepted, a name of no bytes. Then the length of the first message, 4 GiB.
const LONG: &[u8] = b"WWHB\x02\x00\x00\xFF\xFF\xFF\xFF";
const KILLED: &str = "it was killed";

/// A process that ends when it is told to.
#[derive(Default)]
struct Life {
    /// Why it ended.
    ended: Option<String>,
    waiting: Option<Waker>,
}

/// The process of the test and of the program: both see its end.
#[derive(Clone, Default)]
struct Process(Arc<Mutex<Life>>);

impl Process {
    /// Ends it, unless it ended before.
    fn end(&self, why: &str) {
        let waiting = {
            let mut life = self.0.lock().unwrap();
            life.ended.get_or_insert_with(|| why.to_owned());
            life.waiting.take()
        };
        if let Some(waiting) = waiting {
            waiting.wake();
        }
    }

    fn ended(&self) -> Option<String> {
        self.0.lock().unwrap().ended.clone()
    }
}

/// What the program gets of a [Process].
struct End(Process);

impl OwnEnd for End {
    fn poll_ended(&self, cx: &mut Context<'_>) -> Poll<String> {
        let mut life = self.0.0.lock().unwrap();
        life.waiting = Some(cx.waker().clone());
        life.ended.clone().map_or(Poll::Pending, Poll::Ready)
    }

    fn kill(&self) {
        self.0.end(KILLED);
    }
}

impl Drop for End {
    fn drop(&mut self) {
        self.kill();
    }
}

type Own = OwnProcess<ReadHalf<DuplexStream>, WriteHalf<DuplexStream>>;

/// A new process, what the app has of it, and its own end of the pipes.
fn process() -> (Process, Own, DuplexStream) {
    let (ours, theirs) = duplex(1 << 16);
    let (output, input) = split(ours);
    let process = Process::default();
    let end = Box::new(End(process.clone()));
    let own = OwnProcess { name: "made up".to_owned(), output, input, process: end };
    (process, own, theirs)
}

/// Polls `start` once: nobody answers it.
async fn poll_once<T>(mut start: Pin<&mut impl Future<Output = T>>) {
    poll_fn(|cx| {
        assert!(start.as_mut().poll(cx).is_pending(), "nobody answers");
        Poll::Ready(())
    })
    .await;
}

fn shape() -> ShapeOwned {
    eventfull_reader_module::Module::new("org.example.none", "None", "1.0.0", "MIT").shape().unwrap()
}

#[tokio::test(start_paused = true)]
async fn a_process_that_says_nothing_is_killed_at_the_limit() {
    let (process, own, _theirs) = process();
    let error = ReaderProgram::over(own, &shape()).await.unwrap_err();
    let StartError::Ended(ended) = error else {
        panic!("{error:?}");
    };
    let late = EndReason::OutOfTime { call: "shape", limit: Starter::START_MAX };
    assert_eq!((ended.reason, ended.told.as_deref()), (late, Some(KILLED)));
    assert_eq!(process.ended().as_deref(), Some(KILLED));
}

#[tokio::test(start_paused = true)]
async fn a_first_message_over_the_limit_gives_no_link() {
    let (process, own, mut theirs) = process();
    theirs.write_all(LONG).await.unwrap();
    let error = ReaderProgram::over(own, &shape()).await.unwrap_err();
    let StartError::Connect { cause, ended } = error else {
        panic!("{error:?}");
    };
    assert_ne!(cause.to_string(), "");
    assert_eq!((ended.reason, ended.told.as_deref()), (EndReason::Killed, Some(KILLED)));
    assert_eq!(process.ended().as_deref(), Some(KILLED));
}

/// The text is the app's, but may hold words of the program.
#[tokio::test(start_paused = true)]
async fn an_end_at_the_start_is_told_without_what_misleads() {
    let (process, own, theirs) = process();
    process.end("it took more than 1 GiB of memory\x1B[2J");
    drop(theirs);
    let error = ReaderProgram::over(own, &shape()).await.unwrap_err();
    let StartError::Ended(ended) = error else {
        panic!("{error:?}");
    };
    assert_eq!(ended.reason, EndReason::ByItself);
    assert_eq!(ended.told.as_deref(), Some("it took more than 1 GiB of memory\u{FFFD}[2J"));
}

#[tokio::test(start_paused = true)]
async fn a_shape_of_another_contract_is_refused_and_the_process_killed() {
    let (process, own, _theirs) = process();
    let other = ShapeOwned { serves: vec![], ..shape() };
    let error = ReaderProgram::over(own, &other).await.unwrap_err();
    assert!(matches!(error, StartError::Unfit(Unfit::NotServed { .. })), "{error:?}");
    assert_eq!(process.ended().as_deref(), Some(KILLED));
}

#[tokio::test(start_paused = true)]
async fn a_dropped_start_kills_the_process() {
    let shape = shape();
    // never polled, and polled once
    for polls in [0, 1] {
        let (process, own, _theirs) = process();
        {
            let mut start = pin!(ReaderProgram::over(own, &shape));
            for _ in 0..polls {
                poll_once(start.as_mut()).await;
            }
            assert_eq!(process.ended(), None);
        }
        assert_eq!(process.ended().as_deref(), Some(KILLED), "after {polls} polls");
    }
}

#[test]
fn the_end_of_the_runtime_kills_the_process() {
    let (process, own, _theirs) = process();
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let shape = shape();
    // it lives on beyond the runtime, as an app may keep a program
    let mut start = Box::pin(ReaderProgram::over(own, &shape));
    runtime.block_on(poll_once(start.as_mut()));
    assert_eq!(process.ended(), None);
    drop(runtime);
    assert_eq!(process.ended().as_deref(), Some(KILLED));
    drop(start);
}
