//! The link to a started module: its standard input and output as the stream of a wire_weaver client.

use std::io;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use eventfull_module_api::Contract;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_util::compat::TokioAsyncReadCompatExt;
use wire_weaver_client::snapshots::Resolver;
use wire_weaver_client::{ClientConfig, StreamOpener};

/// The resolver of every link: it knows no snapshot, reads no file and keeps nothing of what a module says.
static RESOLVER: std::sync::LazyLock<Resolver> = std::sync::LazyLock::new(Resolver::new);

/// The config of the client of `contract` over a module's `output` and `input`, named `shown` in errors.
///
/// The link is up within `setup_max` or the client says so. It connects once: a module is never reconnected, its end is the end.
pub fn client_config<R, W>(config: ClientConfig, contract: &Contract, shown: &str, output: R, input: W, setup_max: Duration) -> ClientConfig
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
{
    let pipes = Mutex::new(Some(tokio::io::join(output, input).compat()));
    let opener = StreamOpener::new(shown, move || {
        // a poisoned lock still holds the pipes or None
        let taken = pipes.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
        async move { taken.ok_or_else(|| io::Error::new(io::ErrorKind::NotConnected, "a module is connected once")) }
    });
    config
        .stream(opener)
        .resolver(&RESOLVER)
        .max_message_len(contract.message_max())
        .link_setup_timeout(setup_max)
        // a module that computes on its only thread is silent; its end closes the pipes and each call has its own limit
        .peer_timeout(None)
}

/// A program as shown to the person: its file name.
pub(crate) fn shown(program: &std::path::Path) -> String {
    program.file_name().map_or_else(|| PathBuf::from(program), PathBuf::from).display().to_string()
}
