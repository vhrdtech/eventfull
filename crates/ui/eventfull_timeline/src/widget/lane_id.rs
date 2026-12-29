//! One key for every lane with a head: a track's lane or a view lane (TL-202), the comment lane among them (MRK-5).
//! The heads, the lane's menu, its i window, its size, hiding and pinning go through it, whatever the lane shows.

use eventfull_core::TrackId;
use eventfull_store::LaneTrack;
use eventfull_view::arrange::{Slot, SlotKind};
use eventfull_view::{LayoutOwned, Orientation, ROWS_SHOWN_DEFAULT};

use super::heads::{LaneResize, Resized, ViewResize};

/// A lane with a head: a track's, or a view lane's by the id its host registered it under.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum LaneId {
    /// The lane of a track, in the project it is kept apart in, if any.
    Track(LaneTrack),
    /// A view lane (TL-202): [crate::lane_view::COMMENTS_VIEW] for the comment lane.
    View(String),
}

impl From<LaneTrack> for LaneId {
    fn from(t: LaneTrack) -> Self {
        Self::Track(t)
    }
}

impl From<TrackId> for LaneId {
    fn from(t: TrackId) -> Self {
        Self::Track(LaneTrack::of(t))
    }
}

impl From<&str> for LaneId {
    fn from(id: &str) -> Self {
        Self::View(id.to_owned())
    }
}

impl From<String> for LaneId {
    fn from(id: String) -> Self {
        Self::View(id)
    }
}

impl LaneId {
    /// The lane of `slot`; none for a group's or a clock's.
    pub(super) fn of(slot: &Slot) -> Option<Self> {
        match &slot.kind {
            SlotKind::Track(t) => Some(Self::Track(*t)),
            SlotKind::View(v) => Some(Self::View(v.clone())),
            SlotKind::Group { .. } | SlotKind::Clock(_) => None,
        }
    }

    /// Its track, for a track's lane.
    pub(super) fn track(&self) -> Option<LaneTrack> {
        match self {
            Self::Track(t) => Some(*t),
            Self::View(_) => None,
        }
    }

    /// Its size set in `layout` while time runs as `o` says.
    pub(super) fn size_px(&self, layout: &LayoutOwned, o: Orientation) -> Option<u16> {
        match self {
            Self::Track(t) => layout.lane(*t).and_then(|d| d.size_px(o)),
            Self::View(v) => layout.view(v).and_then(|d| d.size_px(o)),
        }
    }

    /// Sets its size in `layout` while time runs as `o` says, and says so; `done` once a drag ends.
    pub(super) fn set_size_px(&self, layout: &mut LayoutOwned, o: Orientation, across_px: Option<u16>, done: bool) -> Resized {
        match self {
            Self::Track(t) => {
                layout.lane_mut(*t).set_size_px(o, across_px);
                Resized::Lane(LaneResize { track: *t, orientation: o, across_px, done })
            }
            Self::View(v) => {
                layout.view_mut(v).set_size_px(o, across_px);
                Resized::View(ViewResize { view: v.clone(), orientation: o, across_px, done })
            }
        }
    }

    /// Leaves it out of the lanes in `layout`, listed among the hidden.
    pub(super) fn hide(&self, layout: &mut LayoutOwned) {
        match self {
            Self::Track(t) => layout.lane_mut(*t).hidden = true,
            Self::View(v) => layout.view_mut(v).hidden = true,
        }
    }

    /// Brings it back among the lanes in `layout`, over a producer's hint too.
    pub(super) fn show(&self, layout: &mut LayoutOwned) {
        match self {
            Self::Track(t) => layout.lane_mut(*t).hidden = false,
            Self::View(v) => layout.view_mut(v).hidden = false,
        }
    }

    /// Whether `layout` keeps it in the pinned area (TRK-20); `default` is a view's own ask, while the layout says
    /// nothing of it.
    pub(super) fn pinned(&self, layout: &LayoutOwned, default: bool) -> bool {
        match self {
            Self::Track(t) => layout.lane(*t).is_some_and(|d| d.pinned),
            Self::View(v) => layout.view(v).and_then(|d| d.pinned).unwrap_or(default),
        }
    }

    /// Keeps it in the pinned area in `layout`, or out of it: a person's choice, kept over a view's own ask.
    pub(super) fn set_pinned(&self, layout: &mut LayoutOwned, on: bool) {
        match self {
            Self::Track(t) => layout.lane_mut(*t).pinned = on,
            Self::View(v) => layout.view_mut(v).pinned = Some(on),
        }
    }

    /// Whether it shows folded to one line as `layout` says (TL-313).
    pub(super) fn folded(&self, layout: &LayoutOwned) -> bool {
        match self {
            Self::Track(t) => layout.lane_folded(*t),
            Self::View(v) => layout.view_folded(v),
        }
    }

    /// Folds it to one line in `layout`, or opens it.
    pub(super) fn set_folded(&self, layout: &mut LayoutOwned, on: bool) {
        match self {
            Self::Track(t) => layout.lane_mut(*t).folded = on,
            Self::View(v) => layout.view_mut(v).folded = on,
        }
    }

    /// How many rows of overlapping items it shows before the rest fold, and whether the fold is open (TL-199).
    pub(super) fn fold(&self, layout: &LayoutOwned) -> (u16, bool) {
        match self {
            Self::Track(t) => layout.lane(*t).map(|d| (d.rows_shown_max(), d.rows_open)),
            Self::View(v) => layout.view(v).map(|d| (d.rows_shown_max(), d.rows_open)),
        }
        .unwrap_or((ROWS_SHOWN_DEFAULT, false))
    }

    /// Sets in `layout` how many rows it shows before the rest fold.
    pub(super) fn set_rows_max(&self, layout: &mut LayoutOwned, n: u16) {
        match self {
            Self::Track(t) => layout.lane_mut(*t).rows_max = Some(n),
            Self::View(v) => layout.view_mut(v).rows_max = Some(n),
        }
    }

    /// Opens its folded rows in `layout`, or folds them.
    pub(super) fn set_rows_open(&self, layout: &mut LayoutOwned, open: bool) {
        match self {
            Self::Track(t) => layout.lane_mut(*t).rows_open = open,
            Self::View(v) => layout.view_mut(v).rows_open = open,
        }
    }

    /// A key for the ids of its head's widgets.
    pub(super) fn key(&self, what: &'static str) -> egui::Id {
        egui::Id::unique((what, self))
    }
}
