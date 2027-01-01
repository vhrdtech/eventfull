//! Where a closed run's tracks end, as its describe item keeps it ([RunDescribe::ends](eventfull_core::RunDescribe), CORE-251).
//!
//! Each track's writer notes its end as it seals ([NotedSeries], [NotedEvents]), so a close puts them without reading
//! the file. They are a hint: a reader holds each entry against the track's index before it uses it.

use eventfull_core::{ChainRef, EndStretch, FileEnd, RUN_ENDS_BYTES_MAX, TRACK_END_STRETCHES_MAX, TrackEndOwned, TrackId};
use exact_units::Ratio64;
use shrink_wrap::SerializeShrinkWrapOwned;
use ww_tape::{ItemNum, SeriesGrid, SeriesTimeline};

use crate::chain::ClosedPiece;

/// The sealed stretches of a series track written from its first sample, as its writer notes them: joined as a reader
/// joins the chunks ([SeriesTimeline::push]).
pub(crate) struct NotedSeries {
    /// None once the stretches are more than an entry holds, or a chunk did not join
    timeline: Option<SeriesTimeline>,
}

impl NotedSeries {
    /// Of a series of `period` ticks a sample with no sample sealed yet.
    pub fn new(period: Ratio64) -> Self {
        Self { timeline: Some(SeriesTimeline::new(period)) }
    }

    /// Of a series whose earlier samples another session sealed: it gets no entry.
    pub fn unknown() -> Self {
        Self { timeline: None }
    }

    /// A chunk of `count` samples from `first_item` on `grid` was sealed.
    pub fn sealed(&mut self, first_item: u64, count: u32, grid: SeriesGrid) {
        let Some(timeline) = &mut self.timeline else { return };
        if timeline.push(ItemNum::new(first_item), count, grid).is_err() || timeline.stretches().len() > TRACK_END_STRETCHES_MAX {
            self.timeline = None;
        }
    }

    /// The end of `track`, a series in the shared chain; None without a sample or once nothing is noted.
    pub fn end(&self, track: TrackId) -> Option<TrackEndOwned> {
        series_end(track, self.timeline.as_ref()?)
    }
}

/// The end of series `track` in the shared chain as `timeline` has it; None without a sample, for more stretches than
/// [TRACK_END_STRETCHES_MAX] and where the last sample has no tick.
pub(crate) fn series_end(track: TrackId, timeline: &SeriesTimeline) -> Option<TrackEndOwned> {
    let stretches = timeline.stretches();
    let (first, last) = (stretches.first()?, stretches.last()?);
    if stretches.len() > TRACK_END_STRETCHES_MAX {
        return None;
    }
    let tick = last.grid.tick(timeline.period(), ItemNum::new(last.end_item.get().checked_sub(1)?))?;
    let stretches = stretches.iter().map(|s| EndStretch {
        first_item: s.first_item.get(),
        end_item: s.end_item.get(),
        grid_index: s.grid.grid_index,
        grid_tick: s.grid.grid_tick,
        scale: s.grid.scale,
    });
    Some(TrackEndOwned {
        track,
        chain: ChainRef::Shared,
        first_item: first.first_item.get(),
        end_item: last.end_item.get(),
        last_tick: Some(tick),
        latest_end: Some(tick),
        stretches: stretches.collect(),
        files: Vec::new(),
    })
}

/// The timeline `end` states of a series of `period` ticks a sample; None for an entry that breaks a rule. An entry is
/// read from a file, so nothing of it is trusted: its stretches are at most [TRACK_END_STRETCHES_MAX], each holds a
/// sample, they follow each other from `first_item` to `end_item` with no sample twice or left out, every sample has a
/// tick, and the last sample's is the one stated.
///
/// It takes a step for every `u32::MAX` samples stated: a caller first holds the entry's items against the track's index.
pub(crate) fn stated_timeline(end: &TrackEndOwned, period: Ratio64) -> Option<SeriesTimeline> {
    let (first, last) = (end.stretches.first()?, end.stretches.last()?);
    if end.stretches.len() > TRACK_END_STRETCHES_MAX || first.first_item != end.first_item || last.end_item != end.end_item {
        return None;
    }
    let mut timeline = SeriesTimeline::new(period);
    let mut at = end.first_item;
    for s in &end.stretches {
        if s.first_item != at || s.end_item <= s.first_item {
            return None;
        }
        let grid = SeriesGrid::start(s.grid_index, s.grid_tick, s.scale);
        while at < s.end_item {
            let count = u32::try_from(s.end_item - at).unwrap_or(u32::MAX);
            timeline.push(ItemNum::new(at), count, grid).ok()?;
            at += u64::from(count);
        }
    }
    let tick = timeline.stretches().last()?.grid.tick(period, ItemNum::new(end.end_item.checked_sub(1)?))?;
    (end.last_tick == Some(tick)).then_some(timeline)
}

/// Where the sealed items of an events track written from its first item end, as its writer notes it.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct NotedEvents {
    last_tick: Option<i64>,
    latest_end: Option<i64>,
}

impl NotedEvents {
    /// A chunk whose newest item starts at `last_tick`, its items ending by `latest_end`, was sealed.
    pub fn sealed(&mut self, last_tick: i64, latest_end: i64) {
        self.last_tick = Some(self.last_tick.map_or(last_tick, |t| t.max(last_tick)));
        self.latest_end = Some(self.latest_end.map_or(latest_end, |t| t.max(latest_end)));
    }

    /// The end of `track` of `items` sealed items; None without one.
    pub fn end(&self, track: TrackId, items: u64) -> Option<TrackEndOwned> {
        self.last_tick?;
        Some(TrackEndOwned {
            track,
            chain: ChainRef::Shared,
            first_item: 0,
            end_item: items,
            last_tick: self.last_tick,
            latest_end: self.latest_end,
            stretches: Vec::new(),
            files: Vec::new(),
        })
    }
}

/// `end` as the end of a track whose stream file closed as `pieces`: one file each, in the chain's order. Of a folder with a file
/// per piece, which may go one by one, the newest alone.
pub(crate) fn in_stream(end: TrackEndOwned, pieces: &[ClosedPiece]) -> TrackEndOwned {
    let is_folder = pieces.iter().skip(1).any(|p| p.piece.start == 0);
    let stated = if is_folder {
        pieces.split_last().map_or(pieces, |(last, _)| std::slice::from_ref(last))
    } else {
        pieces
    };
    let files = stated.iter().map(|p| FileEnd { bytes: p.piece.start.saturating_add(p.piece.len) });
    TrackEndOwned {
        chain: ChainRef::Stream(end.track),
        files: files.collect(),
        ..end
    }
}

/// The first of `ends` that fit [RUN_ENDS_BYTES_MAX] as encoded: the tracks after them get no entry.
pub(crate) fn within_bytes(ends: Vec<TrackEndOwned>) -> Vec<TrackEndOwned> {
    let mut bytes = 0usize;
    let fits = |end: &TrackEndOwned| {
        bytes = bytes.saturating_add(end.to_ww_bytes_owned().map_or(usize::MAX, |b| b.len()));
        bytes <= RUN_ENDS_BYTES_MAX
    };
    ends.into_iter().take_while(fits).collect()
}
