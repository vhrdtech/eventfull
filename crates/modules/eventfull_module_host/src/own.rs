//! A process of the app's own program, which the app started and confined itself.

use std::task::{Context, Poll};
use std::time::Instant;

use eventfull_module_api::{Contract, ShapeOwned};
use tokio::io::{AsyncRead, AsyncWrite};
use wire_weaver::ww_version::{FullVersionOwned, VersionOwned};
use wire_weaver_client::ClientConfig;

use crate::end::Running;
use crate::layers::shown as one_line;
use crate::start::{Expected, greet};
use crate::{ClientError, EndReason, ModuleClient, StartError, Started, Starter};

/// The most characters of [OwnProcess::name] that are kept.
const NAME_MAX: usize = 100;

/// A running process of the app's own program that serves a contract, for [over].
///
/// The caller started and confined it, and answers for what it is and what it may do: nothing here asks an allow list, compares
/// a hash or limits its memory. So it is never for a module of others, which only [start](crate::start) may start.
pub struct OwnProcess<R, W> {
    /// Its name in messages.
    pub name: String,
    /// What it writes: its standard output.
    pub output: R,
    /// What it reads: its standard input. Dropped, it is closed, which asks the program to end.
    pub input: W,
    /// How it ends.
    pub process: Box<dyn OwnEnd>,
}

/// The streams and the process have no text of their own.
impl<R, W> std::fmt::Debug for OwnProcess<R, W> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OwnProcess").field("name", &self.name).finish_non_exhaustive()
    }
}

/// How a process that the caller started ends. Dropped, the process is killed, with every program it started.
///
/// It is asked on the tokio runtime that [over] was called on. None of its methods may block.
pub trait OwnEnd: Send + Sync + 'static {
    /// Ready once the process is gone: why, for the person, such as `it took more than 1 GiB of memory` or `exit status: 3`.
    ///
    /// It comes soon after a [kill](Self::kill) too, and wakes the last waker: an end that never comes is waited for 10 s. The text becomes
    /// [Ended::told](crate::Ended::told), without the characters that mislead. It is not asked again once it was ready.
    fn poll_ended(&self, cx: &mut Context<'_>) -> Poll<String>;

    /// Kills the process and what it started. It is called more than once, and also after the end: then it does nothing, and
    /// never reaches another process that got the same id.
    fn kill(&self);
}

/// Connects the client of `contract` to `own`, a process of the app's own program.
///
/// It checks what the process says as [start](crate::start) does: the contract and its wire version when the link opens, the
/// size of every message, its shape, which must equal `shape`, and the time, [Starter::START_MAX] from the first poll until it took
/// what it was granted, which is nothing. Its calls go through [Running::call].
///
/// All else is the caller's: which program it is, its confinement, its limit of memory, and what it writes to standard error,
/// which [Running::said] does not have. [Started::open] is empty, as only the caller knows what it left open.
///
/// This future dropped, the process is killed.
///
/// # Errors
///
/// `shape` does not fit the contract, there is no link, or the process ended, was too slow or answered with another shape:
/// [EndReason::OtherOwnShape]. After any of them the process was killed, and its end waited for.
///
/// # Panics
///
/// Outside a tokio runtime with its time on.
pub async fn over<C, F, Fut, R, W>(
    own: OwnProcess<R, W>,
    contract: &Contract,
    shape: &ShapeOwned,
    connect: F,
) -> Result<Started<C>, StartError>
where
    F: FnOnce(ClientConfig) -> Fut,
    Fut: Future<Output = Result<C, ClientError>>,
    C: ModuleClient,
    R: AsyncRead + Send + 'static,
    W: AsyncWrite + Send + 'static,
{
    let begun = Instant::now();
    let OwnProcess { name, output, input, process } = own;
    let name = one_line(&name, NAME_MAX);
    let (running, output, input) = Running::over(name.clone(), process, Box::pin(output), Box::pin(input), contract.exit_max);
    if let Err(unfit) = contract.check(shape) {
        drop((output, input));
        running.finish(EndReason::Killed).await;
        return Err(StartError::Unfit(unfit));
    }
    // with these the link itself refuses another contract or wire line; it compares no version of a crate
    let served = FullVersionOwned::new(contract.id.to_owned(), VersionOwned::new(0, 0, 0));
    let expected = Expected {
        link: ClientConfig::new().client_version(served, contract.wire),
        name: &name,
        shape,
        other: EndReason::OtherOwnShape,
        permissions: vec![],
        begun,
        start_max: Starter::START_MAX,
    };
    // the client's setup makes a future of 20 KB, kept out of the caller's
    let (client, running) = Box::pin(greet(running, output, input, contract, expected, connect)).await?;
    Ok(Started { client, running, open: vec![], granted: None })
}
