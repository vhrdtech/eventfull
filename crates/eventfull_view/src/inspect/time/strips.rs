//! What each layer of a track covers, and its holes.

use eventfull_core::{RunId, TrackId, TrackKindOwned};
use eventfull_store::{ChunksExplain, Damage, Hole, HoleWhy, Store, StoreError, Stretch, StretchKind, Timeline, TimelineTrack, TrackState};
use eventfull_time::{Clock, Tick, TickSpan};

use super::{length_text, span_text};
use crate::holes::{HoleKind, missing_text, why_text};
use crate::inspect::made_from::run_short;

/// The most layers [TimeFacts](super::TimeFacts) keeps a strip of, the newest.
pub const STRIPS_MAX: usize = 32;
/// The most marks a strip has of its data, and of each kind of hole: neighbours closer than one of as many parts of
/// the track's span are one mark.
pub const STRIP_MARKS_MAX: usize = 512;
/// The most holes the table lists.
pub const HOLE_ROWS_MAX: usize = 100;

/// A mark of a [Strip].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StripMark {
    /// The ticks it is drawn over, held to the track's span.
    pub span: TickSpan,
    /// The kind of hole; None for data the layer shows.
    pub hole: Option<HoleKind>,
    /// The holes or stretches it draws.
    pub count: usize,
}

/// A layer of a track along time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Strip {
    /// The run shown.
    pub run: RunId,
    /// Its producer's name; empty where its record does not read.
    pub maker: String,
    /// Whether the run is being written.
    pub live: bool,
    /// What the run lacks, in a sentence; None for one that gives all its data.
    pub trouble: Option<String>,
    /// The ticks the layer reaches, held to the track's span: where nothing marks it, a newer layer lies over it.
    pub reach: Option<TickSpan>,
    /// The reach in words.
    pub covers: String,
    /// Its data, then its holes, each in order of start.
    pub marks: Vec<StripMark>,
}

impl Strip {
    /// The strip's name: its producer and the first digits of its run.
    pub fn name(&self) -> String {
        if self.maker.is_empty() {
            run_short(self.run)
        } else {
            format!("{} {}", self.maker, run_short(self.run))
        }
    }
}

/// The holes of one kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoleCount {
    /// Their kind.
    pub kind: HoleKind,
    /// How many there are.
    pub count: usize,
    /// How long they are together, over the track's span.
    pub length: String,
}

/// A hole of the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoleRow {
    /// Its kind; [HoleKind::title] is its name.
    pub kind: HoleKind,
    /// Why it has no data, in a sentence.
    pub why: String,
    /// The run of its layer.
    pub run: RunId,
    /// Where it starts and ends, in words.
    pub at: String,
    /// How long it is; empty for one with an open end.
    pub length: String,
    /// The tick its start is drawn at.
    pub start: Tick,
}

/// The layers of a track.
pub(super) struct Layers {
    pub span: Option<TickSpan>,
    pub strips: Vec<Strip>,
    pub left: usize,
    pub counts: Vec<HoleCount>,
    pub holes: Vec<HoleRow>,
    /// Stretches between the layers no run covers, and the ticks they take
    pub bare: (usize, i128),
}

fn ticks(span: TickSpan) -> i128 {
    i128::from(span.end().0) - i128::from(span.start().0)
}

/// What reads found damaged of `track` in run `run`, over `span`: from the directory and the verdicts, no chunk is
/// read. Empty for a run that does not open: its layer is a hole whole.
fn damage(store: &Store, (run, track): (RunId, TrackId), span: TickSpan) -> Vec<Hole> {
    let explained = || {
        let described = store.described(run)?;
        let run = store.read_run(run)?;
        let chain = run.chain_of(track);
        let Some(def) = described.track_by_id(track) else {
            return Ok(ChunksExplain::default());
        };
        match &def.kind {
            TrackKindOwned::Events(_) => Ok(chain.event_reads(track)?.explain(span, 1)),
            TrackKindOwned::Series(g) if g.axes.is_empty() => {
                let (timeline, _) = chain.series_timeline(track)?;
                let end = timeline.stretches().last().map_or(0, |s| s.end_item.get());
                Ok(chain.series_reads(track)?.explain(0..end, 1))
            }
            TrackKindOwned::Series(_) => chain.explain_grid(track, chain.grid_index(track)?.items(), 1),
            TrackKindOwned::Bytes | TrackKindOwned::Unknown(_) => Ok(ChunksExplain::default()),
        }
    };
    let explained: Result<ChunksExplain, StoreError> = explained();
    let hole = |s: Stretch| {
        let span = TickSpan::new(Tick(s.ticks.0), Tick(s.ticks.1.saturating_add(1)))?;
        let nowhere = || Damage::new(0, 0, 0).with_ordinals(s.ordinals.start, s.ordinals.end);
        let why = HoleWhy::Damaged(s.place.unwrap_or_else(nowhere));
        Some(Hole { layer: run, run, span, why })
    };
    let stretches = explained.map(|e| e.stretches).unwrap_or_default();
    stretches.into_iter().filter(|s| s.kind == StretchKind::Damaged).filter_map(hole).collect()
}

/// The layers of `track`, whose ticks count `clock`.
pub(super) fn read(store: &Store, (timeline, track): (&Timeline, &TimelineTrack), clock: &Clock) -> Result<Layers, StoreError> {
    let mut span: Option<TickSpan> = None;
    for layer in &track.layers {
        if let Some(reach) = layer.reach
            && let Some(held) = held_reach(timeline, (track, layer.run), reach)?
        {
            span = Some(span.map_or(held, |s| s.hull(held)));
        }
    }
    let mut holes = track.holes(None);
    if let Some(span) = span {
        let given = track.layers.iter().rev().take(STRIPS_MAX).filter(|l| l.state.gives());
        holes.extend(given.flat_map(|l| damage(store, (l.run, track.id), span)));
    }
    holes.sort_by_key(|h| (h.span.start(), h.span.end()));
    holes.dedup();

    let live = store.snapshot()?.runs;
    let covered = span.map(|s| track.coverage(s)).unwrap_or_default();
    let mut strips = Vec::new();
    for layer in track.layers.iter().rev().take(STRIPS_MAX) {
        let reach = layer.reach.zip(span).and_then(|(r, s)| r.intersect(s));
        let owned = covered.iter().filter(|c| c.owner.is_some_and(|o| o.run == layer.run));
        let owned = owned.filter_map(|c| c.span.intersect(reach?)).filter(|s| !s.is_instant() || reach == Some(*s));
        let mut marks = Vec::new();
        if layer.state.gives() {
            joined(owned.map(|s| (s, None)), span, &mut marks);
        }
        for kind in HoleKind::ALL {
            let of_kind = holes.iter().filter(|h| h.layer == layer.run && HoleKind::of(&h.why) == kind);
            joined(of_kind.filter_map(|h| Some((h.span.intersect(reach?)?, Some(kind)))), span, &mut marks);
        }
        strips.push(Strip {
            run: layer.run,
            maker: store.run_record(layer.run).map(|r| r.producer.id).unwrap_or_default(),
            live: live.contains_key(&layer.run),
            trouble: match layer.state {
                TrackState::Present => None,
                TrackState::Partial { why, .. } => Some(why_text(&HoleWhy::Backfill(why))),
                TrackState::Missing(m) => Some(format!("The run {}.", missing_text(m))),
                TrackState::Pruned => Some(why_text(&HoleWhy::Pruned)),
            },
            covers: layer.reach.map_or_else(|| "nothing".to_owned(), |r| span_text(clock, r)),
            reach,
            marks,
        });
    }
    let bare = covered.iter().filter(|c| c.owner.is_none() && !in_hole(&holes, c.span));
    Ok(Layers {
        bare: bare.fold((0, 0), |(n, t), c| (n + 1, t + ticks(c.span))),
        counts: counts(&holes, clock, span),
        holes: rows(&holes, clock, span),
        left: track.layers.len().saturating_sub(STRIPS_MAX),
        span,
        strips,
    })
}

/// Whether a hole of `holes` lies over the start of `span`: a stretch its run recorded nothing in has no owner.
fn in_hole(holes: &[Hole], span: TickSpan) -> bool {
    holes.iter().any(|h| h.span.start() <= span.start() && h.span.end() > span.start())
}

/// `reach` of run `run`, an open end held to the run's items; None where neither says.
fn held_reach(timeline: &Timeline, (track, run): (&TimelineTrack, RunId), reach: TickSpan) -> Result<Option<TickSpan>, StoreError> {
    let (start, end) = (reach.start(), reach.end());
    if start.0 > i64::MIN && end.0 < i64::MAX {
        return Ok(Some(reach));
    }
    let extent = timeline.run_extent(run, track.id)?.filter(|e| Some(e.clock) == track.clock);
    let Some(items) = extent.map(|e| e.span) else {
        // a run that gives no items: the one end it has, or nothing
        return Ok([start, end].into_iter().find(|t| t.0 > i64::MIN && t.0 < i64::MAX).map(TickSpan::instant));
    };
    let start = if start.0 == i64::MIN { items.start() } else { start };
    let end = if end.0 == i64::MAX { items.end().max(start) } else { end };
    Ok(TickSpan::new(start.min(end), end))
}

/// Adds the marks of `spans`, in order of start and of one kind, to `out`: those closer than a part of
/// [STRIP_MARKS_MAX] of `whole` as one.
fn joined(spans: impl Iterator<Item = (TickSpan, Option<HoleKind>)>, whole: Option<TickSpan>, out: &mut Vec<StripMark>) {
    let near = whole.map_or(0, ticks) / STRIP_MARKS_MAX as i128;
    let first = out.len();
    for (span, hole) in spans {
        match out.get_mut(first..).and_then(<[StripMark]>::last_mut) {
            Some(m) if i128::from(span.start().0) - i128::from(m.span.end().0) < near => {
                m.span = m.span.hull(span);
                m.count += 1;
            }
            _ => out.push(StripMark { span, hole, count: 1 }),
        }
    }
}

fn counts(holes: &[Hole], clock: &Clock, span: Option<TickSpan>) -> Vec<HoleCount> {
    let of_kind = |kind| {
        let mine = holes.iter().filter(move |h| HoleKind::of(&h.why) == kind);
        let long: i128 = mine.clone().filter_map(|h| h.span.intersect(span?)).map(ticks).sum();
        let count = mine.count();
        let length = crate::time_text::duration_on(clock, long).to_string();
        (count > 0).then_some(HoleCount { kind, count, length })
    };
    HoleKind::ALL.into_iter().filter_map(of_kind).collect()
}

fn rows(holes: &[Hole], clock: &Clock, span: Option<TickSpan>) -> Vec<HoleRow> {
    let mut kept: Vec<&Hole> = holes.iter().collect();
    if kept.len() > HOLE_ROWS_MAX {
        kept.sort_by_key(|h| std::cmp::Reverse(ticks(h.span)));
        kept.truncate(HOLE_ROWS_MAX);
        kept.sort_by_key(|h| (h.span.start(), h.span.end()));
    }
    let row = |h: &Hole| HoleRow {
        kind: HoleKind::of(&h.why),
        why: why_text(&h.why),
        run: h.layer,
        at: span_text(clock, h.span),
        length: length_text(clock, h.span),
        start: span.map_or(h.span.start(), |s| h.span.start().clamp(s.start(), s.end())),
    };
    kept.into_iter().map(row).collect()
}

#[cfg(test)]
mod tests {
    use eventfull_core::Eviction;
    use eventfull_store::Missing;

    use super::*;

    const RUN: RunId = RunId { record: [1; 16], nonce: 1 };

    fn hole(from: i64, to: i64, why: HoleWhy) -> Hole {
        let span = TickSpan::new(Tick(from), Tick(to)).expect("ordered");
        Hole { layer: RUN, run: RUN, span, why }
    }

    fn clock() -> Clock {
        eventfull_samples::ns_clock().expect("a clock")
    }

    #[test]
    fn each_kind_of_hole_has_its_count_and_its_words() {
        let span = TickSpan::new(Tick(0), Tick(100)).expect("ordered");
        let gone = Eviction {
            span,
            bytes_max: exact_units::Bytes::new(1_000),
            first: Tick(0),
            last: Tick(10),
        };
        let whys = [
            HoleWhy::Missing(Missing::Gone),
            HoleWhy::Backfill(Missing::Unreadable),
            HoleWhy::Damaged(Damage::new(0, 64, 512)),
            HoleWhy::Pruned,
            HoleWhy::Gap,
            HoleWhy::Evicted(gone),
        ];
        let holes: Vec<Hole> = (0_i64..).zip(whys).map(|(k, why)| hole(k * 10, k * 10 + 5, why)).collect();
        let counts = counts(&holes, &clock(), Some(span));
        let kinds: Vec<HoleKind> = counts.iter().map(|c| c.kind).collect();
        assert_eq!(kinds, HoleKind::ALL);
        assert!(counts.iter().all(|c| c.count == 1 && c.length == "5 ns"), "{counts:?}");
        for (row, hole) in rows(&holes, &clock(), Some(span)).iter().zip(&holes) {
            assert_eq!((row.kind, &row.why), (HoleKind::of(&hole.why), &why_text(&hole.why)));
        }
    }

    #[test]
    fn a_table_cut_keeps_the_longest_in_order() {
        let many = i64::try_from(HOLE_ROWS_MAX).expect("small") + 20;
        let holes: Vec<Hole> = (0..many).map(|k| hole(k * 1_000, k * 1_000 + 1 + k, HoleWhy::Gap)).collect();
        let rows = rows(&holes, &clock(), None);
        assert_eq!(rows.len(), HOLE_ROWS_MAX);
        assert_eq!(rows.first().map(|r| r.start), Some(Tick(20_000)), "the 20 shortest are left out");
        assert!(rows.is_sorted_by_key(|r| r.start));
    }

    #[test]
    fn a_strip_of_many_holes_keeps_a_bounded_number_of_marks() {
        let whole = TickSpan::new(Tick(0), Tick(1_000_000));
        let spans = (0..100_000).filter_map(|k| Some((TickSpan::new(Tick(k * 10), Tick(k * 10 + 1))?, Some(HoleKind::Gap))));
        let mut marks = Vec::new();
        joined(spans, whole, &mut marks);
        assert!(marks.len() <= STRIP_MARKS_MAX, "{}", marks.len());
        assert_eq!(marks.iter().map(|m| m.count).sum::<usize>(), 100_000);
    }
}
