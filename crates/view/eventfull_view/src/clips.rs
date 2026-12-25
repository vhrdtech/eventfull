//! Clips of edit tracks (TL-163): each a user item whose anchors are spans of edit tracks, playing ranges of source
//! tracks over them.
//!
//! [clips_on] lists the clips of one track as a lane draws them, [source_map] gives the map a source's ticks are drawn
//! through onto the edit's clock, and [overlap] finds the clip a place, a move or a change of several items would lie
//! over.
//!
//! The edits of several clips at once are lists of [ItemChange]s, one entry each: [split_clip] cuts one clip in two
//! (TL-164), [split_at] every clip under a tick, [ripple_delete] takes a clip away and closes its gap (TL-165).
//! [trim_clip] moves an edge of a clip within what its sources hold (TL-166), [source_reach] tells what that is.

use core::fmt;
use std::collections::BTreeSet;

use eventfull_core::{
    AnchorOwned, CLIP_PATH, ClipOwned, ClipSource, ClockKey, Colour, EntryRef, OnOwned, Place, Tick, TickSpan, Ticks, TrackId,
    UserItemOwned,
};
use eventfull_store::Store;
use eventfull_time::{ClockMap, MapError, MapSegment};
use exact_units::Ratio64;

use crate::edit::{ShownItem, UserPayload};
use crate::{EditIntent, IntentError, ItemChange, ItemVersion};

/// One clip as one track's lane draws it: the span of its anchor on that track and the sources playing there.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipOn {
    /// The clip's item.
    pub item: EntryRef,
    /// The version it was read at: a move is made at it.
    pub version: ItemVersion,
    /// The index of its anchor on the track.
    pub anchor: usize,
    /// Where it lies on the edit's clock.
    pub span: TickSpan,
    /// Its name; empty for none.
    pub name: String,
    /// Its colour; none for the lane's.
    pub colour: Option<Colour>,
    /// Whether it lies on other tracks too: linked picture and sound.
    pub linked: bool,
    /// The sources playing over this anchor, first on top.
    pub sources: Vec<ClipSource>,
}

/// The clips of `track` among `items`, on `clock`, in time order; a clip on the track twice shows twice.
pub fn clips_on(items: &[ShownItem], track: TrackId, clock: ClockKey) -> Vec<ClipOn> {
    let mut out = Vec::new();
    for shown in items {
        let UserPayload::Clip(clip) = &shown.payload else { continue };
        for (k, a) in shown.item.anchors.iter().enumerate() {
            let (OnOwned::Track(t), Place::Span(span)) = (&a.on, a.place) else {
                continue;
            };
            if *t != track || a.clock_ref() != clock.into() {
                continue;
            }
            out.push(ClipOn {
                item: shown.item.id,
                version: shown.version,
                anchor: k,
                span,
                name: clip.name.clone(),
                colour: clip.colour,
                linked: shown.item.anchors.len() > 1,
                sources: clip.sources.iter().filter(|s| usize::from(s.anchor) == k).copied().collect(),
            });
        }
    }
    out.sort_by_key(|c| (c.span.start(), c.item));
    out
}

/// Why a source has no map onto its clip's span.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceMapError {
    /// The span or the range is an instant, or their lengths overflow a ratio.
    Length,
    /// The map refused its segment.
    Map(MapError),
}

impl fmt::Display for SourceMapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Length => write!(f, "a clip's span and its source's range are longer than an instant"),
            Self::Map(e) => write!(f, "the source's map: {e:?}"),
        }
    }
}

impl core::error::Error for SourceMapError {}

/// The map from `source`'s clock to `edit`, the clock of `span`: its range onto the span, one segment, exact.
///
/// # Errors
///
/// [SourceMapError::Length] for an instant, [SourceMapError::Map] for a segment the map refuses.
pub fn source_map(source: &ClipSource, span: TickSpan, edit: ClockKey) -> Result<ClockMap, SourceMapError> {
    let positive = |t: Option<eventfull_core::Ticks>| t.and_then(|t| u64::try_from(t.0).ok()).filter(|n| *n > 0);
    let along = positive(span.len()).ok_or(SourceMapError::Length)?;
    let range = positive(source.range.len()).ok_or(SourceMapError::Length)?;
    let slope = Ratio64::new(along, range).ok_or(SourceMapError::Length)?;
    let segment = MapSegment::new(source.range.start(), Some(source.range.end()), span.start(), slope, 0).ok_or(SourceMapError::Length)?;
    ClockMap::new(source.clock, edit, vec![segment]).map_err(SourceMapError::Map)
}

/// The clip among `items` that the clip `intent` places or moves would lie over on one of its tracks.
///
/// None for another intent, or for a clip that lies clear; clips that only touch lie clear. Of an
/// [EditIntent::Items], every clip it puts is checked against the clips as they would be after it: those it leaves and
/// those it puts.
pub fn overlap(intent: &EditIntent, items: &[ShownItem]) -> Option<EntryRef> {
    let (anchors, own) = match intent {
        EditIntent::PlaceClip { anchors, .. } => (anchors.clone(), None),
        EditIntent::MoveClip { item, by, onto, .. } => {
            let moved = crate::intent::moved_clip(item, *by, *onto).ok()?;
            (moved.anchors, Some(item.id))
        }
        EditIntent::Items { changes } => return overlap_after(changes, items),
        _ => return None,
    };
    items
        .iter()
        .filter(|s| Some(s.item.id) != own && matches!(s.payload, UserPayload::Clip(_)))
        .find(|s| s.item.anchors.iter().any(|b| anchors.iter().any(|a| lies_over(a, b))))
        .map(|s| s.item.id)
}

/// The clip a clip that `changes` put would lie over, among the clips of `items` it leaves and those it puts.
fn overlap_after(changes: &[ItemChange], items: &[ShownItem]) -> Option<EntryRef> {
    let mut changed = BTreeSet::new();
    let mut put = Vec::new();
    for c in changes {
        match c {
            ItemChange::Replace { item, with, .. } => {
                changed.insert(item.id);
                put.push(with);
            }
            ItemChange::Delete { item, .. } => _ = changed.insert(item.id),
            ItemChange::New(item) => put.push(item),
        }
    }
    let put: Vec<&UserItemOwned> = put.into_iter().filter(|i| i.clip().is_some()).collect();
    let kept = items.iter().filter(|s| !changed.contains(&s.item.id) && matches!(s.payload, UserPayload::Clip(_)));
    let over = |a: &UserItemOwned, b: &UserItemOwned| a.anchors.iter().any(|x| b.anchors.iter().any(|y| lies_over(x, y)));
    for (k, a) in put.iter().enumerate() {
        if let Some(b) = kept.clone().find(|b| over(a, &b.item)) {
            return Some(b.item.id);
        }
        if let Some(b) = put.iter().skip(k + 1).find(|b| over(a, b)) {
            return Some(b.id);
        }
    }
    None
}

/// Clip `item` cut at tick `at` of its anchors' clock (TL-164).
///
/// The piece before keeps its id, the piece after takes `id`. Each anchor `at` lies inside is cut there, and each source over it at the matching tick of its range, rounded
/// down to a tick of the source's clock; an anchor wholly on one side goes with that piece, and both keep the name,
/// colour, effects and parent. None when `at` lies inside no anchor.
///
/// # Errors
///
/// [IntentError::NotAClip] for an item that holds no clip, [IntentError::Clocks] for anchors on several clocks,
/// [IntentError::Instant] for a source whose piece would be an instant.
pub fn split_clip(item: &UserItemOwned, at: Tick, id: EntryRef) -> Result<Option<(UserItemOwned, UserItemOwned)>, IntentError> {
    let clip = clip_of(item)?;
    let spans = spans_of(item)?;
    if !spans.iter().any(|s| s.start() < at && at < s.end()) {
        return Ok(None);
    }
    let mut before = Piece::default();
    let mut after = Piece::default();
    for (k, span) in spans.iter().enumerate() {
        let anchor = item.anchors.get(k).ok_or(IntentError::NotAClip)?;
        let sources = clip.sources.iter().filter(|s| usize::from(s.anchor) == k);
        if span.end() <= at {
            before.add(anchor, *span, sources.copied())?;
        } else if span.start() >= at {
            after.add(anchor, *span, sources.copied())?;
        } else {
            let mut early = Vec::new();
            let mut late = Vec::new();
            for s in sources {
                let mid = cut_range(s.range, *span, at)?;
                early.push(ClipSource {
                    range: TickSpan::new(s.range.start(), mid).ok_or(IntentError::Instant)?,
                    ..*s
                });
                late.push(ClipSource {
                    range: TickSpan::new(mid, s.range.end()).ok_or(IntentError::Instant)?,
                    ..*s
                });
            }
            before.add(anchor, TickSpan::new(span.start(), at).ok_or(IntentError::Instant)?, early)?;
            after.add(anchor, TickSpan::new(at, span.end()).ok_or(IntentError::Instant)?, late)?;
        }
    }
    let piece = |p: Piece, id: EntryRef| -> Result<UserItemOwned, IntentError> {
        let payload = crate::typed(CLIP_PATH, &ClipOwned { sources: p.sources, ..clip.clone() })?;
        Ok(UserItemOwned { id, anchors: p.anchors, payload, ..item.clone() })
    };
    Ok(Some((piece(before, item.id)?, piece(after, id)?)))
}

/// The changes that cut every clip of `items` on `clock` that `at` lies inside, at `at` (TL-164): each clip put again
/// as its piece before, and its piece after new. Empty when `at` lies inside no clip.
///
/// # Errors
///
/// As [split_clip].
pub fn split_at(items: &[ShownItem], at: Tick, clock: ClockKey) -> Result<Vec<ItemChange>, IntentError> {
    let mut changes = Vec::new();
    let mut k = 0;
    for shown in items.iter().filter(|s| matches!(s.payload, UserPayload::Clip(_))) {
        if shown.item.anchors.first().is_none_or(|a| a.clock_ref() != clock.into()) {
            continue;
        }
        if let Some((before, after)) = split_clip(&shown.item, at, ItemChange::placeholder(k))? {
            k += 1;
            changes.push(ItemChange::Replace { read_at: shown.version, item: shown.item.clone(), with: before });
            changes.push(ItemChange::New(after));
        }
    }
    Ok(changes)
}

/// The changes that delete clip `id` of `items` and close its gap (TL-165).
///
/// Every later clip on its clock that lies on one of its tracks, or on a track `locked` holds in sync, moves back by the gap's length, all its tracks alike so
/// linked picture and sound stay together. The gap runs from the first to the last tick of the clip's anchors; a clip
/// is later when none of its anchors starts before the gap ends.
///
/// # Errors
///
/// [IntentError::Gone] for an item not among `items`, [IntentError::NotAClip] for one that holds no clip,
/// [IntentError::Clocks] for anchors on several clocks, [IntentError::OutOfRange] for a move past the clock's start.
pub fn ripple_delete(items: &[ShownItem], id: EntryRef, locked: &dyn Fn(TrackId) -> bool) -> Result<Vec<ItemChange>, IntentError> {
    let shown = items.iter().find(|s| s.item.id == id).ok_or(IntentError::Gone { item: id })?;
    clip_of(&shown.item)?;
    let spans = spans_of(&shown.item)?;
    let gap = spans.iter().copied().reduce(|a, b| a.hull(b)).ok_or(IntentError::NotAClip)?;
    let len = gap.len().ok_or(IntentError::OutOfRange)?;
    let back = Ticks(len.0.checked_neg().ok_or(IntentError::OutOfRange)?);
    let clock = shown.item.anchors.first().map(AnchorOwned::clock_ref);
    let own: BTreeSet<TrackId> = shown.item.anchors.iter().filter_map(|a| a.on.track()).collect();
    let rippled = |t: TrackId| own.contains(&t) || locked(t);
    let mut later: Vec<(Tick, &ShownItem)> = Vec::new();
    for s in items.iter().filter(|s| s.item.id != id && matches!(s.payload, UserPayload::Clip(_))) {
        if s.item.anchors.iter().any(|a| Some(a.clock_ref()) != clock) || !s.item.anchors.iter().any(|a| a.on.track().is_some_and(rippled))
        {
            continue;
        }
        let Ok(spans) = spans_of(&s.item) else { continue };
        let Some(start) = spans.iter().map(|sp| sp.start()).min() else {
            continue;
        };
        if start >= gap.end() {
            later.push((start, s));
        }
    }
    later.sort_by_key(|(start, s)| (*start, s.item.id));
    let mut changes = vec![ItemChange::Delete { read_at: shown.version, item: shown.item.clone() }];
    for (_, s) in later {
        let with = crate::intent::moved_clip(&s.item, back, None)?;
        changes.push(ItemChange::Replace { read_at: s.version, item: s.item.clone(), with });
    }
    Ok(changes)
}

/// Which edge of a clip's span a trim moves (TL-166).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    /// Its first tick: what it plays begins earlier or later.
    Start,
    /// Its end: what it plays ends earlier or later.
    End,
}

/// A trim of one edge of a clip (TL-166): where the edge of one anchor goes, and whether the linked anchors follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trim {
    /// The anchor whose edge is taken, by its index in the item.
    pub anchor: usize,
    /// The edge.
    pub edge: Edge,
    /// Where it goes, a tick of the anchors' clock.
    pub to: Tick,
    /// Whether every other anchor whose same edge lies where this one's does moves with it: linked picture and sound
    /// stay in sync. False trims this anchor alone and leaves the item linked: an L or J cut.
    pub linked: bool,
}

/// Clip `item` with an edge of one anchor trimmed to `trim.to` (TL-166).
///
/// With `trim.linked`, every other anchor whose same edge lies at the same tick moves too. Each source over a span
/// that moved plays from or to the matching tick of its source, at the clip's speed, rounded down to a source tick.
///
/// An edge may go either way. Growing what a source plays is allowed within `reach` of that source, the ticks its
/// track holds on its own clock; none refuses every growth of that source. Shrinking is always allowed.
///
/// # Errors
///
/// [IntentError::NotAClip] for an item that holds no clip, [IntentError::Clocks] for anchors on several clocks,
/// [IntentError::OutOfRange] for an anchor the clip lacks, [IntentError::Instant] for a span or a source's range that
/// would become an instant or turn round, [IntentError::PastSource] for a source that would play past what its track
/// holds.
pub fn trim_clip(item: &UserItemOwned, trim: &Trim, reach: &dyn Fn(&ClipSource) -> Option<TickSpan>) -> Result<UserItemOwned, IntentError> {
    let clip = clip_of(item)?;
    let spans = spans_of(item)?;
    let taken = *spans.get(trim.anchor).ok_or(IntentError::OutOfRange)?;
    let edge_of = |s: &TickSpan| match trim.edge {
        Edge::Start => s.start(),
        Edge::End => s.end(),
    };
    let from = edge_of(&taken);
    let moves = |k: usize, s: &TickSpan| k == trim.anchor || (trim.linked && edge_of(s) == from);
    let mut out = item.clone();
    let mut sources = clip.sources.clone();
    for (k, span) in spans.iter().enumerate() {
        if !moves(k, span) {
            continue;
        }
        if let Some(a) = out.anchors.get_mut(k) {
            a.place = Place::Span(with_edge(*span, trim.edge, trim.to)?);
        }
        for s in sources.iter_mut().filter(|s| usize::from(s.anchor) == k) {
            s.range = trimmed_range(s, *span, trim, reach(s))?;
        }
    }
    out.payload = crate::typed(CLIP_PATH, &ClipOwned { sources, ..clip })?;
    Ok(out)
}

/// `span` with its `edge` at `to`; refused where it would become an instant or turn round.
fn with_edge(span: TickSpan, edge: Edge, to: Tick) -> Result<TickSpan, IntentError> {
    match edge {
        Edge::Start => TickSpan::new(to, span.end()),
        Edge::End => TickSpan::new(span.start(), to),
    }
    .filter(|s| !s.is_instant())
    .ok_or(IntentError::Instant)
}

/// What `source`, playing over `span`, plays once the span's edge is trimmed by `trim`; refused where it grows past
/// `held`, the ticks its track holds, or would become an instant.
fn trimmed_range(source: &ClipSource, span: TickSpan, trim: &Trim, held: Option<TickSpan>) -> Result<TickSpan, IntentError> {
    let old = source.range;
    let range = with_edge(old, trim.edge, range_at(old, span, trim.to)?)?;
    let past_start = range.start() < old.start() && held.is_none_or(|h| range.start() < h.start());
    let past_end = range.end() > old.end() && held.is_none_or(|h| range.end() > h.end());
    if past_start || past_end {
        return Err(IntentError::PastSource { track: source.track });
    }
    Ok(range)
}

/// The ticks `track` holds on `clock`, its own clock: the hull of what each of its layers reaches in the store's
/// timeline. None when it holds nothing, counts another clock or the timeline could not be read.
pub fn source_reach(store: &Store, track: TrackId, clock: ClockKey) -> Option<TickSpan> {
    let timeline = store.timeline().ok()?;
    let t = timeline.track(track).ok()?;
    if t.clock != Some(clock) {
        return None;
    }
    t.layers.iter().filter_map(|l| l.reach).reduce(TickSpan::hull)
}

/// The anchors and sources of one piece of a split clip, the sources' anchors counted in the piece.
#[derive(Default)]
struct Piece {
    anchors: Vec<AnchorOwned>,
    sources: Vec<ClipSource>,
}

impl Piece {
    /// `anchor` over `span`, with `sources`.
    fn add(&mut self, anchor: &AnchorOwned, span: TickSpan, sources: impl IntoIterator<Item = ClipSource>) -> Result<(), IntentError> {
        let k = u16::try_from(self.anchors.len()).ok().ok_or(IntentError::TooMany)?;
        self.anchors.push(AnchorOwned { place: Place::Span(span), ..anchor.clone() });
        self.sources.extend(sources.into_iter().map(|s| ClipSource { anchor: k, ..s }));
        Ok(())
    }
}

/// The clip `item` holds.
fn clip_of(item: &UserItemOwned) -> Result<ClipOwned, IntentError> {
    item.clip().and_then(Result::ok).ok_or(IntentError::NotAClip)
}

/// The span of each anchor of clip `item`, all on one clock.
fn spans_of(item: &UserItemOwned) -> Result<Vec<TickSpan>, IntentError> {
    let clock = item.anchors.first().map(AnchorOwned::clock_ref);
    item.anchors
        .iter()
        .map(|a| match a.place {
            Place::Span(s) if Some(a.clock_ref()) == clock => Ok(s),
            Place::Span(_) => Err(IntentError::Clocks),
            _ => Err(IntentError::NotAClip),
        })
        .collect()
}

/// The tick of `range` that plays at `at` of `span`, rounded down to a tick of the range's clock; refused where it
/// leaves either piece of the range an instant.
fn cut_range(range: TickSpan, span: TickSpan, at: Tick) -> Result<Tick, IntentError> {
    let mid = range_at(range, span, at)?;
    if mid <= range.start() || mid >= range.end() {
        return Err(IntentError::Instant);
    }
    Ok(mid)
}

/// The tick of `range`'s clock that plays at `at` when `range` plays over `span`, at the speed of their lengths: `at`
/// may lie outside the span. Rounded down to a tick of the range's clock.
fn range_at(range: TickSpan, span: TickSpan, at: Tick) -> Result<Tick, IntentError> {
    let into = i128::from(at.0) - i128::from(span.start().0);
    let span_len = i128::from(span.end().0) - i128::from(span.start().0);
    let range_len = i128::from(range.end().0) - i128::from(range.start().0);
    if span_len == 0 {
        return Err(IntentError::Instant);
    }
    let offset = into.checked_mul(range_len).ok_or(IntentError::OutOfRange)?.div_euclid(span_len);
    let tick = i64::try_from(i128::from(range.start().0) + offset).ok().ok_or(IntentError::OutOfRange)?;
    Ok(Tick(tick))
}

/// Whether two anchors lie over each other: spans of one track on one clock sharing more than a tick's edge.
fn lies_over(a: &AnchorOwned, b: &AnchorOwned) -> bool {
    let (OnOwned::Track(ta), OnOwned::Track(tb), Place::Span(sa), Place::Span(sb)) = (&a.on, &b.on, a.place, b.place) else {
        return false;
    };
    ta == tb && a.clock_ref() == b.clock_ref() && sa.start() < sb.end() && sb.start() < sa.end()
}

/// Whether `def` defines an edit track: its items are clips ([CLIP_PATH]), a producer's
/// derived ones, and a person's clips are user items on it.
pub fn is_clip_track(def: &ww_tape::TrackDefOwned) -> bool {
    matches!(&def.items, ww_tape::ItemsOwned::WireWeaver { item: Some(t), .. } if eventfull_core::is_clip(t))
}
