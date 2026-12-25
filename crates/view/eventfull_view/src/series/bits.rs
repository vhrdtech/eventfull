//! A series of bits as a digital lane: a thin row per channel, filled where the bit is set, empty where it is clear.
//!
//! A sample holds its value until the next sample. Zoomed out, samples are folded into groups of a power of two
//! samples on a grid from sample 0 ([super::column_width]), so a pan never moves a group: a group whose samples are
//! all set is filled, one whose samples differ is filled lighter ([BitRun::mixed]), one all clear stays empty.
//! Neighbouring groups of one look join into one [BitRun]. A group folds the track's bit summaries where a level's
//! nodes fit it ([BitStats], merged in sample order), and samples only where no node covers.

use std::ops::Range;

use eventfull_store::{BitState, BitStats};

use super::{LANE_GAP_PX, Lane, lane_name};
use crate::Texts;

/// A row of a channel of bits is at most this thick across, in points.
pub const BIT_ROW_MAX_PX: f64 = 14.0;
/// Between two rows of bits, in points.
pub const BIT_ROW_GAP_PX: f64 = 2.0;

/// A stretch of one channel of bits along the axis: every sample set, or set and clear both where samples were folded.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BitRun {
    /// The channel.
    pub channel: usize,
    /// Its row: the lane it is drawn in.
    pub lane: usize,
    /// Where it starts along the axis: its first sample.
    pub along0: f64,
    /// Where it ends: the sample after its last, or one period past the last of its stretch.
    pub along1: f64,
    /// Its groups hold set and clear samples both: drawn lighter than a stretch all set.
    pub mixed: bool,
}

/// The rows of a lane `across_px` thick for `channels` channels of bits, one each from the top, into `out`, their
/// names from `names` or `[i]` into `texts`. A row is at most [BIT_ROW_MAX_PX] thick.
pub(super) fn rows(out: &mut Vec<Lane>, texts: &mut Texts, across_px: f64, (channels, names): (usize, &[String])) {
    let n = channels.max(1);
    #[expect(clippy::cast_precision_loss, reason = "a few rows")]
    let nf = n as f64;
    let gap = BIT_ROW_GAP_PX.min(LANE_GAP_PX);
    let h = ((across_px - gap * (nf - 1.0)) / nf).clamp(1.0, BIT_ROW_MAX_PX);
    for i in 0..n {
        #[expect(clippy::cast_precision_loss, reason = "a few rows")]
        let a = i as f64 * (h + gap);
        out.push(Lane {
            across0: a,
            across1: a + h,
            channels: i..i + 1,
            name: Some(lane_name(texts, i, (channels, 1), names)),
            ticks: 0..0,
            zero: None,
        });
    }
}

/// One channel's fold: the group being folded and the run being drawn.
#[derive(Debug, Clone, Copy)]
struct Chan {
    /// The group's index on the grid; None before the first sample.
    group: Option<u64>,
    /// The group's bits so far, merged in sample order.
    bits: BitStats,
    /// The group's samples so far.
    samples: u64,
    /// The run open: from, to and whether it is mixed.
    run: Option<(f64, f64, bool)>,
}

impl Chan {
    const EMPTY: Self = Self { group: None, bits: ONE_CLEAR, samples: 0, run: None };
}

/// The bits of one clear sample.
const ONE_CLEAR: BitStats = BitStats {
    first: false,
    last: false,
    ones: 0,
    transitions: 0,
    first_edge: 0,
    last_edge: 0,
};

/// The bits of `n` samples all `v`.
fn steady(v: bool, n: u64) -> BitStats {
    BitStats { first: v, last: v, ones: if v { n } else { 0 }, ..ONE_CLEAR }
}

/// How a group of `bits` draws: None all clear, `Some(false)` all set, `Some(true)` set and clear both.
fn look(bits: &BitStats) -> Option<bool> {
    match bits.state() {
        BitState::Low => None,
        BitState::High => Some(false),
        BitState::Mixed => Some(true),
    }
}

/// Folds the samples of one stretch into runs per channel.
pub(super) struct Fold<'a> {
    chans: &'a mut Vec<Chan>,
    out: &'a mut Vec<BitRun>,
    /// Samples a group holds.
    width: u64,
    /// The stretch's samples: a group is held to them.
    samples: Range<u64>,
    /// Where sample `i` lies along the axis; for the stretch's end, one period past its last sample.
    along: &'a dyn Fn(u64) -> Option<f64>,
}

/// The room a [Fold] keeps between frames.
#[derive(Debug, Default)]
pub(super) struct FoldBufs {
    chans: Vec<Chan>,
}

impl<'a> Fold<'a> {
    /// A fold of `channels` channels into `out`, `width` samples a group, over the stretch of `samples`.
    pub(super) fn new(
        bufs: &'a mut FoldBufs,
        out: &'a mut Vec<BitRun>,
        (channels, width): (usize, u64),
        samples: Range<u64>,
        along: &'a dyn Fn(u64) -> Option<f64>,
    ) -> Self {
        bufs.chans.clear();
        bufs.chans.resize(channels.max(1), Chan::EMPTY);
        Self { chans: &mut bufs.chans, out, width: width.max(1), samples, along }
    }

    /// Adds samples from index `first` on, each channel's value in turn per sample, a bit as 0 or 1.
    pub(super) fn add(&mut self, first: u64, values: &[f64]) {
        let n = self.chans.len();
        for (k, sample) in values.chunks_exact(n).enumerate() {
            let i = first + k as u64;
            for (c, v) in sample.iter().enumerate() {
                self.merge(c, i / self.width, &steady(*v != 0.0, 1), 1);
            }
        }
    }

    /// Adds a summary node over samples `first..first + items`, `bits` per channel. A node within one group merges
    /// into it ([BitStats::merge]); a wider one, from a level coarser than a group, is split at its first and last
    /// edge: the samples before the first edge and from the last on hold one value, those between draw as mixed.
    pub(super) fn add_node(&mut self, first: u64, items: u64, bits: &[BitStats]) {
        let Some(end) = first.checked_add(items).filter(|_| items > 0) else {
            return;
        };
        for (c, b) in bits.iter().enumerate().take(self.chans.len()) {
            if first / self.width == (end - 1) / self.width {
                self.merge(c, first / self.width, b, items);
                continue;
            }
            let (fe, le) = match b.transitions {
                0 => (items, items),
                _ => (b.first_edge.min(items), b.last_edge.min(items).max(b.first_edge.min(items))),
            };
            self.piece(c, first..first + fe, |n| steady(b.first, n));
            // two transitions: the samples between the edges hold the other value
            let between = b.transitions == 2;
            self.piece(c, first + fe..first + le, |n| {
                if between {
                    steady(!b.first, n)
                } else {
                    BitStats { transitions: 1, ..steady(b.first, n) }
                }
            });
            self.piece(c, first + le..end, |n| steady(b.last, n));
        }
    }

    /// Adds samples `r` of channel `c`, `bits(n)` the bits of `n` of them: the groups it reaches into in part merge
    /// them, the groups it covers whole join the run as one.
    fn piece(&mut self, c: usize, r: Range<u64>, bits: impl Fn(u64) -> BitStats) {
        if r.is_empty() {
            return;
        }
        let w = self.width;
        let (g0, g1) = (r.start / w, (r.end - 1) / w);
        if g0 == g1 {
            self.merge(c, g0, &bits(r.end - r.start), r.end - r.start);
            return;
        }
        let (e0, s1) = ((g0 + 1).saturating_mul(w), g1.saturating_mul(w));
        self.merge(c, g0, &bits(e0 - r.start), e0 - r.start);
        if s1 > e0 {
            let Some(ch) = self.chans.get(c).copied() else { return };
            let run = ch.group.map_or(ch.run, |g| self.close(c, g, ch));
            let run = self.join(c, run, (e0, s1), look(&bits(s1 - e0)));
            if let Some(x) = self.chans.get_mut(c) {
                *x = Chan { run, ..Chan::EMPTY };
            }
        }
        self.merge(c, g1, &bits(r.end - s1), r.end - s1);
    }

    /// Merges `n` samples of channel `c` whose bits are `bits` into group `g`, closing the group before when `g` is
    /// another.
    fn merge(&mut self, c: usize, g: u64, bits: &BitStats, n: u64) {
        let Some(ch) = self.chans.get(c).copied() else { return };
        let ch = match ch.group {
            Some(h) if h == g => ch,
            Some(h) => Chan { group: Some(g), run: self.close(c, h, ch), ..Chan::EMPTY },
            None => Chan { group: Some(g), run: ch.run, ..Chan::EMPTY },
        };
        let mut merged = ch.bits;
        merged.merge(bits, ch.samples, n);
        if let Some(x) = self.chans.get_mut(c) {
            *x = Chan { bits: merged, samples: ch.samples + n, ..ch };
        }
    }

    /// Ends every channel's group and run: what the stretch read holds is drawn.
    pub(super) fn finish(mut self) {
        for c in 0..self.chans.len() {
            let Some(ch) = self.chans.get(c).copied() else { continue };
            let run = match ch.group {
                Some(g) => self.close(c, g, ch),
                None => ch.run,
            };
            if let Some((along0, along1, mixed)) = run {
                self.out.push(BitRun { channel: c, lane: c, along0, along1, mixed });
            }
            if let Some(x) = self.chans.get_mut(c) {
                *x = Chan::EMPTY;
            }
        }
    }

    /// Closes group `g` of channel `c`, folded as `ch` says, see [Self::join]. Answers the run open after it.
    fn close(&mut self, c: usize, g: u64, ch: Chan) -> Option<(f64, f64, bool)> {
        let from = g.saturating_mul(self.width).max(self.samples.start);
        let to = g.saturating_add(1).saturating_mul(self.width).min(self.samples.end);
        self.join(c, ch.run, (from, to), look(&ch.bits))
    }

    /// Samples `from..to` of channel `c` drawn as `look` says: joined to the run open when they look the same and
    /// follow it, else the run open is drawn and one starts. Answers the run open after them.
    fn join(&mut self, c: usize, run: Option<(f64, f64, bool)>, (from, to): (u64, u64), look: Option<bool>) -> Option<(f64, f64, bool)> {
        let (from, to) = (from.max(self.samples.start), to.min(self.samples.end));
        let (Some(a), Some(z)) = ((self.along)(from), (self.along)(to)) else {
            return run;
        };
        match (run, look) {
            (Some((r0, r1, m)), Some(mixed)) if m == mixed && r1 >= a => Some((r0, z, m)),
            (run, look) => {
                if let Some((along0, along1, mixed)) = run {
                    self.out.push(BitRun { channel: c, lane: c, along0, along1, mixed });
                }
                look.map(|mixed| (a, z, mixed))
            }
        }
    }
}

/// The summary nodes of one stretch a frame folds into bits, and the samples no node covers, kept from frame to frame.
#[derive(Debug, Default)]
pub(super) struct NodeList {
    /// Each node's first sample, samples and its bits in [Self::bits].
    nodes: Vec<(u64, u64, Range<usize>)>,
    /// Each node's bits, its channels side by side.
    bits: Vec<BitStats>,
    /// Samples to read: no node covers them, or a node reaches past the stretch.
    raw: Vec<Range<u64>>,
    /// The pieces in sample order: first sample, whether raw, and index.
    order: Vec<(u64, bool, usize)>,
}

/// A piece of a stretch's samples, in sample order: a node's first sample, samples and bits per channel, or samples
/// to read.
pub(super) enum NodePiece<'n> {
    Node(u64, u64, &'n [BitStats]),
    Raw(Range<u64>),
}

impl NodeList {
    /// No pieces; the room kept.
    pub(super) fn clear(&mut self) {
        self.nodes.clear();
        self.bits.clear();
        self.raw.clear();
        self.order.clear();
    }

    /// Takes a node over `first..first + items` with `bits` per channel: whole where it lies inside the stretch's
    /// `samples`, else its part inside them is read as samples.
    pub(super) fn push(&mut self, first: u64, items: u64, bits: &[BitStats], samples: &Range<u64>) {
        let end = first.saturating_add(items);
        if first >= samples.start && end <= samples.end && !bits.is_empty() {
            let from = self.bits.len();
            self.bits.extend_from_slice(bits);
            self.nodes.push((first, items, from..self.bits.len()));
        } else {
            let part = first.max(samples.start)..end.min(samples.end);
            if !part.is_empty() {
                self.raw.push(part);
            }
        }
    }

    /// Takes `parts`, the samples no node covers, as far as they lie in `range`: read as samples.
    pub(super) fn uncovered(&mut self, parts: &[Range<u64>], range: &Range<u64>) {
        self.raw
            .extend(parts.iter().map(|p| p.start.max(range.start)..p.end.min(range.end)).filter(|p| !p.is_empty()));
    }

    /// The pieces in sample order.
    pub(super) fn in_order(&mut self) -> impl Iterator<Item = NodePiece<'_>> + '_ {
        self.order.clear();
        self.order.extend(self.nodes.iter().enumerate().map(|(k, n)| (n.0, false, k)));
        self.order.extend(self.raw.iter().enumerate().map(|(k, r)| (r.start, true, k)));
        self.order.sort_unstable();
        let Self { nodes, bits, raw, order } = &*self;
        order.iter().filter_map(move |&(_, is_raw, k)| {
            if is_raw {
                raw.get(k).cloned().map(NodePiece::Raw)
            } else {
                nodes
                    .get(k)
                    .map(|(first, items, b)| NodePiece::Node(*first, *items, bits.get(b.clone()).unwrap_or_default()))
            }
        })
    }
}
