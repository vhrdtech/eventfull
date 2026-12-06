//! Clips of edit tracks (TL-163): each a user item whose anchors are spans of edit tracks, playing ranges of source
//! tracks over them.
//!
//! [clips_on] lists the clips of one track as a lane draws them, [source_map] gives the map a source's ticks are drawn
//! through onto the edit's clock, and [overlap] finds the clip a place or a move would lie over.

use core::fmt;

use eventfull_core::{AnchorOwned, ClipSource, ClockKey, Colour, EntryRef, OnOwned, Place, TickSpan, TrackId};
use eventfull_time::{ClockMap, MapError, MapSegment};
use exact_units::Ratio64;

use crate::edit::{ShownItem, UserPayload};
use crate::{EditIntent, ItemVersion};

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
            if *t != track || a.clock != clock {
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

/// The clip among `items` that the clip `intent` places or moves would lie over on one of its tracks; none for
/// another intent, or for a clip that lies clear. Clips that only touch lie clear.
pub fn overlap(intent: &EditIntent, items: &[ShownItem]) -> Option<EntryRef> {
    let (anchors, own) = match intent {
        EditIntent::PlaceClip { anchors, .. } => (anchors.clone(), None),
        EditIntent::MoveClip { item, by, onto, .. } => {
            let moved = crate::intent::moved_clip(item, *by, *onto).ok()?;
            (moved.anchors, Some(item.id))
        }
        _ => return None,
    };
    items
        .iter()
        .filter(|s| Some(s.item.id) != own && matches!(s.payload, UserPayload::Clip(_)))
        .find(|s| s.item.anchors.iter().any(|b| anchors.iter().any(|a| lies_over(a, b))))
        .map(|s| s.item.id)
}

/// Whether two anchors lie over each other: spans of one track on one clock sharing more than a tick's edge.
fn lies_over(a: &AnchorOwned, b: &AnchorOwned) -> bool {
    let (OnOwned::Track(ta), OnOwned::Track(tb), Place::Span(sa), Place::Span(sb)) = (&a.on, &b.on, a.place, b.place) else {
        return false;
    };
    ta == tb && a.clock == b.clock && sa.start() < sb.end() && sb.start() < sa.end()
}

/// Whether `def` defines an edit track: its items are clips ([CLIP_PATH](eventfull_core::CLIP_PATH)), a producer's
/// derived ones, and a person's clips are user items on it.
pub fn is_clip_track(def: &ww_tape::TrackDefOwned) -> bool {
    matches!(&def.items, ww_tape::ItemsOwned::WireWeaver { item: Some(t), .. } if eventfull_core::is_clip(t))
}
