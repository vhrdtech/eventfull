//! The link to a started module: its standard input and output as the stream of a wire_weaver client.

use std::io;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use eventfull_module_api::Contract;
#[cfg(windows)]
pub(crate) use tokio::fs::{File as ErrorsPipe, File as InputPipe, File as OutputPipe};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
#[cfg(unix)]
pub(crate) use tokio::process::{ChildStderr as ErrorsPipe, ChildStdin as InputPipe, ChildStdout as OutputPipe};
use tokio_util::compat::TokioAsyncReadCompatExt;
use wire_weaver_client::snapshots::Resolver;
use wire_weaver_client::{ClientConfig, StreamOpener};

use crate::path_text;

/// The input of a module, whoever started it.
pub(crate) type AnyInput = Pin<Box<dyn AsyncWrite + Send>>;
/// The output of a module, whoever started it.
pub(crate) type AnyOutput = Pin<Box<dyn AsyncRead + Send>>;

/// The resolver of every link: it knows no snapshot, reads no file and keeps nothing of what a module says.
static RESOLVER: std::sync::LazyLock<Resolver> = std::sync::LazyLock::new(Resolver::new);

/// The config of the client of `contract` over a module's `output` and `input`, named `shown` in errors.
///
/// The link is up within `setup_max` or the client says so. It connects once: a module is never reconnected, its end is the end.
/// The module is not told who the person is, nor on which PC.
pub fn client_config<R, W>(config: ClientConfig, contract: &Contract, shown: &str, output: R, input: W, setup_max: Duration) -> ClientConfig
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
{
    let pipes = Mutex::new(Some(tokio::io::join(output, input).compat()));
    let opener = StreamOpener::new(shown, move || {
        let taken = lock(&pipes).take();
        async move { taken.ok_or_else(|| io::Error::new(io::ErrorKind::NotConnected, "a module is connected once")) }
    });
    config
        .stream(opener)
        .resolver(&RESOLVER)
        .no_client_meta()
        .max_message_len(contract.message_max())
        .link_setup_timeout(setup_max)
        // a module that computes on its only thread is silent; its end closes the pipes and each call has its own limit
        .peer_timeout(None)
}

/// A program as shown to the person: its file name, without characters that mislead.
pub(crate) fn shown(program: &Path) -> String {
    path_text(program.file_name().map_or(program, Path::new))
}

/// The value of `mutex`. No code here panics between two changes that belong together, so a poisoned value is whole.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the host and the client share of a link: the host can close the input while the client still has it, and knows
/// which side closed first.
pub(crate) struct Link {
    input: Mutex<Input>,
    /// The module closed its output or its input.
    left: AtomicBool,
    /// This side closed the input first, the host or the client, which asks the module to end.
    asked: AtomicBool,
}

/// The module's input, until it is closed.
struct Input {
    pipe: Option<AnyInput>,
    /// The writer that waits for room in the pipe.
    waiting: Option<Waker>,
}

impl Link {
    /// A link over the module's `input`.
    pub(crate) fn new(input: AnyInput) -> Arc<Self> {
        Arc::new(Self {
            input: Mutex::new(Input { pipe: Some(input), waiting: None }),
            left: AtomicBool::new(false),
            asked: AtomicBool::new(false),
        })
    }

    /// Closes the input. A write that waits fails.
    pub(crate) fn close(&self) {
        let (pipe, waiting) = {
            let mut input = lock(&self.input);
            (input.pipe.take(), input.waiting.take())
        };
        if pipe.is_some() && !self.has_left() {
            self.asked.store(true, Ordering::SeqCst);
        }
        drop(pipe);
        if let Some(waiting) = waiting {
            waiting.wake();
        }
    }

    /// Whether the module closed its side first.
    pub(crate) fn has_left(&self) -> bool {
        self.left.load(Ordering::SeqCst)
    }

    /// Whether this side closed first: [Self::close], or the client let go of the link.
    pub(crate) fn was_asked(&self) -> bool {
        self.asked.load(Ordering::SeqCst)
    }

    /// The module closed its side.
    fn leave(&self) {
        self.left.store(true, Ordering::SeqCst);
    }

    /// Does `write` with the open input.
    fn with_input<T>(
        &self,
        cx: &mut Context<'_>,
        write: impl FnOnce(Pin<&mut AnyInput>, &mut Context<'_>) -> Poll<io::Result<T>>,
    ) -> Poll<io::Result<T>> {
        let mut input = lock(&self.input);
        let Some(pipe) = input.pipe.as_mut() else {
            return Poll::Ready(Err(io::Error::new(io::ErrorKind::BrokenPipe, "the module's input is closed")));
        };
        let written = write(Pin::new(pipe), cx);
        match &written {
            Poll::Pending => input.waiting = Some(cx.waker().clone()),
            Poll::Ready(Ok(_)) => {}
            Poll::Ready(Err(_)) => self.leave(),
        }
        written
    }
}

/// The client's end of the module's input. Dropped, it closes the input.
pub(crate) struct ModuleInput(pub(crate) Arc<Link>);

impl AsyncWrite for ModuleInput {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, bytes: &[u8]) -> Poll<io::Result<usize>> {
        self.0.with_input(cx, |pipe, cx| pipe.poll_write(cx, bytes))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.0.with_input(cx, |pipe, cx| pipe.poll_flush(cx))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.0.close();
        Poll::Ready(Ok(()))
    }
}

impl Drop for ModuleInput {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// The client's end of the module's output.
pub(crate) struct ModuleOutput {
    pub(crate) pipe: AnyOutput,
    pub(crate) link: Arc<Link>,
}

impl AsyncRead for ModuleOutput {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let (room, before) = (buf.remaining(), buf.filled().len());
        let read = Pin::new(&mut self.pipe).poll_read(cx, buf);
        let ended = match &read {
            Poll::Pending => false,
            Poll::Ready(Ok(())) => room > 0 && buf.filled().len() == before,
            Poll::Ready(Err(_)) => true,
        };
        if ended {
            self.link.leave();
        }
        read
    }
}
