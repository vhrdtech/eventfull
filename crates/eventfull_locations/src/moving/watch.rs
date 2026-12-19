//! What a move tells the one who runs it: its steps, its bytes, and whether to stop.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};

use exact_units::Bytes;

/// A step of a move, as its watcher hears it once the step is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MoveStep {
    /// The project file is locked: no writer opens it until the move ends.
    Held,
    /// Every file is copied into the target's `.partial/` and synced; on one file system, the move file is written.
    Copied,
    /// Every copy is read back from the disk and has the hash of its source, and opens as the same project.
    Verified,
    /// The copy is at its place in the target, with the move file in it. From here the move ends, after a crash too.
    Placed,
    /// The app's record names the target ([`MoveRecords::switch`](crate::MoveRecords::switch)).
    Switched,
    /// The source is removed.
    Removed,
    /// The move file is removed: the move has ended.
    Done,
}

impl MoveStep {
    /// Every step, in the order a move takes them.
    pub const ALL: [Self; 7] = [
        Self::Held,
        Self::Copied,
        Self::Verified,
        Self::Placed,
        Self::Switched,
        Self::Removed,
        Self::Done,
    ];

    /// The step's name: `held`, `copied`, ...
    pub fn name(self) -> &'static str {
        match self {
            Self::Held => "held",
            Self::Copied => "copied",
            Self::Verified => "verified",
            Self::Placed => "placed",
            Self::Switched => "switched",
            Self::Removed => "removed",
            Self::Done => "done",
        }
    }
}

impl core::fmt::Display for MoveStep {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.name())
    }
}

/// What a move tells the one who runs it, and asks.
pub trait MoveWatch {
    /// `done` of `total` bytes are through the step under way: the one before [`MoveStep::Copied`] or
    /// [`MoveStep::Verified`].
    fn bytes(&mut self, done: Bytes<u64>, total: Bytes<u64>);
    /// Whether to stop. Asked while the copy and the read-back run and once before the copy is placed, never after.
    fn cancelled(&self) -> bool;
    /// `step` is taken.
    fn taken(&mut self, step: MoveStep);
}

/// A move's progress shared with another thread: the move runs with a clone as its watcher, a window reads
/// [`MoveProgress::snapshot`] and asks for [`MoveProgress::cancel`].
#[derive(Debug, Clone, Default)]
pub struct MoveProgress(Arc<Cells>);

#[derive(Debug, Default)]
struct Cells {
    /// The last step taken, as its place in [`MoveStep::ALL`] plus one; 0 before the first.
    taken: AtomicU8,
    done: AtomicU64,
    total: AtomicU64,
    cancel: AtomicBool,
}

/// What a move has done so far, as [`MoveProgress::snapshot`] reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MoveSnapshot {
    /// The last step taken; none before the first.
    pub taken: Option<MoveStep>,
    /// The bytes through the step under way.
    pub done: Bytes<u64>,
    /// The bytes of the project.
    pub total: Bytes<u64>,
    /// Whether a cancel still stops the move: true until the copy is placed.
    pub cancellable: bool,
}

impl MoveProgress {
    /// The progress of a move not started.
    pub fn new() -> Self {
        Self::default()
    }

    /// Asks the move to stop. It stops before its copy is placed; once placed it runs to its end.
    pub fn cancel(&self) {
        self.0.cancel.store(true, Ordering::Relaxed);
    }

    /// What the move has done so far.
    pub fn snapshot(&self) -> MoveSnapshot {
        let taken = usize::from(self.0.taken.load(Ordering::Acquire))
            .checked_sub(1)
            .and_then(|i| MoveStep::ALL.get(i).copied());
        MoveSnapshot {
            taken,
            done: Bytes::new(self.0.done.load(Ordering::Relaxed)),
            total: Bytes::new(self.0.total.load(Ordering::Relaxed)),
            cancellable: taken.is_none_or(|step| step < MoveStep::Placed),
        }
    }
}

impl MoveWatch for MoveProgress {
    fn bytes(&mut self, done: Bytes<u64>, total: Bytes<u64>) {
        self.0.total.store(total.get(), Ordering::Relaxed);
        self.0.done.store(done.get(), Ordering::Relaxed);
    }

    fn cancelled(&self) -> bool {
        self.0.cancel.load(Ordering::Relaxed)
    }

    fn taken(&mut self, step: MoveStep) {
        let place = MoveStep::ALL.iter().position(|s| *s == step).expect("every step is among ALL");
        let place = u8::try_from(place + 1).expect("seven steps fit a byte");
        self.0.taken.store(place, Ordering::Release);
        if step == MoveStep::Copied {
            self.0.done.store(0, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snapshot_follows_the_steps_and_a_cancel_holds_until_the_copy_is_placed() {
        let progress = MoveProgress::new();
        let mut watch = progress.clone();
        assert_eq!(
            progress.snapshot(),
            MoveSnapshot {
                taken: None,
                done: Bytes::new(0),
                total: Bytes::new(0),
                cancellable: true
            }
        );
        watch.taken(MoveStep::Held);
        watch.bytes(Bytes::new(3), Bytes::new(10));
        assert_eq!(
            progress.snapshot(),
            MoveSnapshot {
                taken: Some(MoveStep::Held),
                done: Bytes::new(3),
                total: Bytes::new(10),
                cancellable: true
            }
        );
        watch.taken(MoveStep::Copied);
        assert_eq!(progress.snapshot().done, Bytes::new(0), "the read-back counts from 0");
        assert!(!watch.cancelled());
        progress.cancel();
        assert!(watch.cancelled());
        for step in [MoveStep::Verified, MoveStep::Placed, MoveStep::Done] {
            watch.taken(step);
            assert_eq!(progress.snapshot().taken, Some(step));
            assert_eq!(progress.snapshot().cancellable, step < MoveStep::Placed, "{step}");
        }
    }
}
