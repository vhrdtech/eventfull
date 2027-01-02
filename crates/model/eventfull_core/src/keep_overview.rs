//! What stays of data that a keep rule let go of (CORE-277): a thin overview, a few numbers for many samples, so that a lane
//! zoomed out shows more than a hole.
//!
//! It is no data: nothing in it is a sample or an item, and no read of a track gives it. A node says what the samples of a
//! stretch lay between, or how many items it had.
//!
//! - It is written with the [Dropped](crate::Dropped) entry that lets the data go: no stop leaves a hole without the overview that
//!   was made of it.
//! - A part is small and in the entry, or a value in the project file that the entry names. A part takes the place of each
//!   that lies whole in its items, so a writer joins small ones.
//! - A node of one number takes 32 bytes.

use shrink_wrap::prelude::*;

use crate::entry::HeadRef;
use eventfull_time::{Tick, TickSpan};

/// Parts that one [Dropped](crate::Dropped) brings, and as many that it takes away.
pub const OVERVIEW_PARTS_MAX: usize = 256;
/// Bytes of nodes in an entry; more lie in a value it names.
pub const OVERVIEW_HERE_BYTES_MAX: usize = 4096;
/// Bytes of nodes in one value: a reader takes no more.
pub const OVERVIEW_VALUE_BYTES_MAX: usize = 1 << 20;

/// What a [Dropped](crate::Dropped) changes of its track's overview.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq, Default))]
pub struct OverviewChange<'i> {
    /// At most [OVERVIEW_PARTS_MAX](crate::OVERVIEW_PARTS_MAX), each with another first item.
    pub parts: RefVec<'i, OverviewPart<'i>>,
    /// The first items of parts that go, as [Self::parts] has their nodes.
    pub replaced: RefVec<'i, u64>,
}

/// The overview of items or samples that are gone, all of them numbered `first` up to `end`, not with it.
///
/// Others with such a number may still be there, or be in another part: `first` tells the parts of a track apart.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct OverviewPart<'i> {
    pub first: u64,
    pub end: u64,
    /// From the start of its first node to the end of its last.
    pub span: TickSpan,
    pub held: OverviewHeld<'i>,
}

/// Where the nodes of a part are.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = u4)]
pub enum OverviewHeld<'i> {
    /// Here, at most [OVERVIEW_HERE_BYTES_MAX](crate::OVERVIEW_HERE_BYTES_MAX) of them.
    Here(OverviewNodes<'i>),
    /// An [OverviewNodes](crate::OverviewNodes) in the project file, where the heads of pruned tracks are.
    Value(HeadRef),
}

/// Nodes in order of tick, a list per column.
///
/// A node reaches to the start of the next one, the last to the end of its part. One that stands for nothing, its count 0,
/// says that nothing more of the part lies there: the recording had stopped, or the data was still there.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq, Default))]
pub struct OverviewNodes<'i> {
    /// Numbers in a sample: its channels, each with the components of its element. 0 for items, of which a node says only
    /// how many there were.
    pub numbers: u16,
    /// Where each node starts, in ticks of the track's clock.
    pub starts: RefVec<'i, i64>,
    /// How many items or samples it stands for, the largest number there is for more.
    pub counts: RefVec<'i, u32>,
    /// The smallest value of each number of each node, one node after another, as the bits of an `f64` in the unit of the
    /// track's samples; NaN where no sample had a value.
    pub mins: RefVec<'i, u64>,
    /// The largest, alike.
    pub maxs: RefVec<'i, u64>,
    /// The mean, as the bits of an `f32`, for it is only drawn.
    pub means: RefVec<'i, u32>,
}

/// What one number of a node's samples lay between, in the unit of the track's samples.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverviewRange {
    pub min: f64,
    pub max: f64,
    /// Within the two.
    pub mean: f64,
}

#[cfg(feature = "std")]
impl OverviewNodesOwned {
    /// How many nodes there are.
    pub fn len(&self) -> usize {
        self.starts.len()
    }

    /// Whether there is none.
    pub fn is_empty(&self) -> bool {
        self.starts.is_empty()
    }

    /// The bytes the columns take.
    pub fn bytes(&self) -> usize {
        Self::node_bytes(self.numbers) * self.len()
    }

    /// The bytes of a node of `numbers` numbers: 32 for one.
    pub const fn node_bytes(numbers: u16) -> usize {
        12 + 20 * numbers as usize
    }

    /// Whether every column has its values for every node and the nodes are in order of tick.
    pub fn is_whole(&self) -> bool {
        let ranges = self.len().checked_mul(usize::from(self.numbers));
        let columns = [self.mins.len(), self.maxs.len(), self.means.len()];
        let is_full = self.counts.len() == self.len() && columns.iter().all(|n| ranges == Some(*n));
        is_full && self.starts.is_sorted()
    }

    /// Add a node that stands for `count` items or samples from `start` on, with a range for each of [Self::numbers]; None
    /// for one without a value.
    ///
    /// # Panics
    ///
    /// Where `ranges` are not as many as [Self::numbers], or `start` lies before the last node: the columns would not read back.
    pub fn push(&mut self, start: Tick, count: u32, ranges: &[Option<OverviewRange>]) {
        assert_eq!(ranges.len(), usize::from(self.numbers), "a range for each number");
        assert!(self.starts.last().is_none_or(|last| *last <= start.0), "nodes come in order of tick");
        self.starts.push(start.0);
        self.counts.push(count);
        for r in ranges {
            let (min, max, mean) = r.map_or((f64::NAN, f64::NAN, f32::NAN), |r| (r.min, r.max, r.mean as f32));
            self.mins.push(min.to_bits());
            self.maxs.push(max.to_bits());
            self.means.push(mean.to_bits());
        }
    }

    /// What number `number` of node `node` lay between; None where no sample had a value.
    pub fn range(&self, node: usize, number: usize) -> Option<OverviewRange> {
        let at = node.checked_mul(usize::from(self.numbers))?.checked_add(number)?;
        let (min, max) = (f64::from_bits(*self.mins.get(at)?), f64::from_bits(*self.maxs.get(at)?));
        let is_range = number < usize::from(self.numbers) && min <= max;
        // a mean is rounded to an `f32`, and may not be a number where a sample was not
        let mean = f64::from(f32::from_bits(*self.means.get(at)?));
        let mean = if mean.is_finite() {
            mean.clamp(min, max)
        } else {
            min.midpoint(max)
        };
        is_range.then_some(OverviewRange { min, max, mean })
    }
}

#[cfg(feature = "std")]
impl OverviewPartOwned {
    /// Whether it is as its writer promises: it has an item, a span, and nodes within the limits, all in the span.
    pub fn is_whole(&self) -> bool {
        let nodes = match &self.held {
            OverviewHeldOwned::Here(n) => {
                let inside = |t: &i64| self.span.start().0 <= *t && *t <= self.span.end().0;
                !n.is_empty() && n.is_whole() && n.bytes() <= OVERVIEW_HERE_BYTES_MAX && n.starts.iter().all(inside)
            }
            OverviewHeldOwned::Value(_) => true,
            // of a newer revision
            OverviewHeldOwned::Unknown(_) => false,
        };
        self.first < self.end && nodes
    }
}
