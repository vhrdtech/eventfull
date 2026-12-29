//! Recordings of a process that the test started itself (MOD-28).

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::thread::JoinHandle;

use eventfull_feed_api::AttachOwned;
use eventfull_module_host::{EndReason, OwnEnd, OwnProcess};
use eventfull_program_testkit::Bench;
use eventfull_table_client::ReaderProgram;
use eventfull_table_program::{ServeError, serve_readers_over};
use eventfull_table_trial::{takes, takes_file};
use tokio::io::DuplexStream;
use tokio::runtime::Runtime;
use tokio::sync::oneshot;
use tokio_util::io::SyncIoBridge;
use wire_weaver::CallContext;

use super::host::{Got, read};
use super::{LEVELS, PROGRAM, RELAY, job, made};
use crate::own;

/// The file read by `program`, twice: the attaches to a program are counted over all its jobs.
async fn twice(program: &ReaderProgram, file: &[u8]) -> [Got; 2] {
    let cx = CallContext::local();
    let mut attaches = 0;
    let mut once = async |batch| {
        let attach = async |request: AttachOwned| {
            attaches += 1;
            let request = AttachOwned { number: attaches, ..request };
            program.attach(&cx, request).await.map_err(|e| format!("{e:?}"))
        };
        read(program, attach, &job(file, batch, 64 << 10)).await.unwrap().0
    };
    [once(4096).await, once(300_000).await]
}

#[test]
fn an_own_process_gives_the_recordings_that_a_started_module_gives() {
    let file = takes_file(&LEVELS, &made());
    let bench = Bench::new(PROGRAM, RELAY, ReaderProgram::start);
    let there = bench.run(async |program| twice(program, &file).await);
    let runtime = own::runtime();
    let shape = takes().shape().unwrap();
    let (program, gone) = runtime.block_on(async {
        let (process, gone) = own::started(PROGRAM);
        (ReaderProgram::over(process, &shape).await.unwrap(), gone)
    });
    let got = runtime.block_on(twice(&program, &file));
    assert!(got == there, "not as from the started module");
    assert!(!there[0].tracks.is_empty());
    assert_eq!(runtime.block_on(program.end()).reason, EndReason::Asked);
    assert!(*gone.borrow());
    assert_eq!(bench.end(ReaderProgram::end).reason, EndReason::Asked);
}

/// The end of readers that a thread of the test serves. Nothing kills them: they end as their input closes.
struct Served(Mutex<oneshot::Receiver<String>>);

impl OwnEnd for Served {
    fn poll_ended(&self, cx: &mut Context<'_>) -> Poll<String> {
        let mut said = self.0.lock().unwrap();
        std::pin::Pin::new(&mut *said).poll(cx).map(Result::unwrap)
    }

    fn kill(&self) {}
}

/// What this process has open that is no plain file and no pipe.
#[cfg(target_os = "linux")]
fn sockets_and_polls() -> usize {
    let open = std::fs::read_dir("/proc/self/fd").unwrap();
    let names = open.filter_map(|fd| std::fs::read_link(fd.ok()?.path()).ok());
    names
        .filter(|name| ["socket:", "anon_inode:"].iter().any(|kind| name.to_string_lossy().starts_with(kind)))
        .count()
}

/// The threads of this process.
#[cfg(target_os = "linux")]
fn threads() -> usize {
    std::fs::read_dir("/proc/self/task").unwrap().count()
}

/// The readers of takes, served by a thread of this process, and that thread.
fn served(runtime: &Runtime) -> (OwnProcess<DuplexStream, DuplexStream>, JoinHandle<()>) {
    let (input, their_input) = tokio::io::duplex(64 << 10);
    let (their_output, output) = tokio::io::duplex(64 << 10);
    let (says, said) = oneshot::channel();
    let handle = runtime.handle().clone();
    let serving = std::thread::spawn(move || {
        let (from, to) = (
            SyncIoBridge::new_with_handle(their_input, handle.clone()),
            SyncIoBridge::new_with_handle(their_output, handle),
        );
        let served = serve_readers_over(takes(), from, to, || Ok(()));
        says.send(format!("{served:?}")).unwrap();
    });
    let process = Box::new(Served(Mutex::new(said)));
    (OwnProcess { name: "own readers".to_owned(), output, input, process }, serving)
}

#[test]
fn readers_served_over_two_streams_give_the_same_and_open_nothing() {
    let file = takes_file(&LEVELS, &made());
    let bench = Bench::new(PROGRAM, RELAY, ReaderProgram::start);
    let there = bench.run(async |program| twice(program, &file).await);
    assert_eq!(bench.end(ReaderProgram::end).reason, EndReason::Asked);
    let runtime = own::runtime();
    let shape = takes().shape().unwrap();
    #[cfg(target_os = "linux")]
    let before = sockets_and_polls();
    let all = [served(&runtime), served(&runtime)].map(|(own, serving)| {
        let program = runtime.block_on(ReaderProgram::over(own, &shape)).unwrap();
        (program, serving)
    });
    let [(one, _), (other, _)] = &all;
    let got = runtime.block_on(async { tokio::join!(twice(one, &file), twice(other, &file)) });
    assert!(got.0 == there && got.1 == there, "not as from the started module");
    #[cfg(target_os = "linux")]
    assert_eq!(sockets_and_polls(), before, "a confined program may open none");
    for (program, serving) in all {
        let ended = runtime.block_on(program.end());
        assert_eq!((ended.reason, ended.told.as_deref()), (EndReason::Asked, Some("Ok(())")));
        serving.join().unwrap();
    }
}

/// An input that says when it is read.
struct Watched(Arc<AtomicBool>);

impl Read for Watched {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        self.0.store(true, Ordering::SeqCst);
        Ok(0)
    }
}

#[test]
fn a_program_is_ready_with_all_its_threads_and_before_it_reads() {
    let is_read = Arc::new(AtomicBool::new(false));
    #[cfg(target_os = "linux")]
    let before = threads();
    let ready = || {
        assert!(!is_read.load(Ordering::SeqCst), "it was read before");
        // the input, the output, the server and its runtime
        #[cfg(target_os = "linux")]
        assert_eq!(threads(), before + 4);
        Ok(())
    };
    serve_readers_over(takes(), Watched(Arc::clone(&is_read)), std::io::sink(), ready).expect("the app left at once");
    assert!(is_read.load(Ordering::SeqCst));
}

#[test]
fn a_program_that_is_not_ready_reads_nothing() {
    let is_read = Arc::new(AtomicBool::new(false));
    let served = serve_readers_over(takes(), Watched(Arc::clone(&is_read)), std::io::sink(), || Err("no limit".into()));
    assert!(matches!(served, Err(ServeError::Ready(ref why)) if why.to_string() == "no limit"), "{served:?}");
    assert!(!is_read.load(Ordering::SeqCst));
}
