//! A take: what a recording of the endpoint wrote so far, as its recorder says it and the server serves it.

use exact_units::Count;
use exact_units::units::{Byte, Frame, Item};
use shrink_wrap::prelude::*;

use crate::stream::{Event, EventOwned};

/// Most marks a [Take] holds; past it the oldest go and are counted.
pub const TAKE_MARKS_MAX: usize = 64;

/// Something that happened in a take, where it happened.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq))]
pub struct TakeMark<'i> {
    /// Frames of the take before it, lost ones counted: where the recording's run keeps it.
    pub at: Count<Frame, u64>,
    /// What happened. Padding in blocks one after the other is one mark, its samples summed.
    pub event: Event<'i>,
}

/// The recording of the endpoint that runs, or the last one that ran.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq))]
pub struct Take<'i> {
    /// Which take of its source it is, counted from 1 by the host that records.
    pub number: Count<Item, u32>,
    /// Its length from the first frame on, lost ones counted.
    pub length: Count<Frame, u64>,
    /// Bytes its tracks take in the project, as stored; what is not sealed yet is not counted.
    pub stored: Count<Byte, u64>,
    /// What a person must know of it, oldest first, at most [TAKE_MARKS_MAX].
    pub marks: RefVec<'i, TakeMark<'i>>,
    /// Marks older than those, which went.
    pub marks_dropped: Count<Item, u64>,
}

impl TakeOwned {
    /// Take `number` before its first frame.
    pub const fn new(number: Count<Item, u32>) -> Self {
        Self {
            number,
            length: Count::new(0),
            stored: Count::new(0),
            marks: Vec::new(),
            marks_dropped: Count::new(0),
        }
    }

    /// Marks `event` at `at` when the person must know of it ([NoticeOwned::of_event](crate::NoticeOwned::of_event));
    /// whether it did.
    pub fn mark(&mut self, at: Count<Frame, u64>, event: &EventOwned) -> bool {
        if crate::NoticeOwned::of_event(event).is_none() {
            return false;
        }
        if let EventOwned::Padding { samples: more, .. } = event
            && let Some(TakeMarkOwned { event: EventOwned::Padding { samples, .. }, .. }) = self.marks.last_mut()
        {
            *samples = Count::new(samples.get().saturating_add(more.get()));
            return true;
        }
        if self.marks.len() >= TAKE_MARKS_MAX {
            self.marks.remove(0);
            self.marks_dropped = Count::new(self.marks_dropped.get().saturating_add(1));
        }
        self.marks.push(TakeMarkOwned { at, event: event.clone() });
        true
    }
}
