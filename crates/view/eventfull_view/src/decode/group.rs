//! What the items of a group are in all: how many of each kind, how far apart, how strong (TL-55).
//!
//! The count, the span and the starts come from the store's summaries, whatever the group's size. The kinds, the gaps
//! and the levels need the items, so they are counted from the group's first [GROUP_ITEMS_MAX] and known in part past
//! them ([Group::complete]).

use eventfull_store::EventSummary;
use eventfull_time::{Tick, TickSpan};

use crate::events::Severity;

/// Items of a group that are read for its kinds, gaps and levels.
pub const GROUP_ITEMS_MAX: u64 = 4096;

/// Payload bytes read for them, past which the reading stops.
pub const GROUP_BYTES_MAX: usize = 4 << 20;

/// The items of one kind and one severity in a [Group].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupKind {
    /// The kind, as people name it; empty for the items without one.
    pub name: String,
    /// How bad they are.
    pub severity: Severity,
    /// How many were counted.
    pub count: u64,
    /// The colour category of the first of them.
    pub category: Option<u8>,
}

/// The gaps between the starts of a [Group]'s items, in ticks of their track's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gaps {
    /// The shortest.
    pub least: i64,
    /// The longest.
    pub most: i64,
}

/// The strongest or the weakest item of a [Group].
#[derive(Debug, Clone, PartialEq)]
pub struct Level {
    /// The item.
    pub ordinal: u64,
    /// How strong it is, as its decoder orders them.
    level: f64,
    /// Its key value as its own card writes it; empty where it has none.
    pub value: String,
    /// That value's unit.
    pub unit: String,
}

/// A row that a decoder adds to the card of a group: what its items are together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SummaryRow {
    /// What it is.
    pub name: String,
    /// Its value.
    pub value: String,
    /// The value's unit; empty for none.
    pub unit: String,
}

/// The items of a group as [Decoder::summary](super::Decoder::summary) takes them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GroupItems {
    /// How many the group has.
    pub count: u64,
    /// The first of them in order, each with its flags and its bytes.
    pub first: Vec<(u32, Vec<u8>)>,
}

/// What the items of a group are in all, filled by [LaneDecoder::group](super::LaneDecoder::group).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Group {
    /// How many items it holds.
    pub count: u64,
    /// How many of them were read for its kinds, gaps and levels.
    pub read: u64,
    /// From its first item's start to its latest end; None where neither reads.
    pub span: Option<TickSpan>,
    /// The starts of its first and its last item, where they show.
    pub starts: Option<(Tick, Tick)>,
    /// Its kinds as far as they were read: the most items first, then by name.
    pub kinds: Vec<GroupKind>,
    /// The gaps between the items read, one after the other; None for fewer than two.
    pub gaps: Option<Gaps>,
    /// Its strongest and its weakest item read; None where its items have no level.
    pub levels: [Option<Level>; 2],
    /// What its decoder says of its items together ([LaneDecoder::summary](super::LaneDecoder::summary)).
    pub summary: Vec<SummaryRow>,
    /// An answer is on its way that says more of its items: read it again once it is there.
    pub waits: bool,
    /// The kind being counted.
    pub(crate) kind: String,
    /// Where each item read shows, and the latest end of them.
    pub(crate) shown: Vec<i64>,
    pub(crate) latest_end: i64,
}

impl Group {
    /// Whether every item was read: its kinds, gaps and levels are then exact, else those of a part.
    pub fn complete(&self) -> bool {
        self.read == self.count
    }

    /// Empties it for a group of `count` items.
    pub(super) fn begin(&mut self, count: u64) {
        let (mut kinds, mut shown) = (core::mem::take(&mut self.kinds), core::mem::take(&mut self.shown));
        kinds.clear();
        shown.clear();
        *self = Self { count, kinds, shown, latest_end: i64::MIN, ..Self::default() };
    }

    /// Takes the stored summary of all its items.
    pub(super) fn summed(&mut self, s: &EventSummary) {
        self.starts = Some((Tick(s.first_start), Tick(s.last_start)));
        self.span = TickSpan::new(Tick(s.first_start), Tick(s.latest_end.max(s.last_start)));
    }

    /// Where a decoder writes the kind of the next item, emptied.
    pub(super) fn kind_buffer(&mut self) -> &mut String {
        self.kind.clear();
        &mut self.kind
    }

    /// Counts an item of the kind written last, or of none unless `named`.
    pub(super) fn count(&mut self, named: bool, (severity, category): (Severity, Option<u8>)) {
        if !named {
            self.kind.clear();
        }
        self.read += 1;
        let place = |k: &GroupKind| k.name.as_str().cmp(&self.kind).then(k.severity.cmp(&severity));
        match self.kinds.binary_search_by(place) {
            Ok(at) => {
                if let Some(kind) = self.kinds.get_mut(at) {
                    kind.count += 1;
                }
            }
            Err(at) => {
                let name = self.kind.clone();
                self.kinds.insert(at, GroupKind { name, severity, count: 1, category });
            }
        }
    }

    /// Takes how strong item `ordinal` is; the first of equal ones stays.
    pub(super) fn level(&mut self, ordinal: u64, level: f64) {
        if level.is_nan() {
            return;
        }
        let [strongest, weakest] = &mut self.levels;
        let new = || Level { ordinal, level, value: String::new(), unit: String::new() };
        if strongest.as_ref().is_none_or(|s| level > s.level) {
            *strongest = Some(new());
        }
        if weakest.as_ref().is_none_or(|w| level < w.level) {
            *weakest = Some(new());
        }
    }

    /// Takes where an item read shows and how long it lasts.
    pub(super) fn placed(&mut self, at: i64, lasts: i64) {
        self.shown.push(at);
        self.latest_end = self.latest_end.max(at.saturating_add(lasts.max(0)));
    }

    /// Ends the reading. The items of a decoder that `moves` them show in another order than they are stored.
    pub(super) fn finish(&mut self, moves: bool) {
        self.kinds.sort_by_key(|k| core::cmp::Reverse(k.count));
        if moves && self.complete() {
            self.shown.sort_unstable();
            if let (Some(&first), Some(&last)) = (self.shown.first(), self.shown.last()) {
                self.starts = Some((Tick(first), Tick(last)));
                self.span = TickSpan::new(Tick(first), Tick(self.latest_end.max(last)));
            }
        }
        // a part of moved items lacks some that show between the others
        if !moves || self.complete() {
            let gaps = || self.shown.iter().zip(self.shown.iter().skip(1)).map(|(a, b)| b.saturating_sub(*a));
            self.gaps = gaps().min().zip(gaps().max()).map(|(least, most)| Gaps { least, most });
        }
    }
}
