//! The window's arrangement, with time running across (frame 1) or down (frame v01).
//!
//! Where the overview strip (its head cell holding the window's name and orientation switch), the ruler, the marker
//! column, the lane heads, the lanes and the readout bar sit.
//!
//! One arrangement serves both orientations ([Orientation] in [WindowSettings], S1): the window turns as a whole, and
//! nothing else changes. Lanes sit side by side across the time axis: rows under a header column when time runs
//! across, columns under a head band when it runs down. The wheel's two axes turn with the window: a wheel turned along
//! the lanes' stack scrolls them across, one turned along time (sideways when time runs across) scrolls time; the
//! host's along key scrolls time with either, its fast key scrolls faster ([wheel], [WheelPreset](crate::WheelPreset)).
//!
//! The arrangement speaks in screen points from the window's top left corner ([Area]): it is the one place where
//! orientation turns along and across into x and y. Lanes keep their own along and across coordinates for their
//! painters.

mod overview;
mod place;
mod readout;

use eventfull_store::LaneTrack;
use eventfull_time::ClockKey;
use shrink_wrap::prelude::*;

use crate::axis::Orientation;
use crate::lane_motion::LaneMotion;
use crate::lanes::Lanes;
use crate::layout::GroupKeyOwned;
use crate::ruler::RulerStyle;
use crate::sweep::Sweep;

pub use overview::OverviewScale;
pub use readout::{RankedField, ReadoutField, RunPlace, fit_readout, ranked_readout, readout, run_place, span_text, view_width};

/// From this window width on, the vertical marker column shows names and the header column is wide (S12).
pub const WIDE_FROM_PX: f32 = 1000.0;
/// Under this window width, [NarrowRuler::CompactUnder900] turns the ruler compact (S3).
pub const COMPACT_RULER_UNDER_PX: f32 = 900.0;
/// Under this window width the header column is at its narrowest (OQ11).
pub const TINY_UNDER_PX: f32 = 600.0;

/// Where the overview strip sits when time runs down (S11); time running across always puts it on top.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum OverviewPlace {
    /// Down the right edge, full height (v01).
    #[default]
    Side,
    /// Across the top, under the toolbar.
    Top,
}

/// What the marker column shows when time runs down (S12).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum MarkerColumn {
    /// Names from [WIDE_FROM_PX] of window width on, numbers only under it.
    #[default]
    ByWidth,
    /// Always names, the wide column.
    Names,
    /// Always numbers only, the narrow column.
    Numbers,
}

/// How much the lanes' heads show (TL-314): the whole head, or a strip of what tells the lanes apart.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum HeadStep {
    /// Everything a head has.
    #[default]
    Full,
    /// The kind's icon, the name and the light.
    Names,
    /// The kind's icon with the light at its corner.
    Icons,
}

/// The narrowest and the widest header column a drag on its edge gives the full heads, in points (TL-314).
pub const HEAD_PX_LIMITS: (u16, u16) = (128, 480);
/// A drag this far under the narrowest full head still gives that one, so the strip comes at a clear pull.
const HEAD_PULL_PX: f32 = 8.0;
/// A drag to less than this gives the strip of icons: halfway between the two strips.
const HEAD_ICONS_UNDER_PX: f32 = 70.0;
/// The full heads take at most this share of the window's width.
const HEAD_SHARE_MAX: f32 = 0.5;

/// How a narrow window draws the ruler (S3, an app setting).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum NarrowRuler {
    /// The style the layout sets, at every width.
    #[default]
    AsSet,
    /// The compact style under [COMPACT_RULER_UNDER_PX] of window width.
    CompactUnder900,
}

/// A window's arrangement settings, saved in its layout: S1, S11 and S12.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default))]
pub struct WindowSettings {
    /// Which way time runs (S1).
    pub orientation: Orientation,
    /// Where the overview strip sits when time runs down (S11).
    pub overview: OverviewPlace,
    /// What the marker column shows when time runs down (S12).
    pub markers: MarkerColumn,
    /// How much the lanes' heads show (TL-314).
    #[default = HeadStep::Full]
    #[since = "w5.29"]
    pub heads: HeadStep,
    /// The header column's width with full heads while time runs across, as a person dragged it (TL-314), within
    /// [HEAD_PX_LIMITS]; none: by the window's width.
    #[default = None]
    #[since = "w5.29"]
    pub head_px: Option<u16>,
}

/// The sizes an arrangement takes, in points, for one orientation; the widget fills them from its theme.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sizes {
    /// The readout bar's height.
    pub readout: f32,
    /// The overview strip's thickness.
    pub overview: f32,
    /// The ruler's thickness across time per style: instrument, vernier, compact.
    pub ruler: [f32; 3],
    /// The marker lane's height when time runs across, while a marker exists.
    pub marker_lane: f32,
    /// The marker column's width when time runs down, while a marker exists: numbers only, and with names.
    pub marker_column: (f32, f32),
    /// The header column when time runs across: wide, narrow, and under [TINY_UNDER_PX].
    pub header: [f32; 3],
    /// A group's row when time runs across, open or folded.
    pub group_row: f32,
    /// The head band's group tier when time runs down.
    pub group_tier: f32,
    /// The head band's track tier when time runs down: plain, and over a lane with a value axis.
    pub track_tier: (f32, f32),
    /// A folded group's column when time runs down.
    pub group_column: f32,
    /// A clock lane group's comb: its row when time runs across, its column when time runs down (TL-23).
    pub clock_comb: f32,
    /// The header column of a strip of names when time runs across (TL-314).
    pub head_names: f32,
    /// The header column of a strip of icons when time runs across.
    pub head_icons: f32,
    /// The head band of either strip when time runs down.
    pub head_row: f32,
}

/// One lane's size across the time axis and whether its head needs the taller track tier.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LaneSize {
    /// Points across the time axis.
    pub across: f32,
    /// Its head carries a value axis: the track tier grows to its taller size.
    pub tall_head: bool,
    /// A default size, no person's: it grows into the room the lanes leave across, so they fill the window (TL-147).
    pub grows: bool,
    /// Its default size by its kind. A lane a person sized counts at it while the lanes of default size share the room,
    /// so its own size moves no other lane (TL-135).
    pub default_across: f32,
}

/// The share of the lanes' room across the pinned area takes at most (TRK-20).
pub const PINNED_SHARE: f32 = 0.5;

/// How many times its size a lane of default size grows at most to fill the window across (TL-147).
pub const GROW_MAX: f32 = 4.0;

/// What an arrangement is made from.
#[derive(Clone, Copy)]
pub struct Input<'a> {
    /// The window's saved settings.
    pub settings: WindowSettings,
    /// The ruler style the layout sets (S2).
    pub ruler_style: RulerStyle,
    /// The app's narrow-ruler setting (S3).
    pub narrow_ruler: NarrowRuler,
    /// The window's size in points, width and height.
    pub size: [f32; 2],
    /// The sizes for the orientation in `settings`.
    pub sizes: &'a Sizes,
    /// The lanes to place, from [crate::lanes::build].
    pub lanes: &'a Lanes,
    /// The rows of `lanes` that slide in, and those gone from them that slide out (TL-269); none moves nothing.
    pub motion: Option<&'a LaneMotion>,
    /// A track's lane size from its layout size ([crate::lanes::Entry::Track]'s `across_px`).
    pub lane: &'a dyn Fn(LaneTrack, Option<u16>) -> LaneSize,
    /// Points the lanes are scrolled across; held to the content by [arrange].
    pub scroll: f32,
    /// Whether any marker exists: without one the marker lane or column takes no room (E7).
    pub markers: bool,
    /// A view lane's size from its id and its layout size ([crate::lanes::Entry::View]'s `across_px`, TL-202).
    pub view: &'a dyn Fn(&str, Option<u16>) -> LaneSize,
    /// The room of the hidden lanes' list after the last lane (TL-339); none by default.
    pub hidden: HiddenRoom,
}

/// The room across that the list of the hidden lanes takes after the last lane (TL-339).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct HiddenRoom {
    /// Points across of its one line. The lanes leave it free as they grow to fill the window.
    pub line: f32,
    /// Points across the list takes under its line while it is open. The lanes keep their sizes and scroll for it.
    pub list: f32,
}

/// A rectangle in screen points from the window's top left corner; empty when a side is not above zero.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Area {
    /// Left edge.
    pub x0: f32,
    /// Top edge.
    pub y0: f32,
    /// Right edge.
    pub x1: f32,
    /// Bottom edge.
    pub y1: f32,
}

impl Area {
    /// The area from `(x0, y0)` to `(x1, y1)`.
    pub const fn new(x0: f32, y0: f32, x1: f32, y1: f32) -> Self {
        Self { x0, y0, x1, y1 }
    }

    /// Its width, 0 when empty.
    pub fn width(&self) -> f32 {
        (self.x1 - self.x0).max(0.0)
    }

    /// Its height, 0 when empty.
    pub fn height(&self) -> f32 {
        (self.y1 - self.y0).max(0.0)
    }

    /// Whether it covers nothing.
    pub fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }

    /// Whether `(x, y)` is inside: left and top edges in, right and bottom out.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }

    /// The part inside `other`.
    pub fn intersect(&self, other: &Self) -> Self {
        Self::new(self.x0.max(other.x0), self.y0.max(other.y0), self.x1.min(other.x1), self.y1.min(other.y1))
    }

    /// Whether the two overlap by more than an edge.
    pub fn overlaps(&self, other: &Self) -> bool {
        !self.intersect(other).is_empty()
    }
}

/// What a slot across the time axis holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlotKind {
    /// A track's lane.
    Track(LaneTrack),
    /// A group's own lane: its row when time runs across, open or folded; a folded group's column when it runs down.
    Group {
        /// Which group, for folding.
        key: GroupKeyOwned,
        /// Its name.
        label: String,
        /// Whether it is folded.
        collapsed: bool,
        /// Every lane inside, for its summary (TRK-11).
        members: Vec<LaneTrack>,
    },
    /// The comb of a lane group on a clock without a map to the reference clock (TL-23).
    Clock(ClockKey),
    /// A view lane, by the id its host registered it under (TL-202).
    View(String),
}

/// One slot across the time axis: a lane with its head and body.
#[derive(Debug, Clone, PartialEq)]
pub struct Slot {
    /// What it holds.
    pub kind: SlotKind,
    /// Its lane group, an index into [Lanes::groups]; 0 is the main one.
    pub lane_group: usize,
    /// Groups around it.
    pub depth: u8,
    /// Its start across, in points from the first slot's start, before scrolling.
    pub across0: f32,
    /// Its end across.
    pub across1: f32,
    /// Its head cell: in the header column, or in the head band's track tier (both tiers for a folded group).
    pub head: Area,
    /// Where it shows across, from and to in points of the window, while it slides in or out (TL-269): its head and body
    /// keep their whole size and are cut there. None for a slot that stands still.
    pub shown: Option<(f32, f32)>,
    /// Its body, where its lane draws along time; the painter clips it to [Arrangement::clip_of] it.
    pub body: Area,
    /// In the pinned area (TRK-20): it does not move with the scroll, and its across counts from the area's start.
    pub pinned: bool,
}

impl Slot {
    /// The lane it shows, if it is a track's lane.
    pub fn track(&self) -> Option<LaneTrack> {
        match self.kind {
            SlotKind::Track(t) => Some(t),
            _ => None,
        }
    }

    /// The lanes it shows: its own, a group's members, none for a clock's comb.
    pub fn tracks(&self) -> &[LaneTrack] {
        match &self.kind {
            SlotKind::Track(t) => core::slice::from_ref(t),
            SlotKind::Group { members, .. } => members,
            SlotKind::Clock(_) | SlotKind::View(_) => &[],
        }
    }

    /// The view lane it shows, by its id, if it is one (TL-202).
    pub fn view(&self) -> Option<&str> {
        match &self.kind {
            SlotKind::View(v) => Some(v),
            _ => None,
        }
    }
}

/// A group's head: a header row when time runs across, a cell of the group tier over its columns when it runs down.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupHead {
    /// Which group.
    pub key: GroupKeyOwned,
    /// Its name.
    pub label: String,
    /// Whether it is folded.
    pub collapsed: bool,
    /// Groups around it.
    pub depth: u8,
    /// Its cell; the painter clips it to [Arrangement::heads].
    pub area: Area,
    /// Its slots, a range of [Arrangement::slots]: its own row and its members when time runs across, the columns
    /// under it when time runs down.
    pub slots: std::ops::Range<usize>,
}

/// How far the lanes scroll across.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Scroll {
    /// Points scrolled, from 0 to `max`.
    pub offset: f32,
    /// The furthest it scrolls; 0 when every lane fits.
    pub max: f32,
    /// Points across of every slot together, and of the hidden lanes' list after them.
    pub content: f32,
    /// Points across the lanes' area shows.
    pub view: f32,
}

/// The corner's cells with full heads: where they sit in the window, or would.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Corner {
    /// The brand cell.
    pub brand: Area,
    /// The marker column's (or lane's) head cell.
    pub markers_head: Area,
    /// The ruler's head cell.
    pub ruler_head: Area,
}

impl Corner {
    /// The cells moved by `(dx, dy)`.
    pub fn moved(&self, dx: f32, dy: f32) -> Self {
        let by = |a: Area| Area::new(a.x0 + dx, a.y0 + dy, a.x1 + dx, a.y1 + dy);
        Self {
            brand: by(self.brand),
            markers_head: by(self.markers_head),
            ruler_head: by(self.ruler_head),
        }
    }

    /// Around all its cells.
    pub fn area(&self) -> Area {
        [self.brand, self.markers_head, self.ruler_head]
            .into_iter()
            .filter(|a| !a.is_empty())
            .reduce(|a, b| Area::new(a.x0.min(b.x0), a.y0.min(b.y0), a.x1.max(b.x1), a.y1.max(b.y1)))
            .unwrap_or_default()
    }
}

/// What opened over the lanes beside a strip (TL-314).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RaisedOf {
    /// The full head of a slot, an index into [Arrangement::slots].
    Head(usize),
    /// The corner's full cells.
    Corner,
}

/// A full head, or the full corner, opened over the lanes beside a strip (TL-314).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Raised {
    /// What opened.
    pub of: RaisedOf,
    /// Its place, whole.
    pub place: Area,
    /// The part of it that shows: a lane scrolled partly out has its head cut with it.
    pub shown: Area,
}

/// Where everything of a window sits.
#[derive(Debug, Clone, PartialEq)]
pub struct Arrangement {
    /// Which way time runs.
    pub orientation: Orientation,
    /// The ruler style drawn: the layout's, or compact in a narrow window (S3).
    pub ruler_style: RulerStyle,
    /// Whether the marker column shows names; numbers only when not.
    pub marker_names: bool,
    /// The readout bar, across the bottom.
    pub readout: Area,
    /// The brand cell at the window's top left corner in both orientations, holding the orientation switch and the
    /// window's name: left of the overview strip on the top row, over the ruler's head where the strip runs down the
    /// side.
    pub brand: Area,
    /// The overview strip's head cell over the strip where it runs down the side, blank; empty on the top row.
    pub overview_head: Area,
    /// The overview strip.
    pub overview: Area,
    /// Whether the overview strip runs down the right edge, along its height; across the top otherwise.
    pub overview_down: bool,
    /// The ruler's head cell, where the lanes' heads meet the ruler.
    pub ruler_head: Area,
    /// The ruler, along time beside the lanes.
    pub ruler: Area,
    /// The marker column's (or lane's) head cell.
    pub markers_head: Area,
    /// The marker column, or the marker lane.
    pub markers: Area,
    /// The pinned lanes' heads (TRK-20): the header column's part beside them, or the head band's part over them;
    /// empty without a pinned lane.
    pub pinned_head: Area,
    /// The pinned area (TRK-20): pinned lanes that do not scroll, under the ruler when time runs across, beside the
    /// marker column when it runs down; empty without a pinned lane.
    pub pinned: Area,
    /// Where the lanes' heads sit: the header column, or the head band.
    pub heads: Area,
    /// Where the lanes' bodies sit.
    pub body: Area,
    /// Every slot in order across, visible or not: the pinned ones first.
    pub slots: Vec<Slot>,
    /// Every group head in order.
    pub groups: Vec<GroupHead>,
    /// The hidden lanes' list after the last lane's head (TL-339), scrolled with the lanes: with time across under it in the
    /// header column, with time down beside it in the head band. Clipped to [Self::heads]; empty without [Input::hidden].
    pub hidden: Area,
    /// How far the lanes scroll; the pinned ones count nowhere in it.
    pub scroll: Scroll,
    /// Slots wholly before the lanes' area, scrolled past.
    pub before: usize,
    /// Slots wholly after it: the "+N lanes" chip at the far edge.
    pub after: usize,
    /// The sweep the lanes are drawn as (TL-197), set by the widget once it knows the view's: points along the screen
    /// map to along through it.
    pub sweep: Option<Sweep>,
    /// How much the lanes' heads show (TL-314).
    pub head_step: HeadStep,
    /// The corner as with full heads: with a strip, what opens over the lanes beside it.
    pub corner: Corner,
    /// A full head across time's direction: the header column's width when time runs across, the track tier's height
    /// when it runs down.
    pub head_full: f32,
    /// What is open beside a strip, set by the widget from the pointer and the keyboard's focus.
    pub raised: Option<Raised>,
}

/// What a point of the window is over.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hit {
    /// The brand cell: the orientation switch and the window's name.
    Brand,
    /// The overview strip's head cell where it runs down the side.
    OverviewHead,
    /// The readout bar.
    Readout,
    /// The overview strip, at points along it from its start.
    Overview(f32),
    /// The ruler's head cell.
    RulerHead,
    /// The ruler, at points along time from the lanes' start.
    Ruler(f32),
    /// The marker column's head cell.
    MarkersHead,
    /// The marker column, at points along time.
    Markers(f32),
    /// A group's head, an index into [Arrangement::groups].
    GroupHead(usize),
    /// A slot's head, an index into [Arrangement::slots].
    Head(usize),
    /// A slot's body, at points along time and across from the slot's start.
    Lane {
        /// Index into [Arrangement::slots].
        slot: usize,
        /// Points along time from the lanes' start.
        along: f32,
        /// Points across from the slot's start.
        across: f32,
    },
}

impl Arrangement {
    /// The lanes' length along time: the viewport's length.
    pub fn along_len(&self) -> f32 {
        match self.orientation {
            Orientation::Horizontal => self.body.width(),
            Orientation::Vertical => self.body.height(),
        }
    }

    /// Points along time from the lanes' start at `(x, y)`: through the sweep while there is one, the nearer edge of
    /// the data in its gap.
    pub fn along_at(&self, x: f32, y: f32) -> f32 {
        let screen = self.screen_at(x, y);
        self.sweep.map_or(screen, |s| s.along_of(f64::from(screen)) as f32)
    }

    /// Points along the screen from the lanes' start at `(x, y)`.
    pub fn screen_at(&self, x: f32, y: f32) -> f32 {
        match self.orientation {
            Orientation::Horizontal => x - self.body.x0,
            Orientation::Vertical => y - self.body.y0,
        }
    }

    /// Whether `slot` shows any of itself in its area: the pinned area or the lanes'.
    pub fn visible(&self, slot: &Slot) -> bool {
        slot.body.overlaps(&self.clip_of(slot))
    }

    /// The area `slot`'s body draws in, clipped to: the pinned area for a pinned lane (TRK-20), else the lanes'.
    /// Of a slot that slides in or out only what shows of it (TL-269).
    pub fn clip_of(&self, slot: &Slot) -> Area {
        self.cut(slot, if slot.pinned { self.pinned } else { self.body })
    }

    /// The area `slot`'s head draws in, clipped to, as [Self::clip_of] its body.
    pub fn head_clip_of(&self, slot: &Slot) -> Area {
        self.cut(slot, if slot.pinned { self.pinned_head } else { self.heads })
    }

    /// `slot`'s body as large as the lane is now: while it slides in or out, what shows of it (TL-269).
    pub fn body_now(&self, slot: &Slot) -> Area {
        self.cut(slot, slot.body)
    }

    /// `slot`'s head as large as the lane is now, as [Self::body_now] its body.
    pub fn head_now(&self, slot: &Slot) -> Area {
        self.cut(slot, slot.head)
    }

    /// `area` cut across to what shows of `slot`.
    fn cut(&self, slot: &Slot, area: Area) -> Area {
        match (slot.shown, self.orientation) {
            (None, _) => area,
            (Some((from, to)), Orientation::Horizontal) => area.intersect(&Area::new(area.x0, from, area.x1, to)),
            (Some((from, to)), Orientation::Vertical) => area.intersect(&Area::new(from, area.y0, to, area.y1)),
        }
    }

    /// The pinned area and the lanes' area together: where any lane's body may draw.
    pub fn lanes_area(&self) -> Area {
        if self.pinned.is_empty() {
            return self.body;
        }
        Area::new(
            self.body.x0.min(self.pinned.x0),
            self.body.y0.min(self.pinned.y0),
            self.body.x1.max(self.pinned.x1),
            self.body.y1.max(self.pinned.y1),
        )
    }

    /// The slots that scroll, with their indices: every slot but the pinned ones.
    fn scrolling(&self) -> impl DoubleEndedIterator<Item = &Slot> {
        self.slots.iter().filter(|s| !s.pinned)
    }

    /// The slots that show, with their indices.
    pub fn visible_slots(&self) -> impl Iterator<Item = (usize, &Slot)> {
        self.slots.iter().enumerate().filter(|(_, s)| self.visible(s))
    }

    /// `offset` held to what the lanes scroll.
    pub fn clamp_scroll(&self, offset: f32) -> f32 {
        offset.clamp(0.0, self.scroll.max)
    }

    /// The scroll a page further on: the first lane the far edge cuts or hides starts at the near edge, so no lane is
    /// skipped; a lane longer than the view moves by the view instead. Held to what the lanes scroll.
    pub fn page_on(&self) -> f32 {
        let s = self.scroll;
        let edge = s.offset + s.view;
        let next = self.scrolling().find(|x| x.across1 > edge).map_or(s.max, |x| x.across0);
        self.clamp_scroll(if next > s.offset { next } else { s.offset + s.view })
    }

    /// The scroll a page back: the last lane the near edge cuts or hides ends at the far edge, so no lane is skipped;
    /// a lane longer than the view moves by the view instead. Held to what the lanes scroll.
    pub fn page_back(&self) -> f32 {
        let s = self.scroll;
        let prev = self.scrolling().rev().find(|x| x.across0 < s.offset).map_or(0.0, |x| x.across1 - s.view);
        self.clamp_scroll(if prev < s.offset { prev } else { s.offset - s.view })
    }

    /// What `(x, y)` is over; none outside every part, or over a part with nothing in it.
    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if let Some(r) = self.raised.filter(|r| r.shown.contains(x, y)) {
            return Some(match r.of {
                RaisedOf::Head(i) => Hit::Head(i),
                RaisedOf::Corner => Hit::Brand,
            });
        }
        let along = self.along_at(x, y);
        if self.brand.contains(x, y) {
            return Some(Hit::Brand);
        }
        if self.overview_head.contains(x, y) {
            return Some(Hit::OverviewHead);
        }
        if self.readout.contains(x, y) {
            return Some(Hit::Readout);
        }
        if self.overview.contains(x, y) {
            let a = if self.overview_down {
                y - self.overview.y0
            } else {
                x - self.overview.x0
            };
            return Some(Hit::Overview(a));
        }
        let fixed = [
            (self.ruler_head, Some(Hit::RulerHead)),
            (self.ruler, Some(Hit::Ruler(along))),
            (self.markers_head, Some(Hit::MarkersHead)),
            (self.markers, Some(Hit::Markers(along))),
        ];
        if let Some((_, hit)) = fixed.iter().find(|(a, _)| a.contains(x, y)) {
            return *hit;
        }
        // the pinned lanes' heads and bodies, which no scrolled lane reaches (TRK-20)
        if self.pinned_head.contains(x, y) {
            return self.slots.iter().position(|s| s.pinned && self.on_head(s, (x, y))).map(Hit::Head);
        }
        if self.heads.contains(x, y) {
            if let Some(i) = self.groups.iter().position(|g| g.area.contains(x, y)) {
                return Some(Hit::GroupHead(i));
            }
            return self.slots.iter().position(|s| !s.pinned && self.on_head(s, (x, y))).map(Hit::Head);
        }
        let area = if self.pinned.contains(x, y) {
            Some(true)
        } else {
            self.body.contains(x, y).then_some(false)
        };
        // a sweep's gap shows nothing to point at (TL-197)
        if let Some(pinned) = area
            && !self.sweep.is_some_and(|s| s.in_gap(f64::from(self.screen_at(x, y))))
        {
            return self
                .slots
                .iter()
                .enumerate()
                .find(|(_, s)| s.pinned == pinned && s.body.contains(x, y) && self.clip_of(s).contains(x, y))
                .map(|(slot, s)| {
                    let across = match self.orientation {
                        Orientation::Horizontal => y - s.body.y0,
                        Orientation::Vertical => x - s.body.x0,
                    };
                    Hit::Lane { slot, along, across }
                });
        }
        None
    }

    /// Whether `slot`'s head shows at `(x, y)`.
    fn on_head(&self, slot: &Slot, (x, y): (f32, f32)) -> bool {
        slot.head.contains(x, y) && self.head_clip_of(slot).contains(x, y)
    }

    /// Whether the heads are a strip (TL-314).
    pub fn is_strip(&self) -> bool {
        self.head_step != HeadStep::Full
    }

    /// The slot whose full head is open beside the strip, with its index.
    pub fn raised_slot(&self) -> Option<(usize, &Slot)> {
        match self.raised?.of {
            RaisedOf::Head(i) => self.slots.get(i).map(|s| (i, s)),
            RaisedOf::Corner => None,
        }
    }

    /// The corner's cells as they sit: with a strip, blank but for the switch.
    pub fn corner_cells(&self) -> Corner {
        Corner {
            brand: self.brand,
            markers_head: self.markers_head,
            ruler_head: self.ruler_head,
        }
    }

    /// What `of` opens beside the strip, a head narrower than `least` with time down as wide as `wide` (TL-314): with
    /// time across to the right of the strip, a head at its lane's height; with time down under it. None with full
    /// heads or for a slot that does not show.
    pub fn raise(&self, of: RaisedOf, (least, wide): (f32, f32)) -> Option<Raised> {
        if !self.is_strip() {
            return None;
        }
        let across = self.orientation == Orientation::Horizontal;
        let (place, within) = match of {
            RaisedOf::Corner => {
                let strip = self.corner_cells().area();
                let by = if across { (strip.x1, 0.0) } else { (0.0, strip.y1) };
                let place = self.corner.moved(by.0, by.1).area();
                (place, place)
            }
            RaisedOf::Head(i) => {
                let slot = self.slots.get(i).filter(|s| self.visible(s))?;
                let clip = self.clip_of(slot);
                if across {
                    let place = Area::new(clip.x0, slot.head.y0, clip.x0 + self.head_full, slot.head.y1);
                    (place, clip)
                } else {
                    let own = slot.body.width();
                    let width = if own < least { wide } else { own };
                    let lanes = self.lanes_area();
                    let x0 = if own < least {
                        slot.body.x0.min(lanes.x1 - width).max(lanes.x0)
                    } else {
                        slot.body.x0
                    };
                    let place = Area::new(x0, clip.y0, x0 + width, clip.y0 + self.head_full);
                    (place, if own < least { lanes } else { clip })
                }
            }
        };
        let shown = place.intersect(&within);
        (!shown.is_empty()).then_some(Raised { of, place, shown })
    }

    /// The visible slot across from `(x, y)`, wherever it lies along: past either end of the lanes, the nearest visible
    /// slot; none while no slot shows.
    pub fn slot_across(&self, x: f32, y: f32) -> Option<usize> {
        let (across, ends) = match self.orientation {
            Orientation::Horizontal => (y, (|s: &Slot| (s.body.y0, s.body.y1)) as fn(&Slot) -> (f32, f32)),
            Orientation::Vertical => (x, (|s: &Slot| (s.body.x0, s.body.x1)) as fn(&Slot) -> (f32, f32)),
        };
        let gap = |s: &Slot| {
            let (a0, a1) = ends(s);
            (a0 - across).max(across - a1).max(0.0)
        };
        self.visible_slots().min_by(|(_, a), (_, b)| gap(a).total_cmp(&gap(b))).map(|(i, _)| i)
    }
}

/// Lays out a window: its fixed parts by orientation, then its slots across, scrolled.
pub fn arrange(input: &Input) -> Arrangement {
    let ruler_style = match input.narrow_ruler {
        NarrowRuler::CompactUnder900 if input.size[0] < COMPACT_RULER_UNDER_PX => RulerStyle::Compact,
        _ => input.ruler_style.known(),
    };
    let marker_names = match input.settings.markers.known() {
        MarkerColumn::Names => true,
        MarkerColumn::Numbers => false,
        _ => input.size[0] >= WIDE_FROM_PX,
    };
    let ruler_px = match ruler_style {
        RulerStyle::Vernier => input.sizes.ruler[1],
        RulerStyle::Compact => input.sizes.ruler[2],
        _ => input.sizes.ruler[0],
    };
    let mut placed = place::slots(input);
    let tall_head = placed.tall_head;
    let track_tier = if tall_head {
        input.sizes.track_tier.1
    } else {
        input.sizes.track_tier.0
    };
    let step = input.settings.heads.known();
    let frame = |pinned_px: f32, step: HeadStep| match input.settings.orientation {
        Orientation::Horizontal => place::across_frame(input, (ruler_px, pinned_px), step),
        Orientation::Vertical => {
            let s = input.sizes;
            let marker_px = match (input.markers, marker_names) {
                (false, _) => 0.0,
                (true, true) => s.marker_column.1,
                (true, false) => s.marker_column.0,
            };
            let band = if step == HeadStep::Full {
                s.group_tier + track_tier
            } else {
                s.head_row
            };
            place::down_frame(input, (ruler_px, marker_px, pinned_px), (band, step))
        }
    };
    // the pinned area takes up to a share of the lanes' room; pinned lanes past it lead the scrolling ones (TRK-20)
    let room = {
        let f = frame(0.0, step);
        match input.settings.orientation {
            Orientation::Horizontal => f.body.height(),
            Orientation::Vertical => f.body.width(),
        }
    };
    let pinned_px = placed.pin_into(room * PINNED_SHARE);
    let fixed = frame(pinned_px, step);
    let full = frame(pinned_px, HeadStep::Full);
    let mut out = Arrangement {
        orientation: input.settings.orientation,
        ruler_style,
        marker_names,
        readout: fixed.readout,
        brand: fixed.brand,
        overview_head: fixed.overview_head,
        overview: fixed.overview,
        overview_down: fixed.overview_down,
        ruler_head: fixed.ruler_head,
        ruler: fixed.ruler,
        markers_head: fixed.markers_head,
        markers: fixed.markers,
        pinned_head: fixed.pinned_head,
        pinned: fixed.pinned,
        heads: fixed.heads,
        body: fixed.body,
        slots: Vec::new(),
        groups: Vec::new(),
        hidden: Area::default(),
        scroll: Scroll::default(),
        before: 0,
        after: 0,
        sweep: None,
        head_step: step,
        corner: Corner {
            brand: full.brand,
            markers_head: full.markers_head,
            ruler_head: full.ruler_head,
        },
        head_full: match input.settings.orientation {
            Orientation::Horizontal => full.heads.width(),
            Orientation::Vertical => track_tier,
        },
        raised: None,
    };
    place::finish(&mut out, placed, input);
    out
}

impl OverviewPlace {
    /// The place itself, or the default for one a newer layout saved that this build does not know.
    pub fn known(self) -> Self {
        match self {
            Self::Unknown(_) => Self::Side,
            s => s,
        }
    }
}

impl HeadStep {
    /// The step itself, or the default for one a newer layout saved that this build does not know.
    pub fn known(self) -> Self {
        match self {
            Self::Unknown(_) => Self::Full,
            s => s,
        }
    }

    /// The step the corner's switch goes to from this one: full heads, names, icons, and full heads again.
    pub fn next(self) -> Self {
        match self.known() {
            Self::Full => Self::Names,
            Self::Names => Self::Icons,
            _ => Self::Full,
        }
    }
}

impl WindowSettings {
    /// Takes a drag of the header column's edge to `px` from the window's near edge (TL-314): the full heads that wide,
    /// or under their narrowest a strip.
    pub fn drag_heads(&mut self, px: f32) {
        let (least, most) = HEAD_PX_LIMITS;
        if px >= f32::from(least) - HEAD_PULL_PX {
            self.heads = HeadStep::Full;
            self.head_px = Some(px.round().clamp(f32::from(least), f32::from(most)) as u16);
        } else if px >= HEAD_ICONS_UNDER_PX {
            self.heads = HeadStep::Names;
        } else {
            self.heads = HeadStep::Icons;
        }
    }

    /// The header column's width with full heads in a window `w` wide, where a person dragged it: at most
    /// [HEAD_SHARE_MAX] of the window, and never under the narrowest.
    fn dragged_head(&self, w: f32) -> Option<f32> {
        let least = f32::from(HEAD_PX_LIMITS.0);
        self.head_px.map(|px| f32::from(px).min(w * HEAD_SHARE_MAX).max(least))
    }
}

impl MarkerColumn {
    /// The setting itself, or the default for one a newer layout saved that this build does not know.
    pub fn known(self) -> Self {
        match self {
            Self::Unknown(_) => Self::ByWidth,
            s => s,
        }
    }
}

/// The modifiers and deltas of one wheel event, in points as the platform reports them, and which way time runs.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Wheel {
    /// Delta across the screen, positive to the right.
    pub dx: f32,
    /// Delta down the screen, positive down.
    pub dy: f32,
    /// The host's along key held ([WheelKeys::along](crate::WheelKeys)): either delta scrolls time (TL-145).
    pub along: bool,
    /// The fast key held: the wheel moves [FAST_WHEEL] times as far (TL-145).
    pub fast: bool,
    /// The zoom key held: the widget zooms instead.
    pub zoom: bool,
    /// Which way time runs on screen: the wheel's axes turn with it.
    pub orientation: Orientation,
}

/// What a wheel event does to a view (frame v10's table, turned with the window): a scroll of time and of the lanes
/// across, both in the same event when a touchpad moved both ways at once (IX-25).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WheelAction {
    /// Points to scroll time along it: positive is later.
    pub time: f32,
    /// Points to scroll the lanes across: positive shows lanes further on.
    pub across: f32,
}

/// One wheel event over one of time's strips (IX-26).
///
/// A strip is the ruler or a host's strip along time. The deltas are in points as the platform reports them; the flags
/// say which of the host's [StripKeys](crate::StripKeys) gestures its keys ask for.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct StripWheel {
    /// Delta across the screen, positive to the right.
    pub dx: f32,
    /// Delta down the screen, positive down.
    pub dy: f32,
    /// The zoom gesture's key held, or none held for the plain wheel's zoom.
    pub zoom: bool,
    /// The along gesture's key held: either delta scrolls time.
    pub along: bool,
    /// The fast gesture's key held: the wheel goes [FAST_WHEEL] times as far.
    pub fast: bool,
}

/// What a wheel event does over one of time's strips: time scrolled and zoomed about the pointer at once.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct StripAction {
    /// Points to scroll time along it: positive is later.
    pub time: f32,
    /// Points of wheel turned towards zooming in: positive zooms in.
    pub zoom: f32,
}

/// What the wheel event `w` does over one of time's strips (IX-26).
///
/// The wheel turned sideways scrolls time, right being later, whatever key is held. Up and down zoom with the zoom
/// gesture asked, up zooming in; with the along gesture either way scrolls time, down and right being later, the larger
/// way only. With neither, up and down do nothing, as over a strip there are no lanes to scroll across. The fast key
/// moves [FAST_WHEEL] times as far.
pub fn strip_wheel(w: StripWheel) -> StripAction {
    let fast = if w.fast { FAST_WHEEL } else { 1.0 };
    // egui reports the content's motion: a wheel turned down moves content up, a negative dy
    let (dx, dy) = (-w.dx * fast, -w.dy * fast);
    if w.along {
        let time = if dx.abs() > dy.abs() { dx } else { dy };
        return StripAction { time, zoom: 0.0 };
    }
    StripAction { time: dx, zoom: if w.zoom { -dy } else { 0.0 } }
}

/// How many times as far the wheel moves with the fast key held (TL-145).
pub const FAST_WHEEL: f32 = 5.0;

/// What the wheel event `w` does to a view.
///
/// The wheel scrolls the lanes and the wheel sideways scrolls time, with the wheel's axes turned as the window is.
/// The along key scrolls time whichever way the wheel turned, so a mouse without a sideways wheel reaches it. The fast
/// key moves [FAST_WHEEL] times as far. Which keys these are, the host's [WheelPreset](crate::WheelPreset) says.
///
/// A wheel turned up or down moves what it scrolls up or down on screen, a wheel turned sideways (a tilt, a touchpad
/// swiped across) moves it sideways. Time across ([Orientation::Horizontal]): up and down scroll the
/// lanes, down showing lanes further on; sideways scrolls time, right and down being later. Time down
/// ([Orientation::Vertical]): up and down scroll time, down being later; sideways scrolls the lane columns, right
/// showing lanes further on. A delta both ways (a touchpad moved diagonally) scrolls both at once (IX-25). With the
/// along key, down and right are later in both, and a delta both ways scrolls time the larger way only. Nothing with
/// the zoom key held.
pub fn wheel(w: Wheel) -> WheelAction {
    if w.zoom {
        return WheelAction::default();
    }
    let fast = if w.fast { FAST_WHEEL } else { 1.0 };
    // egui reports the content's motion: a wheel turned down moves content up, a negative dy
    let (dx, dy) = (-w.dx * fast, -w.dy * fast);
    if w.along {
        let time = if dx.abs() > dy.abs() { dx } else { dy };
        return WheelAction { time, across: 0.0 };
    }
    match w.orientation {
        Orientation::Horizontal => WheelAction { time: dx, across: dy },
        Orientation::Vertical => WheelAction { time: dy, across: dx },
    }
}
