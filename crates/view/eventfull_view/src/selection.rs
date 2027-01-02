//! What a view has selected: items, and a range on the reference clock over every track or over some (IX-2).
//!
//! The widget makes selections from the pointer: a drag over lanes selects a range on their tracks, a click selects an
//! item, Shift extends either. [Selection::items_as_range] and [Selection::range_as_items] turn one form into the
//! other; [items_in] and [span_of] read what they need from a lane's items.
//!
//! A selection drawn as a shape (TL-207) keeps the [Shape] beside its range and items: the range is the shape's span
//! over its lanes' tracks and the items those its outline covers, so a host that reads only the range and the items
//! gets what the shape selected.
//!
//! The ends of a range are exact (TL-396): [Selection::range_moments] gives them where they lie between ticks of the
//! reference clock, [Selection::range] the whole ticks around them. A range between whole ticks is the same selection
//! whichever way it was made.

use core::fmt;
use core::ops::Range;
use std::sync::Arc;

use eventfull_core::{ItemRef, TrackId};
use eventfull_store::StoreError;
use eventfull_time::{Moment, Tick, TickSpan};

use crate::events::EventLayers;
use crate::moments::MomentSpan;
use crate::shape::Shape;

/// The most items a selection made from the pointer or a conversion holds: a mark of more items, or a range holding
/// more, is selected as a range instead, or refused.
pub const SELECTION_ITEMS_MAX: usize = 65_536;

/// Selected items and a selected range on the reference clock, over every track or over some.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Selection {
    /// Shared, so views and the context copy a selection without copying its items.
    items: Arc<[ItemRef]>,
    range: Option<TickSpan>,
    /// The range's exact ends; none where they are the whole ticks of the range.
    exact: Option<MomentSpan>,
    /// The tracks the range covers, sorted and unique, never empty; none covers every track.
    tracks: Option<Arc<[TrackId]>>,
    /// The shape it was drawn as; none for a range or items alone. A change of the range lets it go.
    shape: Option<Arc<Shape>>,
}

/// Why a selection could not take another form.
#[derive(Debug, Clone)]
pub enum SelectionError {
    /// No item is selected.
    NoItems,
    /// No range is selected.
    NoRange,
    /// This item does not read: its run or its track is gone.
    Unknown(ItemRef),
    /// The range holds more than [SELECTION_ITEMS_MAX] items.
    TooManyItems {
        /// The most a selection holds.
        max: usize,
    },
    /// This track counts another clock than the view's, so its ticks are not the range's.
    OtherClock(TrackId),
    /// This track's items did not read.
    Read(TrackId, Arc<dyn core::error::Error + Send + Sync>),
}

impl fmt::Display for SelectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoItems => write!(f, "no item is selected"),
            Self::NoRange => write!(f, "no range is selected"),
            Self::Unknown(i) => write!(f, "item {} of track {} does not read", i.ordinal, i.track.0),
            Self::TooManyItems { max } => write!(f, "the range holds more than {max} items"),
            Self::OtherClock(t) => write!(f, "track {} counts another clock than the view's", t.0),
            Self::Read(t, e) => write!(f, "track {}: {e}", t.0),
        }
    }
}

impl core::error::Error for SelectionError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Read(_, e) => Some(&**e),
            _ => None,
        }
    }
}

/// `items` sorted and unique.
fn sorted<T: Ord>(items: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut v: Vec<T> = items.into_iter().collect();
    v.sort_unstable();
    v.dedup();
    v
}

impl Selection {
    /// A selection of `items`, kept sorted and unique, and `range` over every track.
    pub fn new(items: impl IntoIterator<Item = ItemRef>, range: Option<TickSpan>) -> Self {
        Self { items: sorted(items).into(), range, ..Self::default() }
    }

    /// One item.
    pub fn item(item: ItemRef) -> Self {
        Self { items: Arc::new([item]), ..Self::default() }
    }

    /// A range alone, over every track.
    pub fn range_only(range: TickSpan) -> Self {
        Self { range: Some(range), ..Self::default() }
    }

    /// A range with exact ends alone, over every track.
    pub fn range_only_moments(range: MomentSpan) -> Self {
        Self::default().with_range_moments(range)
    }

    /// A range alone over `tracks`; no tracks select nothing.
    pub fn range_on(range: TickSpan, tracks: impl IntoIterator<Item = TrackId>) -> Self {
        Self::default().with_range_on(range, tracks)
    }

    /// A range with exact ends alone over `tracks`; no tracks select nothing.
    pub fn range_on_moments(range: MomentSpan, tracks: impl IntoIterator<Item = TrackId>) -> Self {
        Self::default().with_range_on_moments(range, tracks)
    }

    /// `shape` and the `items` it covers: the range is the shape's span over its tracks.
    pub fn shaped(shape: Shape, items: impl IntoIterator<Item = ItemRef>) -> Self {
        Self {
            items: sorted(items).into(),
            range: Some(shape.span()),
            exact: None,
            tracks: Some(shape.tracks().into()),
            shape: Some(Arc::new(shape)),
        }
    }

    /// The shape the selection was drawn as; none for a range or items alone.
    pub fn shape(&self) -> Option<&Shape> {
        self.shape.as_deref()
    }

    /// The selected items, sorted.
    pub fn items(&self) -> &[ItemRef] {
        &self.items
    }

    /// The selected range in whole ticks: of one with ends between ticks, the ticks around it ([MomentSpan::ticks]).
    pub fn range(&self) -> Option<TickSpan> {
        self.range
    }

    /// The selected range with its exact ends.
    pub fn range_moments(&self) -> Option<MomentSpan> {
        self.exact.or_else(|| self.range.map(MomentSpan::from))
    }

    /// The tracks the range covers, sorted; none when it covers every track, or when there is no range.
    pub fn tracks(&self) -> Option<&[TrackId]> {
        self.range.and(self.tracks.as_deref())
    }

    /// Whether the range covers `track`.
    pub fn covers(&self, track: TrackId) -> bool {
        self.range.is_some() && self.tracks.as_deref().is_none_or(|t| t.binary_search(&track).is_ok())
    }

    /// The tracks of `every` the range covers, in their order: all of them for a range over every track, none without
    /// a range.
    pub fn covered<'a>(&'a self, every: &'a [TrackId]) -> impl Iterator<Item = TrackId> + 'a {
        every.iter().copied().filter(|t| self.covers(*t))
    }

    /// This selection's items and `range` over every track.
    #[must_use]
    pub fn with_range(&self, range: TickSpan) -> Self {
        Self {
            items: Arc::clone(&self.items),
            range: Some(range),
            ..Self::default()
        }
    }

    /// This selection's items and `range`, its ends exact, over every track.
    #[must_use]
    pub fn with_range_moments(&self, range: MomentSpan) -> Self {
        self.with_range(range.ticks()).ending_at(range)
    }

    /// This selection with the exact ends `range` of its range; none kept where they are its whole ticks.
    fn ending_at(mut self, range: MomentSpan) -> Self {
        self.exact = self.range.filter(|r| MomentSpan::from(*r) != range).map(|_| range);
        self
    }

    /// This selection with `range` in place of its own, on another clock (API-7), in whole ticks and exactly: items and
    /// tracks kept, the shape let go, its ticks being of the other clock.
    #[must_use]
    pub(crate) fn crossed(&self, range: Option<(TickSpan, MomentSpan)>) -> Self {
        let on = Self {
            items: Arc::clone(&self.items),
            range: range.map(|(ticks, _)| ticks),
            exact: None,
            tracks: range.and(self.tracks.clone()),
            shape: None,
        };
        match range {
            Some((_, exact)) => on.ending_at(exact),
            None => on,
        }
    }

    /// This selection's items and `range` over `tracks`; no tracks leave the items alone.
    #[must_use]
    pub fn with_range_on(&self, range: TickSpan, tracks: impl IntoIterator<Item = TrackId>) -> Self {
        let tracks = sorted(tracks);
        if tracks.is_empty() {
            return Self { items: Arc::clone(&self.items), ..Self::default() };
        }
        Self {
            items: Arc::clone(&self.items),
            range: Some(range),
            exact: None,
            tracks: Some(tracks.into()),
            shape: None,
        }
    }

    /// This selection's items and `range`, its ends exact, over `tracks`; no tracks leave the items alone.
    #[must_use]
    pub fn with_range_on_moments(&self, range: MomentSpan, tracks: impl IntoIterator<Item = TrackId>) -> Self {
        self.with_range_on(range.ticks(), tracks).ending_at(range)
    }

    /// This selection and `items`, the range kept.
    #[must_use]
    pub fn with_items(&self, items: impl IntoIterator<Item = ItemRef>) -> Self {
        let items = sorted(self.items.iter().copied().chain(items));
        Self {
            items: items.into(),
            range: self.range,
            exact: self.exact,
            tracks: self.tracks.clone(),
            shape: self.shape.clone(),
        }
    }

    /// This selection with `item` added, or taken out when it was selected; the range kept.
    #[must_use]
    pub fn toggled(&self, item: ItemRef) -> Self {
        let mut items: Vec<ItemRef> = self.items.to_vec();
        match items.binary_search(&item) {
            Ok(at) => {
                items.remove(at);
            }
            Err(at) => items.insert(at, item),
        }
        Self {
            items: items.into(),
            range: self.range,
            exact: self.exact,
            tracks: self.tracks.clone(),
            shape: self.shape.clone(),
        }
    }

    /// The range stretched to `to` by its nearer end, `tracks` joining the tracks it covers; without a range, the range
    /// from `anchor` to `to` over `tracks` alone. The items stay.
    #[must_use]
    pub fn extended_to(&self, to: Tick, anchor: Tick, tracks: impl IntoIterator<Item = TrackId>) -> Self {
        self.extended_to_moment(to.into(), anchor.into(), tracks)
    }

    /// As [Self::extended_to], to and from an exact place.
    #[must_use]
    pub fn extended_to_moment(&self, to: Moment, anchor: Moment, tracks: impl IntoIterator<Item = TrackId>) -> Self {
        let Some(r) = self.range_moments() else {
            return self.with_range_on_moments(MomentSpan::between(anchor, to), tracks);
        };
        let range = MomentSpan::between(if r.is_nearer_start(to) { r.end() } else { r.start() }, to);
        match self.tracks.as_deref() {
            None => self.with_range_moments(range),
            Some(own) => self.with_range_on_moments(range, own.iter().copied().chain(tracks)),
        }
    }

    /// The items as one range: the hull of their spans and the range, over their tracks and the range's. A range over
    /// every track stays over every track. `span_of` reads an item's span on the reference clock.
    ///
    /// # Errors
    ///
    /// No item selected, or what `span_of` refuses.
    pub fn items_as_range(&self, mut span_of: impl FnMut(&ItemRef) -> Result<TickSpan, SelectionError>) -> Result<Self, SelectionError> {
        self.items_as_range_moments(|i| span_of(i).map(MomentSpan::from))
    }

    /// As [Self::items_as_range], `span_of` giving the exact span of an item.
    ///
    /// # Errors
    ///
    /// As [Self::items_as_range].
    pub fn items_as_range_moments(
        &self,
        mut span_of: impl FnMut(&ItemRef) -> Result<MomentSpan, SelectionError>,
    ) -> Result<Self, SelectionError> {
        let mut hull = self.range_moments();
        for item in self.items.iter() {
            let s = span_of(item)?;
            hull = Some(hull.map_or(s, |h| h.hull(s)));
        }
        let hull = hull.filter(|_| !self.items.is_empty()).ok_or(SelectionError::NoItems)?;
        Ok(match (self.range, self.tracks.as_deref()) {
            (Some(_), None) => Self::range_only_moments(hull),
            (_, own) => {
                let own = own.into_iter().flatten().copied();
                Self::range_on_moments(hull, self.items.iter().map(|i| i.track).chain(own))
            }
        })
    }

    /// The range's items, as `items_on` gives them for each track of `every` it covers, the range let go.
    ///
    /// # Errors
    ///
    /// No range selected, [SelectionError::TooManyItems] past [SELECTION_ITEMS_MAX] items, or what `items_on`
    /// refuses.
    pub fn range_as_items(
        &self,
        every: impl IntoIterator<Item = TrackId>,
        mut items_on: impl FnMut(TrackId, TickSpan, usize) -> Result<Vec<ItemRef>, SelectionError>,
    ) -> Result<Self, SelectionError> {
        let range = self.range.ok_or(SelectionError::NoRange)?;
        self.covered_items(every, |track, room| items_on(track, range, room))
    }

    /// As [Self::range_as_items], `items_on` taking the range with its exact ends.
    ///
    /// # Errors
    ///
    /// As [Self::range_as_items].
    pub fn range_as_items_moments(
        &self,
        every: impl IntoIterator<Item = TrackId>,
        mut items_on: impl FnMut(TrackId, MomentSpan, usize) -> Result<Vec<ItemRef>, SelectionError>,
    ) -> Result<Self, SelectionError> {
        let range = self.range_moments().ok_or(SelectionError::NoRange)?;
        self.covered_items(every, |track, room| items_on(track, range, room))
    }

    /// The items and those `items_on` gives for each track of `every` the range covers, the room left told to it.
    fn covered_items(
        &self,
        every: impl IntoIterator<Item = TrackId>,
        mut items_on: impl FnMut(TrackId, usize) -> Result<Vec<ItemRef>, SelectionError>,
    ) -> Result<Self, SelectionError> {
        let mut items: Vec<ItemRef> = self.items.to_vec();
        for track in every.into_iter().filter(|t| self.covers(*t)) {
            let room = SELECTION_ITEMS_MAX.saturating_sub(items.len());
            items.extend(items_on(track, room)?);
            if items.len() > SELECTION_ITEMS_MAX {
                return Err(SelectionError::TooManyItems { max: SELECTION_ITEMS_MAX });
            }
        }
        Ok(Self::new(items, None))
    }

    /// Keeps the items `keep` accepts; the range stays. True when an item went.
    ///
    /// The host calls it (through [ViewState::retain_items](crate::ViewState::retain_items) or
    /// [ViewContext::retain_items](crate::ViewContext::retain_items)) after the store dropped items from memory, so no
    /// selection names an item that is gone.
    pub fn retain(&mut self, mut keep: impl FnMut(&ItemRef) -> bool) -> bool {
        if self.items.iter().all(&mut keep) {
            return false;
        }
        let kept: Vec<ItemRef> = self.items.iter().copied().filter(&mut keep).collect();
        self.items = kept.into();
        true
    }

    /// Whether nothing is selected.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.range.is_none()
    }
}

/// The ordinals of the items of `reads` that start in `span`, both its ends included, so the range
/// [Selection::items_as_range] makes of items gives them back; none when they are more than `max`.
///
/// # Errors
///
/// The items' starts do not read.
pub fn items_in(reads: EventLayers<'_, '_>, span: TickSpan, max: usize) -> Result<Option<Range<u64>>, StoreError> {
    let end = span.end().0.saturating_add(1);
    let first = reads.lower_bound(span.start().0)?;
    let last = reads.lower_bound(end)?.max(first);
    let fits = usize::try_from(last - first).is_ok_and(|n| n <= max);
    Ok(fits.then_some(first..last))
}

/// The span of item `ordinal` of `reads`; none when it is not there.
///
/// # Errors
///
/// The item does not read.
pub fn span_of(reads: EventLayers<'_, '_>, ordinal: u64) -> Result<Option<TickSpan>, StoreError> {
    Ok(reads.times(ordinal)?.and_then(|t| TickSpan::new(Tick(t.start), Tick(t.end.max(t.start)))))
}
