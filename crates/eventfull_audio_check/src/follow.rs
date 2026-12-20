//! An endpoint followed as the system changes it: each change the system tells, and each probe the server takes
//! again once a burst of them settled.

use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::time::{Duration, Instant};

use eventfull_audio_in::{AudioInput, AudioInputServer, ChangeKind, Probed, RefusalOwned, Tell};

/// How often the server's probe time is read.
const POLL: Duration = Duration::from_millis(100);

/// Most changes queued for the printing side; past them a burst is being told already.
const QUEUED_MAX: usize = 256;

/// What a follow saw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Followed {
    /// The system told a change, this long after the follow started.
    Changed {
        /// What changed.
        kind: ChangeKind,
        /// When, since the follow started.
        after: Duration,
    },
    /// The server took a probe: the first one, or again after a change.
    Probed(Probed),
}

/// Follows endpoint `id` for at most `how_long`: probes it once, then calls `seen` for each change the system tells
/// and each probe the server takes again, until `seen` breaks or the time is over.
///
/// # Errors
///
/// The first probe's refusal, or the backend's refusal to watch.
pub fn follow<I>(
    input: &Arc<I>,
    id: &str,
    how_long: Duration,
    mut seen: impl FnMut(Followed) -> ControlFlow<()>,
) -> Result<(), RefusalOwned>
where
    I: AudioInput + Send + Sync + 'static,
    I::Stream: Send + 'static,
{
    let start = Instant::now();
    let server = AudioInputServer::new(Arc::clone(input), id);
    let (send, changes) = sync_channel(QUEUED_MAX);
    let tell: Tell = Box::new(move |kind| {
        let _full = send.try_send(kind);
    });
    let _watching = input.watch(id, tell)?;
    let _following = server.follow()?;
    server.probe()?;
    let mut last = None;
    loop {
        let probed = server.probed();
        if probed != last {
            last = probed;
            if let Some(probed) = probed
                && seen(Followed::Probed(probed)).is_break()
            {
                return Ok(());
            }
        }
        let Some(left) = how_long.checked_sub(start.elapsed()) else {
            return Ok(());
        };
        match changes.recv_timeout(left.min(POLL)) {
            Ok(kind) => {
                if seen(Followed::Changed { kind, after: start.elapsed() }).is_break() {
                    return Ok(());
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}
