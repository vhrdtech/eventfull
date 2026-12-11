//! A drag in progress, in ticks of the anchor's clock: a move or a copy, a resize, a clip's trim, a new span or a
//! drawing.

use eventfull_core::{
    AnchorOwned, ClipSource, DrawOn, DrawingOwned, MarkerKind, MarkerOwned, Place, Point, ShapeOwned, TrackId, UserItemOwned,
};
use eventfull_time::{Tick, TickSpan};

use super::clipboard::Clipboard;
use crate::clips::{Edge, Trim, trim_clip};
use crate::{EditIntent, IntentError, ItemChange, ItemVersion};

/// Points a stroke keeps at most; a longer drag keeps its first ones.
pub const STROKE_POINTS_MAX: usize = 4096;

/// What part of an item a drag took.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handle {
    /// The whole item: a move.
    Body,
    /// A span's start: a resize.
    Start,
    /// A span's end: a resize.
    End,
}

/// What a drag on an empty row draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    /// A free line.
    Stroke,
    /// A rectangle.
    Rect,
}

/// A drag in progress. The widget gives it ticks already snapped; its [Gesture::finish] is the intent the drag makes.
#[derive(Debug, Clone, PartialEq)]
pub enum Gesture {
    /// An item moved by its body.
    Move {
        /// The item as read.
        item: UserItemOwned,
        /// Its version then.
        read_at: ItemVersion,
        /// Ticks from the item's start to where it was taken.
        grab: i64,
        /// Where it goes.
        to: Place,
        /// A copy goes there and the item stays (TL-167).
        copy: bool,
    },
    /// A span given a new start or end.
    Resize {
        /// The item as read.
        item: UserItemOwned,
        /// Its version then.
        read_at: ItemVersion,
        /// The end that moves.
        handle: Handle,
        /// Its span now.
        span: TickSpan,
    },
    /// A clip's edge trimmed (TL-166).
    Trim {
        /// The clip as read.
        item: UserItemOwned,
        /// Its version then.
        read_at: ItemVersion,
        /// Which anchor's edge, where it is now, and whether the linked anchors follow.
        trim: Trim,
        /// The ticks each source's track held when the drag began, by track; none for a track holding nothing.
        reach: Vec<(TrackId, Option<TickSpan>)>,
    },
    /// A new marker span dragged out on time.
    Span {
        /// Its clock and track; the place is the drag's.
        anchor: AnchorOwned,
        /// Where the drag began.
        from: Tick,
        /// Where it is now.
        to: Tick,
    },
    /// A drawing on a row: ticks along, fractions of the row's height across.
    Draw {
        /// Its clock and track; the place is the drawing's span.
        anchor: AnchorOwned,
        /// What is drawn.
        tool: Tool,
        /// The points so far.
        points: Vec<(Tick, f64)>,
    },
}

impl Gesture {
    /// A drag of `item`, read at `read_at`, taken by `handle` at tick `at`: its first anchor moves, a tick item by any
    /// handle; a clip moves by any handle, every anchor alike (TL-163). None for an item with no anchor.
    pub fn grab(item: UserItemOwned, read_at: ItemVersion, handle: Handle, at: Tick) -> Option<Self> {
        let clip = item.clip().is_some();
        Some(match (item.anchor()?.place, handle) {
            (Place::Span(span), Handle::Start | Handle::End) if !clip => Self::Resize { item, read_at, handle, span },
            (place, _) => {
                let grab = start_of(place).map_or(0, |start| at.0.saturating_sub(start.0));
                Self::Move { grab, to: place, item, read_at, copy: false }
            }
        })
    }

    /// This drag moving a copy and leaving the item (TL-167); another drag unchanged.
    #[must_use]
    pub fn copying(mut self) -> Self {
        if let Self::Move { copy, .. } = &mut self {
            *copy = true;
        }
        self
    }

    /// A trim of `edge` of anchor `anchor` of clip `item`, read at `read_at`, the linked anchors following when
    /// `linked` (TL-166). `reach` is the ticks each source's track holds, by track: a trim never plays a source past
    /// them. None for an item that holds no clip or lacks the anchor.
    pub fn trim(
        item: UserItemOwned,
        read_at: ItemVersion,
        (anchor, edge): (usize, Edge),
        linked: bool,
        reach: Vec<(TrackId, Option<TickSpan>)>,
    ) -> Option<Self> {
        item.clip()?.ok()?;
        let Place::Span(span) = item.anchors.get(anchor)?.place else {
            return None;
        };
        let to = match edge {
            Edge::Start => span.start(),
            Edge::End => span.end(),
        };
        Some(Self::Trim { item, read_at, trim: Trim { anchor, edge, to, linked }, reach })
    }

    /// A drag out of a new marker span on `anchor`'s clock and track, from `at`.
    pub fn span(anchor: AnchorOwned, at: Tick) -> Self {
        Self::Span { anchor, from: at, to: at }
    }

    /// A drawing by `tool` on `anchor`'s row, from tick `at` and fraction `y` of the row.
    pub fn draw(anchor: AnchorOwned, tool: Tool, at: Tick, y: f64) -> Self {
        Self::Draw { anchor, tool, points: vec![(at, y)] }
    }

    /// The drag is at tick `at` and fraction `y` across the row.
    pub fn drag(&mut self, at: Tick, y: f64) {
        match self {
            Self::Move { grab, to, .. } => {
                let start = Tick(at.0.saturating_sub(*grab));
                *to = match *to {
                    Place::At(_) => Place::At(start),
                    Place::Span(s) => {
                        let len = s.end().0.saturating_sub(s.start().0);
                        Place::Span(TickSpan::new(start, Tick(start.0.saturating_add(len))).unwrap_or(s))
                    }
                    // a place of a newer version is not moved
                    other @ Place::Unknown(_) => other,
                };
            }
            Self::Resize { handle, span, .. } => {
                let (a, b) = (span.start(), span.end());
                let new = match handle {
                    Handle::Start => TickSpan::new(Tick(at.0.min(b.0.saturating_sub(1))), b),
                    Handle::End | Handle::Body => TickSpan::new(a, Tick(at.0.max(a.0.saturating_add(1)))),
                };
                if let Some(new) = new {
                    *span = new;
                }
            }
            Self::Trim { trim, .. } => trim.to = at,
            Self::Span { to, .. } => *to = at,
            Self::Draw { tool, points, .. } => match tool {
                Tool::Stroke => {
                    if points.len() < STROKE_POINTS_MAX && points.last() != Some(&(at, y)) {
                        points.push((at, y));
                    }
                }
                Tool::Rect => {
                    points.truncate(1);
                    points.push((at, y));
                }
            },
        }
    }

    /// Where the item or the new span is now, for drawing the drag; a drawing gives its span.
    pub fn place(&self) -> Option<Place> {
        match self {
            Self::Move { to, .. } => Some(*to),
            Self::Resize { span, .. } => Some(Place::Span(*span)),
            Self::Trim { item, trim, .. } => {
                let Place::Span(span) = item.anchors.get(trim.anchor)?.place else {
                    return None;
                };
                match trim.edge {
                    Edge::Start => TickSpan::new(trim.to.min(span.end()), span.end()),
                    Edge::End => TickSpan::new(span.start(), trim.to.max(span.start())),
                }
                .map(Place::Span)
            }
            Self::Span { from, to, .. } => TickSpan::new(*from.min(to), *from.max(to)).map(Place::Span),
            Self::Draw { points, .. } => extent(points).map(Place::Span),
        }
    }

    /// The edit the drag makes when let go; Ok(None) when it changed nothing or drew nothing.
    ///
    /// # Errors
    ///
    /// A copy or a trim that makes no edit: as [Clipboard::copies] and [trim_clip].
    pub fn finish(self) -> Result<Option<EditIntent>, IntentError> {
        Ok(match self {
            Self::Move { item, read_at, to, copy, .. } => {
                let from = item.anchor().map(|a| a.place);
                if Some(to) == from {
                    return Ok(None);
                }
                let by = from.and_then(start_of).zip(start_of(to)).and_then(|(a, b)| b.checked_since(a));
                if copy {
                    let changes = Clipboard::one(item).copies(by.ok_or(IntentError::OutOfRange)?)?;
                    return Ok(Some(EditIntent::Items { changes }));
                }
                if item.clip().is_some() {
                    return Ok(by.map(|by| EditIntent::MoveClip { read_at, item, by, onto: None }));
                }
                Some(EditIntent::Move { read_at, item, to })
            }
            Self::Resize { item, read_at, span, .. } => {
                (Some(Place::Span(span)) != item.anchor().map(|a| a.place)).then_some(EditIntent::Resize { read_at, item, span })
            }
            Self::Trim { item, read_at, trim, reach } => {
                let held = |s: &ClipSource| reach.iter().find(|(t, _)| *t == s.track).and_then(|(_, r)| *r);
                let with = trim_clip(&item, &trim, &held)?;
                if with == item {
                    return Ok(None);
                }
                Some(EditIntent::Items { changes: vec![ItemChange::Replace { read_at, item, with }] })
            }
            Self::Span { mut anchor, from, to } => {
                let Some(span) = TickSpan::new(from.min(to), from.max(to)).filter(|s| !s.is_instant()) else {
                    return Ok(None);
                };
                anchor.place = Place::Span(span);
                let marker = MarkerOwned {
                    name: String::new(),
                    colour: None,
                    note: String::new(),
                    kind: MarkerKind::Note,
                };
                Some(EditIntent::CreateMarker { anchor, marker })
            }
            Self::Draw { mut anchor, tool, points } => {
                let Some(span) = extent(&points).filter(|s| !s.is_instant()) else {
                    return Ok(None);
                };
                let x = |t: Tick| t.0.saturating_sub(span.start().0) as f64 / span.end().0.saturating_sub(span.start().0) as f64;
                let p = |(t, y): (Tick, f64)| Point::at(x(t), y);
                let shape = match tool {
                    Tool::Stroke => ShapeOwned::Stroke(points.iter().copied().map(p).collect()),
                    Tool::Rect => {
                        let (Some(first), Some(last)) = (points.first(), points.last()) else {
                            return Ok(None);
                        };
                        ShapeOwned::Rect { a: p(*first), b: p(*last) }
                    }
                };
                anchor.place = Place::Span(span);
                let drawing = DrawingOwned { on: DrawOn::Row, shape, colour: None, width: 2, values: None };
                Some(EditIntent::Draw { anchor, drawing })
            }
        })
    }
}

/// The first tick of `place`; none for a place of a newer version.
pub fn start_of(place: Place) -> Option<Tick> {
    match place {
        Place::At(t) => Some(t),
        Place::Span(s) => Some(s.start()),
        Place::Unknown(_) => None,
    }
}

/// The span from the first to the last tick of `points`.
fn extent(points: &[(Tick, f64)]) -> Option<TickSpan> {
    let lo = points.iter().map(|(t, _)| *t).min()?;
    let hi = points.iter().map(|(t, _)| *t).max()?;
    TickSpan::new(lo, hi)
}
