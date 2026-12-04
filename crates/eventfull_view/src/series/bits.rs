//! A series of bits as a digital lane: a thin row per channel, filled where the bit is set, empty where it is clear.
//!
//! A sample holds its value until the next sample. Zoomed out, samples are folded into groups of a power of two
//! samples on a grid from sample 0 ([super::column_width]), so a pan never moves a group: a group whose samples are
//! all set is filled, one whose samples differ is filled lighter ([BitRun::mixed]), one all clear stays empty.
//! Neighbouring groups of one look join into one [BitRun].

use std::ops::Range;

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
        });
    }
}

/// One channel's fold: the group being folded and the run being drawn.
#[derive(Debug, Clone, Copy)]
struct Chan {
    /// The group's index on the grid; None before the first sample.
    group: Option<u64>,
    /// Some sample of the group is set.
    any: bool,
    /// Every sample of the group is set.
    all: bool,
    /// The run open: from, to and whether it is mixed.
    run: Option<(f64, f64, bool)>,
}

impl Chan {
    const EMPTY: Self = Self { group: None, any: false, all: true, run: None };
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
            let g = i / self.width;
            for (c, v) in sample.iter().enumerate() {
                let Some(ch) = self.chans.get(c).copied() else { continue };
                let ch = match ch.group {
                    Some(h) if h == g => ch,
                    Some(h) => Chan { group: Some(g), any: false, all: true, run: self.close(c, h, ch) },
                    None => Chan { group: Some(g), ..ch },
                };
                let set = *v != 0.0;
                if let Some(x) = self.chans.get_mut(c) {
                    *x = Chan { any: ch.any || set, all: ch.all && set, ..ch };
                }
            }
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

    /// Closes group `g` of channel `c`, folded as `ch` says: joined to the run open when it looks the same and
    /// follows it, else the run open is drawn and one starts. Answers the run open after it.
    fn close(&mut self, c: usize, g: u64, ch: Chan) -> Option<(f64, f64, bool)> {
        let from = g.saturating_mul(self.width).max(self.samples.start);
        let to = g.saturating_add(1).saturating_mul(self.width).min(self.samples.end);
        let look = match (ch.all, ch.any) {
            (true, _) => Some(false),
            (false, true) => Some(true),
            (false, false) => None,
        };
        let (Some(a), Some(z)) = ((self.along)(from), (self.along)(to)) else {
            return ch.run;
        };
        match (ch.run, look) {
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
