//! How long the level under the pointer holds on a line of bits: where it last changed and where it changes next.
//!
//! A search goes back and ahead from the pointer's sample in growing steps: samples first, then the nodes of each
//! summary level, a bounded number of each. A line that changes nowhere near answers no level.

use std::ops::Range;

use eventfull_store::{BitStats, ChainReader, LayerStretch, NumberBufs, PieceSources, SummaryRead};

use super::bits::{NodeList, NodePiece};
use super::{SeriesLaneError, SeriesTrack};

/// Samples, then nodes of each summary level, a search looks at each way.
const STEP: u64 = 512;
/// Samples read at once at most: a longer stretch without nodes ends the search.
const SAMPLES_MAX: u64 = 4096;
/// Changes looked for each way: the level's own end, and the end of the level next to it.
const CHANGES: usize = 2;
/// The part of a period by which the levels before and after one may differ in a line that repeats.
const REPEAT_SLACK: u64 = 50;

/// The level a line of bits holds at a sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Level {
    /// Its first sample.
    pub(super) from: u64,
    /// The sample after its last.
    pub(super) to: u64,
    /// The end of the level after it, where the line repeats: the levels before and after are equally long.
    pub(super) repeats_at: Option<u64>,
}

/// Which way a search goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Back,
    Ahead,
}

impl Way {
    /// Where a search from sample `at` of `samples` starts: its own sample is part of either way.
    fn start(self, at: u64, samples: &Range<u64>) -> u64 {
        match self {
            Self::Ahead => at,
            Self::Back => at.saturating_add(1).min(samples.end),
        }
    }

    /// The next `room` samples from `at` on inside `samples`, out to a multiple of `grid`.
    fn window(self, at: u64, (room, grid): (u64, u64), samples: &Range<u64>) -> Range<u64> {
        match self {
            Self::Ahead => at..at.saturating_add(room).div_ceil(grid).saturating_mul(grid).min(samples.end),
            Self::Back => (at.saturating_sub(room) / grid * grid).max(samples.start)..at,
        }
    }

    /// Where the search goes on after `window`.
    fn past(self, window: &Range<u64>) -> u64 {
        match self {
            Self::Ahead => window.end,
            Self::Back => window.start,
        }
    }
}

/// What a search reads into.
#[derive(Debug, Default)]
struct Bufs {
    nodes: NodeList,
    summary: SummaryRead,
    raw: NumberBufs,
}

/// One channel's bits over a piece of samples: its first and last value and its changes in order, None where there are
/// more than its summary tells.
#[derive(Debug, Clone, Default)]
struct Part {
    ends: Option<(bool, bool)>,
    changes: Vec<Option<u64>>,
}

/// One channel's search.
#[derive(Debug, Clone, Default)]
struct Search {
    /// The value at the end of what was searched.
    edge: Option<bool>,
    /// The changes found, the nearest first; None where the summaries do not tell.
    found: Vec<Option<u64>>,
}

impl Part {
    /// A node from sample `first` with `bits`.
    fn node(first: u64, bits: &BitStats) -> Self {
        let (a, b) = (Some(first + bits.first_edge), Some(first + bits.last_edge));
        let changes = match bits.transitions {
            0 => Vec::new(),
            1 => vec![a],
            2 => vec![a, b],
            _ => vec![a, None, b],
        };
        Self { ends: Some((bits.first, bits.last)), changes }
    }

    /// Adds sample `i`.
    fn add(&mut self, i: u64, set: bool) {
        self.ends = match self.ends {
            None => Some((set, set)),
            Some((first, last)) => {
                if last != set {
                    self.changes.push(Some(i));
                }
                Some((first, set))
            }
        };
    }
}

impl Search {
    fn is_done(&self) -> bool {
        self.found.len() >= CHANGES || self.found.contains(&None)
    }

    /// Takes the next piece, over `samples`.
    fn take(&mut self, way: Way, samples: &Range<u64>, part: &Part) {
        let Some((first, last)) = part.ends else { return };
        let (near, far, at) = match way {
            Way::Ahead => (first, last, samples.start),
            Way::Back => (last, first, samples.end),
        };
        if self.edge.is_some_and(|v| v != near) {
            self.found.push(Some(at));
        }
        match way {
            Way::Ahead => self.found.extend(&part.changes),
            Way::Back => self.found.extend(part.changes.iter().rev()),
        }
        self.edge = Some(far);
    }

    /// The nearest change and the one after it.
    fn nearest(&self) -> (Option<u64>, Option<u64>) {
        let mut known = self.found.iter().map_while(|e| *e);
        (known.next(), known.next())
    }
}

/// The level each channel of `track` holds at sample `at` of stretch `ls`, None for one whose start or end is not
/// found near.
pub(super) fn levels<P: PieceSources>(
    chain: &ChainReader<P>,
    (track, ls): (&SeriesTrack, &LayerStretch),
    at: u64,
) -> Result<Vec<Option<Level>>, SeriesLaneError> {
    let mut bufs = Bufs::default();
    let back = search(chain, (track, ls), (at, Way::Back), &mut bufs)?;
    let ahead = search(chain, (track, ls), (at, Way::Ahead), &mut bufs)?;
    Ok(back.iter().zip(&ahead).map(|(b, a)| level(b.nearest(), a.nearest())).collect())
}

/// The level between the changes before a sample and those after it, each the nearest first.
fn level(before: (Option<u64>, Option<u64>), after: (Option<u64>, Option<u64>)) -> Option<Level> {
    let (from, to) = (before.0?, after.0?);
    let repeats_at = before.1.zip(after.1).and_then(|(first, end)| {
        let slack = ((end - from) / REPEAT_SLACK).max(1);
        ((from - first).abs_diff(end - to) <= slack).then_some(end)
    });
    Some(Level { from, to, repeats_at })
}

/// The changes of each channel from sample `at` on, one way.
fn search<P: PieceSources>(
    chain: &ChainReader<P>,
    (track, ls): (&SeriesTrack, &LayerStretch),
    (at, way): (u64, Way),
    bufs: &mut Bufs,
) -> Result<Vec<Search>, SeriesLaneError> {
    let samples = ls.samples();
    let levels = track.levels_of(ls.source);
    let mut channels = vec![Search::default(); track.channels.max(1)];
    let mut at = way.start(at, &samples);
    for (k, step) in std::iter::once(None).chain(levels.iter().map(Some)).enumerate() {
        let size = step.map_or(1, |(_, size)| *size);
        // a step ends where a node of the next level starts
        let grid = levels.get(k).map_or(1, |(_, size)| *size).max(1);
        let grid = if step.is_none() && grid > SAMPLES_MAX { 1 } else { grid };
        let room = size.saturating_mul(STEP);
        let window = way.window(at, (room, grid), &samples);
        if window.is_empty() {
            break;
        }
        let Bufs { nodes, summary, raw } = bufs;
        nodes.clear();
        match step {
            Some((lvl, _)) => {
                chain.series_reads(track.track)?.visit_grouped(*lvl, window.clone(), 0, summary, |node| {
                    nodes.push(node.first_item, node.items, node.bits, &window);
                })?;
                nodes.uncovered(&summary.uncovered, &window);
            }
            None => nodes.uncovered(std::slice::from_ref(&window), &window),
        }
        let mut pieces: Vec<NodePiece<'_>> = nodes.in_order().collect();
        if way == Way::Back {
            pieces.reverse();
        }
        for piece in &pieces {
            let Some((over, parts)) = read(chain, track, (piece, channels.as_slice()), raw)? else {
                return Ok(channels);
            };
            for (c, part) in channels.iter_mut().zip(&parts) {
                c.take(way, &over, part);
            }
            if channels.iter().all(Search::is_done) {
                return Ok(channels);
            }
        }
        at = way.past(&window);
    }
    Ok(channels)
}

/// The samples a piece covers and each channel's part over them.
type Read = (Range<u64>, Vec<Part>);

/// The samples of `piece` and each channel's part over them; None where they are too many to read. A node with more
/// changes than its summary tells is read as samples where a search of `channels` still goes on in it.
fn read<P: PieceSources>(
    chain: &ChainReader<P>,
    track: &SeriesTrack,
    (piece, channels): (&NodePiece<'_>, &[Search]),
    raw: &mut NumberBufs,
) -> Result<Option<Read>, SeriesLaneError> {
    let over = match piece {
        NodePiece::Raw(r) => r.clone(),
        NodePiece::Node(first, items, bits) => {
            let over = *first..first.saturating_add(*items);
            let more = channels.iter().zip(*bits).any(|(c, b)| !c.is_done() && b.transitions > 2);
            if !more || *items > SAMPLES_MAX {
                return Ok(Some((over, bits.iter().map(|b| Part::node(*first, b)).collect())));
            }
            over
        }
    };
    if over.end - over.start > SAMPLES_MAX {
        return Ok(None);
    }
    let n = channels.len();
    let mut parts = vec![Part::default(); n];
    chain.visit_numbers(track.track, over.clone(), raw, &mut |first, values| {
        for (i, sample) in (first..).zip(values.chunks_exact(n)) {
            for (part, v) in parts.iter_mut().zip(sample) {
                part.add(i, *v != 0.0);
            }
        }
    })?;
    Ok(Some((over, parts)))
}

#[cfg(test)]
mod tests {
    use super::{Level, Part, Search, Way, level};

    /// A line that repeats says where its period ends; one whose neighbours differ holds a level and no period.
    #[test]
    fn a_level_repeats_where_its_neighbours_are_equally_long() {
        let repeats_at = |before, after| level(before, after).expect("a level").repeats_at;
        assert_eq!(repeats_at((Some(100), Some(50)), (Some(150), Some(200))), Some(200));
        assert_eq!(repeats_at((Some(100), Some(50)), (Some(150), Some(201))), Some(201), "a sample off");
        assert_eq!(repeats_at((Some(100), Some(50)), (Some(150), Some(260))), None);
        assert_eq!(repeats_at((Some(100), None), (Some(150), Some(200))), None);
        assert_eq!(level((None, None), (Some(150), None)), None, "no start, no level");
        assert_eq!(level((Some(1), None), (Some(9), None)), Some(Level { from: 1, to: 9, repeats_at: None }));
    }

    /// A change on the border of two pieces is found either way.
    #[test]
    fn a_change_between_two_pieces_is_found() {
        let of = |first: u64, bits: &[bool]| {
            let mut p = Part::default();
            for (i, b) in (first..).zip(bits) {
                p.add(i, *b);
            }
            p
        };
        let (low, high) = (of(0, &[false; 4]), of(4, &[true, true, false, false]));
        let mut ahead = Search::default();
        ahead.take(Way::Ahead, &(0..4), &low);
        ahead.take(Way::Ahead, &(4..8), &high);
        assert_eq!(ahead.nearest(), (Some(4), Some(6)));
        let mut back = Search::default();
        back.take(Way::Back, &(4..8), &high);
        back.take(Way::Back, &(0..4), &low);
        assert_eq!(back.nearest(), (Some(6), Some(4)));
    }
}
