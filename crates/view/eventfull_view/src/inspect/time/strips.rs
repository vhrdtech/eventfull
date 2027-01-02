//! What each layer of a track covers, and its holes.

use eventfull_core::{Ends, RunId, TrackId, TrackKindOwned};
use eventfull_store::{Covered, Hole, HoleWhy, Store, StoreError, Timeline, TimelineTrack, TrackState};
use eventfull_time::{Clock, Tick, TickSpan};

use super::{damage, length_text, span_text};
use crate::holes::{HoleKind, missing_text, why_text};
use crate::inspect::end_after;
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
    /// How long they are together, over the track's span; empty for a track without one.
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
    /// The tick its start is drawn at; None for one with an open start on a track without a span.
    pub start: Option<Tick>,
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
    /// Damage of a layer was left out, [DAMAGE_MAX](damage::DAMAGE_MAX) listed
    pub damage_left: bool,
}

fn ticks(span: TickSpan) -> i128 {
    i128::from(span.end().0) - i128::from(span.start().0)
}

/// `span` of run `run`'s layer, to where the data ends where it ends as the run's items do, which the store counts to one
/// tick past the last start at least; else as it is, and where the kind is not known.
fn ended(
    (store, timeline): (&Store, &Timeline),
    (track, run): (&TimelineTrack, RunId),
    kind: Option<&TrackKindOwned>,
    span: TickSpan,
) -> Result<TickSpan, StoreError> {
    let Some(kind) = kind.filter(|_| !span.is_instant()) else {
        return Ok(span);
    };
    let extent = timeline.run_extent(run, track.id)?.filter(|e| Some(e.clock) == track.clock);
    if extent.is_none_or(|e| e.span.end() != span.end()) {
        return Ok(span);
    }
    let last = Tick(span.end().0.saturating_sub(1));
    let end = match kind {
        TrackKindOwned::Events(e) if e.ends == Ends::Spans && latest_end(store, (run, track.id)) != Some(last) => span.end(),
        _ => end_after(kind, last),
    };
    Ok(TickSpan::new(span.start(), end.max(span.start())).unwrap_or(span))
}

/// The latest end of the items `run` holds of an events track, late ones with them, an instant's its start; None where it does not read.
fn latest_end(store: &Store, (run, track): (RunId, TrackId)) -> Option<Tick> {
    store.read_joined(run).ok()?.events(track).ok()?.latest_end().map(Tick)
}

/// The layers of `track`, of `kind`, whose ticks count `clock`.
pub(super) fn read(
    store: &Store,
    (timeline, track): (&Timeline, &TimelineTrack),
    (clock, kind): (&Clock, Option<&TrackKindOwned>),
) -> Result<Layers, StoreError> {
    let mut held = Vec::with_capacity(track.layers.len());
    for layer in &track.layers {
        if let Some(reach) = layer.reach
            && let Some(span) = held_reach(timeline, (track, layer.run), reach)?
        {
            held.push((layer.run, span));
        }
    }
    // as the store counts it; and to where the data of the layers that reach furthest ends
    let counted = held.iter().map(|(_, s)| *s).reduce(TickSpan::hull);
    let mut span: Option<TickSpan> = None;
    for (run, last) in held.iter().filter(|(_, s)| counted.is_some_and(|c| c.end() == s.end())) {
        let last = ended((store, timeline), (track, *run), kind, *last)?;
        span = Some(span.map_or(last, |s| s.hull(last)));
    }
    let span = span.zip(counted).and_then(|(s, c)| TickSpan::new(c.start(), s.end()));
    let covered = counted.map(|s| track.coverage(s)).unwrap_or_default();
    let mut holes = track.holes(None);
    let mut damage_left = false;
    for layer in track.layers.iter().rev().take(STRIPS_MAX).filter(|l| l.state.gives()) {
        damage_left |= damage::add_holes(store, (track, layer.run), &covered, &mut holes);
    }
    holes.sort_by_key(|h| (h.span.start(), h.span.end()));
    holes.dedup();

    let live = store.snapshot()?.runs;
    let mut strips = Vec::new();
    for layer in track.layers.iter().rev().take(STRIPS_MAX) {
        let to_end = match layer.reach {
            Some(r) => Some(ended((store, timeline), (track, layer.run), kind, r)?),
            None => None,
        };
        let reach = to_end.zip(span).and_then(|(r, s)| r.intersect(s));
        // what ends with the layer's last sample lasts as long as that
        let lasting = |s: TickSpan| {
            let end = match (layer.reach, to_end) {
                (Some(r), Some(e)) if s.end() == r.end() => e.end(),
                // an open end, held to the data
                _ if counted.is_some_and(|c| c.end() == s.end()) => span.map_or(s.end(), |all| all.end()),
                _ => s.end(),
            };
            TickSpan::new(s.start(), end.max(s.end())).unwrap_or(s)
        };
        let owned = covered.iter().filter(|c| c.owner.is_some_and(|o| o.run == layer.run));
        let owned = owned.filter_map(|c| Some((c.span, lasting(c.span).intersect(reach?)?)));
        let owned = owned.filter(|(whole, s)| !whole.is_instant() || reach == Some(*s)).map(|(_, s)| s);
        let mut marks = Vec::new();
        if layer.state.gives() {
            joined(owned.map(|s| (s, None)), span, &mut marks);
        }
        for kind in HoleKind::ALL {
            let of_kind = holes.iter().filter(|h| h.layer == layer.run && HoleKind::of(&h.why) == kind);
            joined(of_kind.filter_map(|h| Some((lasting(h.span).intersect(reach?)?, Some(kind)))), span, &mut marks);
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
            covers: to_end.map_or_else(|| "nothing".to_owned(), |r| span_text(clock, r)),
            reach,
            marks,
        });
    }
    Ok(Layers {
        bare: bare(&covered, &holes),
        counts: counts(&holes, clock, span),
        holes: rows(&holes, clock, span),
        left: track.layers.len().saturating_sub(STRIPS_MAX),
        span,
        strips,
        damage_left,
    })
}

/// The stretches of `covered` no run owns, and the ticks they take: without those that start in a hole of `holes`,
/// as a stretch does that its run recorded nothing in. Both are in order of start, and gone through once.
fn bare(covered: &[Covered], holes: &[Hole]) -> (usize, i128) {
    let mut holes = holes.iter().peekable();
    let mut held = Tick(i64::MIN);
    let (mut count, mut long) = (0, 0);
    for c in covered.iter().filter(|c| c.owner.is_none()) {
        while let Some(h) = holes.next_if(|h| h.span.start() <= c.span.start()) {
            held = held.max(h.span.end());
        }
        if held <= c.span.start() {
            count += 1;
            long += ticks(c.span);
        }
    }
    (count, long)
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
        let length = span.map(|_| crate::time_text::duration_on(clock, long).to_string()).unwrap_or_default();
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
        start: match span {
            Some(s) => Some(h.span.start().clamp(s.start(), s.end())),
            None => Some(h.span.start()).filter(|t| t.0 > i64::MIN),
        },
    };
    kept.into_iter().map(row).collect()
}

#[cfg(test)]
mod tests {
    use eventfull_core::{Eviction, FactRef, KeepWindow};
    use eventfull_store::{Damage, KeepHole, KeepHoleWhy, Missing};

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
        let span = TickSpan::new(Tick(0), Tick(110)).expect("ordered");
        let gone = Eviction {
            span,
            bytes_max: exact_units::Bytes::new(1_000),
            first: Tick(0),
            last: Tick(10),
        };
        let limit = exact_units::Bytes::new(1_000);
        let dropped = |why| {
            HoleWhy::Dropped(KeepHole {
                span,
                items: (0, 1),
                bytes: limit,
                rule: FactRef { run: hole(0, 1, HoleWhy::Gap).run, ordinal: 1 },
                why,
                from: Tick(0),
                to: Tick(0),
            })
        };
        let whys = [
            HoleWhy::Missing(Missing::Gone),
            HoleWhy::Backfill(Missing::Unreadable),
            HoleWhy::Damaged(Damage::new(0, 64, 512)),
            HoleWhy::Pruned,
            HoleWhy::Gap,
            HoleWhy::Evicted(gone),
            dropped(KeepHoleWhy::PastWindow(KeepWindow { age: None, bytes: Some(limit) })),
            dropped(KeepHoleWhy::Unjudged(limit)),
            dropped(KeepHoleWhy::KeptFull(limit)),
            dropped(KeepHoleWhy::LetGo(limit)),
            dropped(KeepHoleWhy::NotOnDisk(eventfull_core::NotOnDisk::WriterStopped)),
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
        assert_eq!(rows.first().and_then(|r| r.start), Some(Tick(20_000)), "the 20 shortest are left out");
        assert!(rows.is_sorted_by_key(|r| r.start));
    }

    /// A track whose one run is gone has no span: its hole over all of time has no place to go to and no length.
    #[test]
    fn a_hole_over_all_of_time_has_no_start_to_go_to() {
        let holes = [hole(i64::MIN, i64::MAX, HoleWhy::Missing(Missing::Gone))];
        assert_eq!(rows(&holes, &clock(), None).first().map(|r| r.start), Some(None));
        assert_eq!(counts(&holes, &clock(), None).first().map(|c| c.length.as_str()), Some(""));
        let span = TickSpan::new(Tick(5), Tick(9));
        assert_eq!(
            rows(&holes, &clock(), span).first().map(|r| r.start),
            Some(Some(Tick(5))),
            "held to a span there is"
        );
    }

    #[test]
    fn a_stretch_in_a_hole_is_not_bare() {
        let own = |from, to| Covered { span: hole(from, to, HoleWhy::Gap).span, owner: None };
        // the first hole reaches past the second, over the stretch from 40
        let holes = [hole(0, 50, HoleWhy::Gap), hole(10, 20, HoleWhy::Gap), hole(60, 70, HoleWhy::Gap)];
        let covered = [own(15, 25), own(40, 45), own(50, 55), own(65, 66), own(70, 90)];
        assert_eq!(bare(&covered, &holes), (2, 25), "from 50 and from 70");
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
