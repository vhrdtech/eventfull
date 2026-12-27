//! What a player does over files of another PC (TL-379): its readers wait for bytes in [ReadWait]s, which a seek, a stop or
//! a drop ends, and read on by themselves once the bytes came.

use std::sync::Arc;
use std::time::Duration;

use eventfull_store::{Missed, ReadWait, StoreFiles};

use crate::shared::Repaint;

/// How long a reader whose bytes are away waits before it reads again, where no arrival tells it earlier.
pub(crate) const RETRY_AFTER: Duration = Duration::from_millis(500);

/// The files of another PC a player's sources read.
pub(crate) struct Away {
    files: Arc<dyn StoreFiles>,
    repaint: Option<Repaint>,
}

impl Away {
    /// Of `files`; None for files of this PC, which a read never waits for.
    pub(crate) fn over(files: Arc<dyn StoreFiles>, repaint: Option<Repaint>) -> Option<Self> {
        (!files.is_file_system()).then_some(Self { files, repaint })
    }

    pub(crate) fn files(&self) -> &Arc<dyn StoreFiles> {
        &self.files
    }

    /// What one reader's reads wait in. The host repaints when a wait starts or ends, so what [Player::waiting] says is
    /// shown.
    ///
    /// [Player::waiting]: crate::Player::waiting
    pub(crate) fn wait(&self) -> ReadWait {
        let repaint = self.repaint.clone();
        ReadWait::new(Arc::new(move || {
            if let Some(repaint) = &repaint {
                repaint();
            }
        }))
    }

    /// Why bytes are away now.
    pub(crate) fn why(&self) -> Missed {
        if self.files.link_error().is_some() {
            Missed::Link
        } else {
            Missed::NotHere
        }
    }
}

/// What `f` gives, its reads waiting in `wait` where the files are another PC's.
pub(crate) fn read_in<R>(wait: Option<&ReadWait>, f: impl FnOnce() -> R) -> R {
    match wait {
        Some(wait) => wait.read(f),
        None => f(),
    }
}

/// Whether a read in `wait` lacked bytes since the last call.
pub(crate) fn has_missed(wait: Option<&ReadWait>) -> bool {
    wait.is_some_and(|w| w.take_missed().is_some())
}
