//! The watch: a thread that refreshes the locations at the poll interval and tells the app what changed.

use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use crate::{Locations, Refresh, ScanRoot};

/// The poll interval by default: a stat per location and a short scan of the mount points.
pub const POLL_DEFAULT: Duration = Duration::from_secs(5);

/// The shortest poll interval a watch takes.
pub const POLL_MIN: Duration = Duration::from_millis(10);

/// How a watch looks for drives: the app's settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchSettings {
    /// How often it refreshes: a drive plugged in or pulled shows within this time.
    pub poll: Duration,
    /// Where it looks for markers ([`ScanRoot::system`] by default).
    pub roots: Vec<ScanRoot>,
}

impl Default for WatchSettings {
    fn default() -> Self {
        Self { poll: POLL_DEFAULT, roots: ScanRoot::system() }
    }
}

/// Why a watch did not start.
#[derive(Debug)]
pub enum WatchError {
    /// The poll interval is shorter than [`POLL_MIN`].
    Poll {
        /// The interval given.
        poll: Duration,
    },
    /// The thread did not start.
    Spawn(std::io::Error),
}

impl core::fmt::Display for WatchError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Poll { poll } => write!(f, "poll interval {poll:?} is shorter than {POLL_MIN:?}"),
            Self::Spawn(_) => write!(f, "the locations' watch thread did not start"),
        }
    }
}

impl core::error::Error for WatchError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Poll { .. } => None,
            Self::Spawn(e) => Some(e),
        }
    }
}

/// A thread that refreshes the locations every poll interval ([`Locations::refresh`]) and hands each refresh that
/// found something to the app. It stops when dropped.
#[derive(Debug)]
pub struct Watch {
    stop: Option<mpsc::SyncSender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Watch {
    /// Starts watching `locations` as `settings` say; `on_refresh` gets, on the watch's thread, every refresh with a
    /// change or a seen location to keep. The first refresh runs at once.
    ///
    /// # Errors
    ///
    /// [`WatchError::Poll`] for an interval shorter than [`POLL_MIN`], [`WatchError::Spawn`] when the thread does
    /// not start.
    pub fn start(
        locations: Locations,
        settings: WatchSettings,
        mut on_refresh: impl FnMut(Refresh) + Send + 'static,
    ) -> Result<Self, WatchError> {
        if settings.poll < POLL_MIN {
            return Err(WatchError::Poll { poll: settings.poll });
        }
        let (stop, stopped) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("eventfull-locations".to_owned())
            .spawn(move || {
                loop {
                    let refresh = locations.refresh(&settings.roots);
                    if !refresh.changes.is_empty() || refresh.seen_changed {
                        on_refresh(refresh);
                    }
                    match stopped.recv_timeout(settings.poll) {
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .map_err(WatchError::Spawn)?;
        Ok(Self { stop: Some(stop), thread: Some(thread) })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // the thread stops at the message, or when the sender is gone
        drop(self.stop.take());
        if let Some(thread) = self.thread.take()
            && let Err(panic) = thread.join()
        {
            std::panic::resume_unwind(panic);
        }
    }
}
