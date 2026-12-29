//! A module's `main`.
//!
//! The server runs on a thread of its own and a second thread reads standard input, so the main thread can always end the
//! program: also while a call blocks the server's thread, and after a panic. A third thread writes standard output, so a
//! report leaves also when long work left no memory for one more thread.

use std::cell::Cell;
use std::convert::Infallible;
use std::error::Error;
use std::fmt;
use std::future::pending;
use std::io::{self, ErrorKind, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use eventfull_module_api::{Contract, ShapeOwned};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, Join};
use tokio::runtime::{Handle, Runtime};
use tokio_util::compat::TokioAsyncReadCompatExt;
use wire_weaver::{Peer, WireWeaverAsyncApiBackend};
use wire_weaver_client::in_process::TokioClock;
use wire_weaver_server::byte_stream::{PreambleFraming, handed_in, listen};
use wire_weaver_server::{Connection, MakeBackend, Server};
use ww_device::LinkConfig;

use crate::long::{PANICKED, until_a_panic};
use crate::{Command, check_shape_file, write_shape_file};

/// How long the server has to end its calls after the input closed. A module ends within 300 ms of that, so this leaves
/// room for a busy PC.
const END_MAX: Duration = Duration::from_millis(150);
/// The most bytes of standard input taken in one read, and of standard output given in one write.
const CHUNK_MAX: usize = 64 << 10;
/// The most bytes of the input that wait for the server: two of the largest messages. Bytes count and not reads, so the
/// app's pings don't fill it while a call blocks the server for days. Behind more than this, the end of the input is not
/// seen until the call returns, and the host has to kill the module.
const WAITING_MAX: usize = 8 << 20;
/// The most bytes of the output that wait for the app. What waits here still leaves while a call blocks the server.
const ANSWERS_MAX: usize = 2 << 20;
/// How long the app may be silent: 100 years, so never the end of the link. After a long call the server has read nothing
/// for as long as the call took, though the app is there. Only the closed input ends a module. Not [Duration::MAX],
/// whose microseconds don't fit the 64 bits of the link's clock.
const SILENCE_MAX: Duration = Duration::from_hours(100 * 365 * 24);
/// How long the link holds a message back to send it with others: not at all. Pipes carry small writes well, and a sink's
/// credit comes back only with a message: 1 ms of waiting more than halved its rate (P2555#24dec-1140b).
const GATHERING: Duration = Duration::ZERO;
/// The threads for the tasks a module's code spawns. One, whatever the PC has: Linux counts the whole stack of each as
/// memory of the module, so more of them would need more memory on a PC with more cores.
const WORKERS: usize = 1;
/// The stack of the server's thread, of long work and of spawned tasks, as large as a main thread has on Linux: a module's
/// code runs there.
const STACK_BYTES: usize = 8 << 20;

/// Runs a module: does what the program's arguments ask ([Command]), and gives the program's exit code. `contract`,
/// `link` and `make` come from [serve!](crate::serve), whose own `run` calls this.
///
/// - **An error** goes to standard error with its causes, which the app shows to the person. The exit code is then 1. It
///   is also an error when no app opens the link within 2 s, such as after a start by hand.
/// - **The end.** When the app closes the input, calls that wait are dropped at their `.await`. A call that computes
///   or blocks has 150 ms, then the program ends without it. Return the exit code from `main` at once: what runs after it
///   delays the end.
/// - **A panic** in a call ends the module, because the value all calls share may be half changed. The call and those
///   beside it get no answer, because an answer is written only when its call has returned. An earlier answer still on
///   its way may be cut, and a host takes a message only whole. Standard error has the panic's text, the exit code is 1,
///   and the host tells the person that the module ended by itself.
/// - **Long work.** All calls of the module and its link share one thread, so a call that computes only holds up the
///   module's other calls and its own cancel. The link stays, however long the call takes. To let the others go on, give
///   the work to [Described::long](crate::Described::long): it has a thread of its own, says how far it is and hears of a
///   cancel. A panic there ends the module too.
/// - **Memory.** A module that does nothing uses about 1 MiB. Linux also counts the whole stack of each thread: the host gives
///   those of the kit and of one long call on top of what the person granted. A thread of your own counts, with its stack.
/// - **The runtime** is tokio's, with its timers and its input and output on, and one thread for the tasks a call spawns.
///   A module that opens sockets turns on the `net` feature of tokio in its own crate, and asks for the network in its
///   shape: without that the host refuses them.
pub fn run(shape: &ShapeOwned, contract: &Contract, link: LinkConfig<'static>, make: impl MakeBackend + Send + 'static) -> ExitCode {
    match try_run(shape, contract, link, make) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tell(&with_causes(error.as_ref()));
            ExitCode::FAILURE
        }
    }
}

/// [run] with its error.
fn try_run(
    shape: &ShapeOwned,
    contract: &Contract,
    link: LinkConfig<'static>,
    make: impl MakeBackend + Send + 'static,
) -> Result<(), Box<dyn Error>> {
    match Command::parse(std::env::args_os().skip(1))? {
        Command::Serve => Ok(serve(shape, contract, link, make, (io::stdin(), io::stdout()), runtime(), || Ok(()))?),
        Command::WriteShape => {
            let file = write_shape_file(&program()?, shape, contract)?;
            tell(&format!("wrote {}", file.display()));
            Ok(())
        }
        Command::CheckShape => Ok(check_shape_file(&program()?, shape, contract)?),
    }
}

/// This program's own file. On Linux a link to the program is followed, so the shape file goes beside the linked file.
fn program() -> io::Result<PathBuf> {
    std::env::current_exe()
}

/// Serves on `input` and `output` until the app closes the input: what [run] does with standard input and output, for a program
/// that has arguments and a start of its own.
///
/// `shape`, `contract`, `link` and `make` are those of [run]; [serve!](crate::serve) gives the last two by `served::parts`.
///
/// - It reads no argument, writes nothing to standard error and exits nothing. A panic still runs the program's panic hook.
/// - Its runtime has timers only: no signals, and no sockets of its own. So a program may confine itself before. A call of the module
///   that opens a socket panics.
/// - `ready` is called on the caller's thread once all threads are there and before the first byte is read: there a program sets its
///   limit of memory, as Linux counts the stack of each thread. Later only [long work](crate::LongWork) starts threads.
/// - It blocks the caller until the end. In an async program call it on a thread of its own.
///
/// The end is that of [run]: once the input closes, a call has 150 ms. A program that ends after this ends what is left. In
/// one that goes on, a call that computes or blocks goes on too, and so does a read of an `input` that is still open.
/// A program may serve several modules at once. Only a panic in long work may then end another one than its own.
///
/// # Errors
///
/// No app opened the link within 2 s, a call panicked, `ready` failed, or no thread or runtime could start.
pub fn serve_over(
    shape: &ShapeOwned,
    contract: &Contract,
    link: LinkConfig<'static>,
    make: impl MakeBackend + Send + 'static,
    input: impl Read + Send + 'static,
    output: impl Write + Send + 'static,
    ready: impl FnOnce() -> Result<(), Box<dyn Error + Send + Sync>>,
) -> Result<(), ServeError> {
    serve(shape, contract, link, make, (input, output), timers_only(), ready)
}

/// [serve_over] on `runtime`.
fn serve(
    shape: &ShapeOwned,
    contract: &Contract,
    link: LinkConfig<'static>,
    make: impl MakeBackend + Send + 'static,
    (from, to): (impl Read + Send + 'static, impl Write + Send + 'static),
    runtime: io::Result<Runtime>,
    ready: impl FnOnce() -> Result<(), Box<dyn Error + Send + Sync>>,
) -> Result<(), ServeError> {
    let runtime = InBackground(Some(runtime.map_err(ServeError::Runtime)?));
    let name = format!("{} {}", shape.module, shape.version);
    let message_max = contract.message_max();
    let (mut waiting, input) = tokio::io::duplex(WAITING_MAX);
    let (output, answers) = tokio::io::duplex(ANSWERS_MAX);
    let stream = tokio::io::join(input, output);
    let input_waiter = waiter().map_err(ServeError::Runtime)?;
    let output_waiter = waiter().map_err(ServeError::Runtime)?;
    // one word of each thread: neither ever waits to say it
    let (server_says, says) = mpsc::sync_channel(2);
    let input_says = server_says.clone();
    // nothing is sent: it closes when the output thread is done
    let (writes, all_written) = mpsc::sync_channel::<Infallible>(0);
    let writer = thread::Builder::new().name("module output".to_owned());
    writer
        .spawn(move || {
            let _writes = writes;
            write_all(answers, to, &output_waiter);
        })
        .map_err(ServeError::Thread)?;
    let handle = runtime.handle().clone();
    let server = thread::Builder::new().name("module".to_owned()).stack_size(STACK_BYTES);
    server
        .spawn(move || {
            let runtime = runtime;
            // nothing of what the panic left is used again
            let served = catch_unwind(AssertUnwindSafe(|| serve_stream(&name, message_max, stream, &link, make, &handle)));
            let served = match served {
                Ok(served) => served,
                // the panic hook wrote its text to standard error
                Err(_) => Err(ServeError::Panicked),
            };
            drop(runtime);
            // the last answers leave before the program ends, unless the app does not read them
            let _closed_or_late = all_written.recv_timeout(END_MAX);
            // the main thread is gone only when the program ends
            drop(server_says.send(Said::Served(served)));
        })
        .map_err(ServeError::Thread)?;
    // where `ready` fails it closes unused, and nothing is read
    let (starts, started) = mpsc::sync_channel(1);
    let reader = thread::Builder::new().name("module input".to_owned());
    reader
        .spawn(move || {
            if started.recv() == Ok(Start) {
                read_all(from, &mut waiting, &input_waiter);
            }
            // said before the server sees the end: a server without a link then ends because the app left
            drop(input_says.send(Said::InputClosed));
            drop(waiting);
        })
        .map_err(ServeError::Thread)?;
    ready().map_err(ServeError::Ready)?;
    // the thread waits for it
    drop(starts.send(Start));
    wait(&says)
}

/// Tells the input's thread to read.
#[derive(Debug, PartialEq, Eq)]
struct Start;

/// What a thread of the module tells the main thread.
#[derive(Debug)]
enum Said {
    /// The server is done.
    Served(Result<(), ServeError>),
    /// The app closed the input.
    InputClosed,
}

/// Waits until the server is done, or the input closed and the server had its time.
fn wait(says: &Receiver<Said>) -> Result<(), ServeError> {
    match says.recv() {
        Ok(Said::Served(served)) => return served,
        Ok(Said::InputClosed) => {}
        // each thread says its word also after a panic
        Err(mpsc::RecvError) => return Err(ServeError::Panicked),
    }
    match says.recv_timeout(END_MAX) {
        // the app left before it opened the link, or a call still runs: the app asked for the end and gets it
        Ok(Said::Served(Err(ServeError::NoLink)) | Said::InputClosed) | Err(_) => Ok(()),
        Ok(Said::Served(served)) => served,
    }
}

/// What the threads of the input and the output wait for the server on: a runtime without timers or threads.
fn waiter() -> io::Result<Runtime> {
    tokio::runtime::Builder::new_current_thread().build()
}

/// Reads `from` into `waiting` to its end, or until the server is gone.
fn read_all(mut from: impl Read, waiting: &mut DuplexStream, waiter: &Runtime) {
    let mut buffer = vec![0; CHUNK_MAX];
    loop {
        let len = match from.read(&mut buffer) {
            Ok(len) => len,
            Err(cause) if cause.kind() == ErrorKind::Interrupted => continue,
            // an input that can't be read is closed: nothing more comes from the app
            Err(_) => return,
        };
        match buffer.get(..len) {
            None | Some([]) => return,
            Some(read) => {
                if waiter.block_on(waiting.write_all(read)).is_err() {
                    return;
                }
            }
        }
    }
}

/// Writes what comes from `answers` to `to`, until the server is gone and all is written, or until nobody reads it.
fn write_all(mut answers: DuplexStream, mut to: impl Write, waiter: &Runtime) {
    let mut buffer = vec![0; CHUNK_MAX];
    loop {
        // memory is read, which does not fail
        let len = waiter.block_on(answers.read(&mut buffer)).unwrap_or(0);
        match buffer.get(..len) {
            None | Some([]) => return,
            Some(read) => {
                // the server sees that its end is closed
                if to.write_all(read).and_then(|()| to.flush()).is_err() {
                    return;
                }
            }
        }
    }
}

/// The runtime a module's calls run on, whose blocking threads do the long work.
fn runtime() -> io::Result<Runtime> {
    threads().enable_all().build()
}

/// The same with timers only: it opens no file, no socket and no signal.
fn timers_only() -> io::Result<Runtime> {
    threads().enable_time().build()
}

fn threads() -> tokio::runtime::Builder {
    let mut threads = tokio::runtime::Builder::new_multi_thread();
    threads.worker_threads(WORKERS).thread_stack_size(STACK_BYTES);
    threads
}

/// The contract's server, which also notes that a link came up.
struct Noted<'a, M> {
    make: M,
    linked: &'a Cell<bool>,
}

impl<M: MakeBackend> MakeBackend for Noted<'_, M> {
    type Backend = M::Backend;
    type Pumps = M::Pumps;

    fn make(&self, connection: &Connection<Self::Pumps>) -> Self::Backend {
        self.linked.set(true);
        self.make.make(connection)
    }

    fn medium(&self, connection: &Connection<Self::Pumps>) -> <Self::Backend as WireWeaverAsyncApiBackend>::Medium {
        self.make.medium(connection)
    }
}

/// `link` with the times that suit the pipes to an app.
fn over_pipes(link: &LinkConfig<'static>) -> LinkConfig<'static> {
    LinkConfig {
        accumulation_time: GATHERING,
        peer_timeout: SILENCE_MAX,
        ..link.clone()
    }
}

/// Serves the one client on `stream` until it leaves. Runs on the server's thread.
fn serve_stream(
    name: &str,
    message_max: usize,
    stream: Join<DuplexStream, DuplexStream>,
    link: &LinkConfig<'static>,
    make: impl MakeBackend,
    handle: &Handle,
) -> Result<(), ServeError> {
    let link = over_pipes(link);
    let linked = Cell::new(false);
    let make = Noted { make, linked: &linked };
    let serving = async {
        let clock = TokioClock::new();
        let (mut streams, source) = handed_in(1);
        streams
            .serve_stream(stream.compat(), Peer::Unknown)
            .await
            .expect("the source is held here, with room for one stream");
        // no second client comes: the server ends with the first
        drop(streams);
        let listener = listen(source, PreambleFraming::new(name, message_max), clock);
        let served: Result<(), Infallible> = Server::new(clock).serve(link, listener, make, pending::<()>()).await;
        match served {
            Ok(()) if linked.get() => Ok(()),
            Ok(()) => Err(ServeError::NoLink),
            Err(never) => match never {},
        }
    };
    // the panic hook wrote its text to standard error
    handle.block_on(until_a_panic(&PANICKED, serving, Err(ServeError::Panicked)))
}

/// A runtime that is dropped without a wait for its blocking work, also when a panic drops it.
struct InBackground(Option<Runtime>);

impl InBackground {
    fn handle(&self) -> &Handle {
        self.0.as_ref().expect("it is there until the drop").handle()
    }
}

impl Drop for InBackground {
    fn drop(&mut self) {
        if let Some(runtime) = self.0.take() {
            runtime.shutdown_background();
        }
    }
}

/// Why a module stopped serving.
#[derive(Debug)]
#[non_exhaustive]
pub enum ServeError {
    /// No thread for the server, the input or the output.
    Thread(io::Error),
    /// A runtime could not start.
    Runtime(io::Error),
    /// The input was open, but no app opened the link in time: it sent nothing, or something else.
    NoLink,
    /// A call panicked, or the server did.
    Panicked,
    /// What the program does before the first byte is read failed.
    Ready(Box<dyn Error + Send + Sync>),
    /// The module's shape can't be written.
    Shape(shrink_wrap::Error),
}

impl fmt::Display for ServeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::Shape(cause) => return write!(f, "the shape of the module can't be written: {cause:?}"),
            Self::Thread(_) => "the module can't start a thread",
            Self::Runtime(_) => "the module's runtime can't start",
            Self::Ready(_) => "the module's program is not ready",
            Self::NoLink => "no app opened the link: a module is started by an app, not by hand",
            Self::Panicked => "the module ended after a panic: this is a fault in the module",
        };
        f.write_str(text)
    }
}

impl Error for ServeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Thread(cause) | Self::Runtime(cause) => Some(cause),
            Self::Ready(cause) => Some(cause.as_ref()),
            Self::NoLink | Self::Panicked | Self::Shape(_) => None,
        }
    }
}

/// `error` and its causes in one line.
fn with_causes(error: &dyn Error) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(next) = cause {
        text.push_str(": ");
        text.push_str(&next.to_string());
        cause = next.source();
    }
    text
}

/// Writes `text` as a line to standard error.
fn tell(text: &str) {
    // nobody listens: the exit code still says how it went
    drop(writeln!(io::stderr(), "{text}"));
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    #[test]
    fn an_error_is_told_with_all_its_causes() {
        let error = ServeError::Runtime(io::Error::other("no more threads"));
        assert_eq!(with_causes(&error), "the module's runtime can't start: no more threads");
    }

    #[test]
    fn a_closed_input_ends_the_wait_for_a_server_that_never_answers() {
        let (server_says, says) = mpsc::sync_channel(2);
        server_says.send(Said::InputClosed).expect("the receiver is here");
        let start = Instant::now();
        wait(&says).expect("the app asked for the end");
        // the test of a waiting call in kit.rs takes a sooner end for a call that was dropped at its .await
        assert!(start.elapsed() >= Duration::from_millis(150), "{:?}", start.elapsed());
        // held until here: the wait did not end because the server was gone
        drop(server_says);
    }

    #[test]
    fn a_panic_is_the_result_also_after_the_input_closed() {
        let (server_says, says) = mpsc::sync_channel(2);
        server_says.send(Said::InputClosed).expect("the receiver is here");
        server_says.send(Said::Served(Err(ServeError::Panicked))).expect("the receiver is here");
        assert!(matches!(wait(&says), Err(ServeError::Panicked)));
    }

    #[test]
    fn a_link_that_never_came_up_is_an_error_only_while_the_input_is_open() {
        let (server_says, says) = mpsc::sync_channel(2);
        server_says.send(Said::Served(Err(ServeError::NoLink))).expect("the receiver is here");
        assert!(matches!(wait(&says), Err(ServeError::NoLink)));

        server_says.send(Said::InputClosed).expect("the receiver is here");
        server_says.send(Said::Served(Err(ServeError::NoLink))).expect("the receiver is here");
        wait(&says).expect("the app left");
    }

    /// What arrives at the server's end of `input`, until its end.
    fn arrived(mut input: DuplexStream) -> Vec<u8> {
        let mut arrived = vec![];
        let read = waiter().expect("a runtime").block_on(input.read_to_end(&mut arrived));
        assert_eq!(read.expect("memory can be read"), arrived.len());
        arrived
    }

    /// Longer than one read and than the bytes that may wait, so the input thread waits for the server.
    #[test]
    fn the_input_arrives_whole_and_ends() {
        let sent: Vec<u8> = (0..CHUNK_MAX * 2 + 7).map(|n| n.to_le_bytes()[0]).collect();
        let (mut waiting, input) = tokio::io::duplex(1000);
        let server = thread::spawn(move || arrived(input));
        read_all(sent.as_slice(), &mut waiting, &waiter().expect("a runtime"));
        drop(waiting);
        let arrived = server.join().expect("the server's end");
        assert!(arrived == sent, "{} bytes of {}", arrived.len(), sent.len());
    }

    /// An app's pings: a few bytes in each read.
    struct Pings {
        left: usize,
    }

    impl Read for Pings {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let Some(left) = self.left.checked_sub(1) else {
                return Ok(0);
            };
            self.left = left;
            io::repeat(1).take(PING_BYTES as u64).read(buf)
        }
    }

    /// More than a ping has.
    const PING_BYTES: usize = 64;

    #[test]
    fn the_end_is_seen_behind_a_day_of_pings_that_no_server_reads() {
        // one each 3 s
        const PINGS: usize = 24 * 60 * 60 / 3;
        let (mut waiting, input) = tokio::io::duplex(WAITING_MAX);
        // returns though nothing is read, so the main thread hears of the end
        read_all(Pings { left: PINGS }, &mut waiting, &waiter().expect("a runtime"));
        drop(waiting);
        assert_eq!(arrived(input).len(), PINGS * PING_BYTES);
    }

    #[test]
    fn the_input_is_left_when_the_server_is_gone() {
        let (mut waiting, input) = tokio::io::duplex(1);
        drop(input);
        read_all(io::repeat(0), &mut waiting, &waiter().expect("a runtime"));
    }

    /// Longer than one write and than the bytes that may wait, so the server waits for the output thread.
    #[test]
    fn the_answers_leave_whole_also_when_the_server_is_gone() {
        let sent: Vec<u8> = (0..CHUNK_MAX * 2 + 7).map(|n| n.to_le_bytes()[0]).collect();
        let (mut output, answers) = tokio::io::duplex(1000);
        let written = thread::spawn(move || {
            let mut written = vec![];
            write_all(answers, &mut written, &waiter().expect("a runtime"));
            written
        });
        waiter().expect("a runtime").block_on(output.write_all(&sent)).expect("the output thread reads");
        drop(output);
        let written = written.join().expect("the output's end");
        assert!(written == sent, "{} bytes of {}", written.len(), sent.len());
    }

    /// An output whose app is gone.
    struct Closed;

    impl Write for Closed {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_server_sees_that_nobody_reads_its_answers() {
        let (mut output, answers) = tokio::io::duplex(1);
        let writer = thread::spawn(move || write_all(answers, Closed, &waiter().expect("a runtime")));
        // longer than the pipe, so it ends only because the output thread is gone
        let error = waiter().expect("a runtime").block_on(output.write_all(&[0; 1000])).expect_err("nobody reads");
        assert_eq!(error.kind(), ErrorKind::BrokenPipe);
        writer.join().expect("the output's end");
    }

    #[test]
    fn a_call_can_open_a_socket_and_wait_for_a_time() {
        runtime().expect("a runtime").block_on(async {
            // without the runtime's input and output, or its timers, these panic
            tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.expect("a socket");
            tokio::time::sleep(Duration::ZERO).await;
        });
    }
}
