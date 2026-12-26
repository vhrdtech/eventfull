//! The saved layout (API-2): lanes by track identity, groups, the reference clock and the zoom, as wire_weaver types.

use shrink_wrap::prelude::*;

use eventfull_core::{ClockRef as SavedClock, KeptClock, ProjectId, RunId, ShownHint, TrackHints, TrackId};
use eventfull_store::{ClockNames, LaneTrack};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Tick};

use crate::arrange::WindowSettings;
use crate::axis::Orientation;
use crate::colour::LaneColour;
use crate::events::{CountScale, GroupGlyph, ItemTime, PICK_MIN_PX_DEFAULT};
use crate::heatmap::{AxisDirection, ColourMap, LevelFloor, LevelSpan, LevelsShown};
use crate::icons::LaneForm;
use crate::numbers::LaneNumbers;
use crate::overlay::OverlaySettings;
use crate::packets::{LaneLook, RowRule};
use crate::ruler::RulerStyle;
use crate::series::{AutoRange, Channels, CursorReadout, Digits, DigitsFrom, NumberWidth, RangeRule, ValueScale};
use crate::snap::CursorSnap;
use crate::transport::FollowStyle;
use crate::xy::{XyDef, XyDefOwned, XyLook};

/// Group nesting depth of a new layout: path prefixes deeper than this do not make groups.
pub const DEPTH_DEFAULT: u8 = 4;

/// Child levels a new layout shows nested in a lane (TRK-8); deeper ones fold into the deepest shown.
pub const NEST_DEFAULT: u8 = 4;

/// One view's layout: what lanes show in which order, how they group, and where the view looks.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct Layout<'i> {
    /// The name a person picks it by among [Layouts].
    pub name: &'i str,
    /// The clock the view's axis counts, named so a device restart still finds it; none picks the first track's.
    pub reference: Option<ClockRef<'i>>,
    /// The visible window on the reference clock, as the view held it; none leaves the view where it is.
    pub window: Option<SavedWindow>,
    /// Lanes a person has changed, the first for a lane (its track and project) counts; their order places no lane:
    /// lanes follow path and id.
    pub lanes: RefVec<'i, LaneDef>,
    /// Groups a person made, in order; a track sits in the first that names it.
    pub groups: RefVec<'i, GroupDef<'i>>,
    /// Groups shown folded, user groups and default ones alike; of those that start folded, the ones shown open
    /// ([LayoutOwned::is_collapsed]).
    pub collapsed: RefVec<'i, GroupKey<'i>>,
    /// Lanes a person drew other tracks over (TRK-18), one per host; each replaces whole what hints say of its host.
    pub overlays: RefVec<'i, OverlayDef<'i>>,
    /// Levels of default groups made from the path prefix; 0 makes none.
    pub depth_max: u8,
    /// Child levels shown nested in a lane; deeper child tracks get no lane and fold into the deepest shown level.
    pub nest_max: u8,
    /// The time ruler's style (S2).
    pub ruler_style: RulerStyle,
    /// The debug overlay over the lanes, off by default (TL-68).
    pub overlay: OverlaySettings,
    /// The window's arrangement: orientation, overview strip and marker column (S1, S11, S12).
    pub arrangement: WindowSettings,
    /// Where the pointer puts the cursor: on any tick, on a track's samples or on a period's multiples (TL-156).
    #[default = CursorSnap::Free]
    #[since = "w2.2"]
    pub cursor_snap: CursorSnap,
    /// How follow moves the view: scroll or turn pages (TL-197).
    #[default = FollowStyle::Scroll]
    #[since = "w5.4"]
    pub follow: FollowStyle,
    /// View lanes a person changed (TL-202), by the id the host registers each view under; the first for a view counts.
    /// A view not registered now keeps its settings for when it is.
    #[default = Default::default()]
    #[since = "w5.7"]
    pub views: RefVec<'i, ViewDef<'i>>,
    /// How long an item alone must be drawn for the pointer to pick it alone, in points (TL-206); none is
    /// [PICK_MIN_PX_DEFAULT]. Read by [LayoutOwned::pick_min_px].
    #[default = None]
    #[since = "w5.9"]
    pub pick_min_px: Option<u8>,
    /// Attached projects whose tracks get lanes of their own (a comparison); the layers of every other project merge
    /// into the host's lanes, one lane per track. A project kept apart that is not attached now keeps its lanes'
    /// settings for when it is.
    #[default = Default::default()]
    #[since = "w5.17"]
    pub apart: RefVec<'i, ProjectId>,
    /// The lanes in the order a person dragged them into (TL-18), with the group each was dragged into; empty: the
    /// identity order. Lanes of every lane group in one list. A lane listed twice counts once, and one not listed, as
    /// a new device's, follows the lane before it in the identity order.
    #[default = Default::default()]
    #[since = "w5.26"]
    pub order: RefVec<'i, LanePlace<'i>>,
    /// Every lane stands open and keeps its [LaneDef::folded] for later (TL-313); groups fold either way. Off, a lane
    /// folds to one line by the arrow in its head.
    #[default = false]
    #[since = "w5.29"]
    pub lanes_stay_open: bool,
    /// The size of a folded lane across the time axis, in points (TL-313); none is [FOLDED_PX_DEFAULT]. Read by
    /// [LayoutOwned::folded_px].
    #[default = None]
    #[since = "w5.29"]
    pub folded_px: Option<u8>,
    /// How each XY view draws its path (TL-329), by the view's name; a view not listed draws lines.
    #[default = Default::default()]
    #[since = "w5.31"]
    pub xy: RefVec<'i, XyDef<'i>>,
    /// What the clocks that the layout names by a run are, each once, for a project that does not have the run
    /// ([LayoutOwned::save_clocks]). Empty in memory but for clocks not known there.
    #[default = Default::default()]
    #[since = "w5.35"]
    pub clocks: RefVec<'i, KeptClock>,
    /// Whether the numbers in the items of events tracks draw as graphs, where a lane says nothing of its own
    /// ([LaneDef::numbers], TRK-9). A layout saved without it keeps the items as they were laid out. Read by
    /// [LayoutOwned::numbers].
    #[default = LaneNumbers::Items]
    #[since = "w5.36"]
    pub numbers: LaneNumbers,
}

/// One lane's place among the others, as a person dragged it (TL-18).
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct LanePlace<'i> {
    /// The track the lane shows.
    pub track: TrackId,
    /// The project kept apart whose lane of the track it is ([LaneDef::project]); none for the merged lane.
    pub project: Option<ProjectId>,
    /// The path group it was dragged into, by its segments, in place of its own path's; none leaves it in its own.
    /// Membership of a group a person made is [GroupDef::members].
    pub group: Option<PathGroup<'i>>,
}

/// A group by path prefix, as [GroupKey::Path] keys it.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct PathGroup<'i> {
    /// The segments, outermost first; empty is outside every group.
    pub segments: RefVec<'i, &'i str>,
}

impl LanePlaceOwned {
    /// The lane it places.
    pub fn lane(&self) -> LaneTrack {
        LaneTrack { track: self.track, project: self.project, run: None }
    }
}

/// The reference clock a layout names: its key and what survives a restart of the device that counts it.
///
/// A [ClockKey] of a boot or epoch clock holds the boot count, so after a restart the same clock has a new key. The
/// origin and the label stay, and [ClockRefOwned::matches] finds the clock again by them.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct ClockRef<'i> {
    /// The clock's key when the layout was saved.
    pub key: ClockKey,
    /// What tick 0 is, as the clock told when it was saved.
    pub origin: ClockOrigin,
    /// The clock's label when it was saved.
    pub label: &'i str,
    /// A run that defines the key: the clock is the one it defines. None for a clock that no run defines, and in what older
    /// builds saved ([LayoutOwned::save_clocks]).
    #[default = None]
    #[since = "w5.35"]
    pub run: Option<RunId>,
}

/// How a saved reference clock relates to a clock now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockMatch {
    /// The same key: the same clock.
    Same,
    /// Another key of a boot or epoch clock with the same origin and label: the same thing counting after a restart.
    /// Ticks saved against the old clock mean nothing on it, so a saved window is not shown.
    Restarted,
    /// Another clock.
    Other,
}

impl ClockRefOwned {
    /// The reference to write for `clock`.
    pub fn of(clock: &Clock) -> Self {
        Self {
            key: clock.key(),
            origin: clock.origin(),
            label: clock.label().to_owned(),
            run: None,
        }
    }

    /// How this reference relates to `clock`.
    pub fn matches(&self, clock: &Clock) -> ClockMatch {
        if self.key == clock.key() && self.run.is_none() {
            ClockMatch::Same
        } else if matches!(self.origin, ClockOrigin::Boot | ClockOrigin::Epoch)
            && self.origin == clock.origin()
            && self.label == clock.label()
        {
            ClockMatch::Restarted
        } else {
            ClockMatch::Other
        }
    }
}

/// A view's window exactly: its anchor tick and the f64 seconds from it, so zoom below one tick survives a save.
/// On the wire, a window whose values are not finite or whose span is not above zero does not decode.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq), validate = SavedWindow::validate)]
pub struct SavedWindow {
    /// The tick of the reference clock the offsets count from.
    pub anchor: Tick,
    /// Seconds from the anchor to the window's start.
    // spirit-level: allow(C0033) saved data: the layout's wire shape (w5.0) keeps the field
    pub start_s: f64,
    /// The visible span in seconds.
    // spirit-level: allow(C0033) saved data: the layout's wire shape (w5.0) keeps the field
    pub span_s: f64,
}

impl SavedWindow {
    fn validate(&self) -> Result<(), shrink_wrap::Error> {
        let finite = self.start_s.is_finite() && self.span_s.is_finite() && (self.start_s + self.span_s).is_finite();
        if finite && self.span_s > 0.0 {
            Ok(())
        } else {
            Err(shrink_wrap::Error::SubtypeOutOfRange)
        }
    }
}

/// The size of a folded lane across the time axis in points, while the layout says none (TL-313).
pub const FOLDED_PX_DEFAULT: u8 = 22;
/// The sizes a folded lane takes, in points: a line of text, and less than a head of two lines.
pub const FOLDED_PX_LIMITS: core::ops::RangeInclusive<u8> = 16..=32;

/// One lane's settings, by the identity of its track.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct LaneDef {
    /// The track the lane shows.
    pub track: TrackId,
    /// Size across the time axis in points while time runs across, a row's height; none is the widget's default.
    pub across_px: Option<u16>,
    /// Left out of the lanes and listed among the hidden.
    pub hidden: bool,
    /// Kept at the start of its lane group, out of any group.
    pub pinned: bool,
    /// Placed by its path, not under the lane of its `parent` or `source` (TRK-17).
    pub detach: bool,
    /// A series lane's channels: overlaid or a lane each (S5).
    pub channels: Channels,
    /// An event lane's groups: histogram, block or hatched (OQ1).
    pub glyph: GroupGlyph,
    /// How a series track's value range follows its samples as it grows, or the bounds it is held at
    /// ([RangeRule::Bounds], TL-45).
    pub range: RangeRule,
    /// The count an event lane's group draws at full height (S31).
    pub scale: CountScale,
    /// How a series lane spaces its values: linear or log (TL-45).
    pub values: ValueScale,
    /// How an event lane draws its items: glyphs or packet rows (E14).
    pub look: LaneLook,
    /// Where a packet lane's rows merge into groups (S8).
    pub rows: RowRule,
    /// Where an event lane draws an item alone: where it shows, a packet at its presentation time, or at its start
    /// (TL-142).
    #[default = ItemTime::Shown]
    #[since = "w1.3"]
    pub time: ItemTime,
    /// Size across the time axis in points while time runs down, a column's width; none is the widget's default
    /// (TL-147).
    #[default = None]
    #[since = "w1.4"]
    pub down_px: Option<u16>,
    /// Significant digits the lane writes its values with, its readout one more ([Digits]); none, or a count outside
    /// [Digits::MIN] to [Digits::MAX], is [Digits::DEFAULT] (TL-45). Read and set by [Self::digits] and
    /// [Self::set_digits].
    #[default = None]
    #[since = "w2.1"]
    pub digits: Option<u8>,
    /// Where a series lane counts its digits: at its range's larger bound, or over its span where that writes more
    /// decimals ([DigitsFrom], TL-45).
    #[default = DigitsFrom::Span]
    #[since = "w2.1"]
    pub digits_from: DigitsFrom,
    /// What a series lane writes at the cursor between two samples: the last sample held, the line between them,
    /// or both ([CursorReadout], TRK-2).
    #[default = CursorReadout::Held]
    #[since = "w2.1"]
    pub cursor_readout: CursorReadout,
    /// What fills the integer digits a series lane's numbers do not use, as wide as its range's bound with a sign's place
    /// ([NumberWidth], TL-157).
    #[default = NumberWidth::Natural]
    #[since = "w2.2"]
    pub width: NumberWidth,
    /// The lane's colour as a person picked it: a palette entry or a colour of its own ([LaneColour], TL-161); none
    /// takes the hue the view picks by the producer's hint, else by the track's name.
    #[default = None]
    #[since = "w3.1"]
    pub colour: Option<LaneColour>,
    /// How the lane draws its track: as its kind draws it, or as icons of its value at regular times ([LaneForm],
    /// TL-162).
    #[default = LaneForm::Auto]
    #[since = "w3.1"]
    pub form: LaneForm,
    /// The lane's sync lock is off: a ripple on another edit track leaves its clips in place, a music bed under the
    /// cuts (TL-165). Every lane is sync-locked by default, so a ripple keeps picture and sound in sync. Read by
    /// [Self::sync_locked].
    #[default = false]
    #[since = "w5.2"]
    pub sync_off: bool,
    /// Size of the icon row across the time axis in points, in a lane drawn as icons and data
    /// ([LaneForm::IconsAndData], TL-186); the data row takes the rest of the lane's size. None is the widget's
    /// default.
    #[default = None]
    #[since = "w5.3"]
    pub icons_px: Option<u16>,
    /// How many rows an event lane of overlapping items shows before the rest fold into its last row (TL-199); none
    /// is [ROWS_SHOWN_DEFAULT]. Read by [Self::rows_shown_max].
    #[default = None]
    #[since = "w5.6"]
    pub rows_max: Option<u16>,
    /// The lane's folded rows are open: every row of overlapping items shows (TL-199).
    #[default = false]
    #[since = "w5.6"]
    pub rows_open: bool,
    /// The attached project whose lane of the track this is, one the layout keeps apart ([Layout::apart]); none for
    /// the lane the host's own layers and every other project's merge in.
    #[default = None]
    #[since = "w5.17"]
    pub project: Option<ProjectId>,
    /// The colour map a heat-map lane draws its levels with ([ColourMap], TL-258); none takes the theme's.
    #[default = None]
    #[since = "w5.20"]
    pub heat_map: Option<ColourMap>,
    /// Which way a heat-map lane's fixed axis runs across it ([AxisDirection], TL-270): rising, or falling for a list
    /// read from the top.
    #[default = AxisDirection::Rising]
    #[since = "w5.21"]
    pub fixed_axis: AxisDirection,
    /// Decibels a heat-map lane of a power or of levels spans at most below its top ([LevelSpan], TL-294); none leaves
    /// its levels to [Self::level_floor]. Read by [Self::levels].
    #[default = None]
    #[since = "w5.25"]
    pub level_span: Option<LevelSpan>,
    /// Where a heat-map lane without a [Self::level_span] starts its levels ([LevelFloor], TL-294); none follows the
    /// view's default. Read by [Self::levels], set by [Self::set_levels].
    #[default = None]
    #[since = "w5.27"]
    pub level_floor: Option<LevelFloor>,
    /// Whether a series lane's value range follows the samples the window shows ([AutoRange], TL-308), in place of
    /// [Self::range].
    #[default = AutoRange::Off]
    #[since = "w5.28"]
    pub auto_range: AutoRange,
    /// A series lane's value range keeps zero in its middle (TL-308), so negative and positive values take the same
    /// scale; bounds given ([RangeRule::Bounds]) stay as given.
    #[default = false]
    #[since = "w5.28"]
    pub symmetric: bool,
    /// Folded to one line (TL-313), in effect unless [Layout::lanes_stay_open]. Read by
    /// [LayoutOwned::lane_folded].
    #[default = false]
    #[since = "w5.29"]
    pub folded: bool,
    /// Whether the numbers in the track's items draw as graphs ([LaneNumbers], TRK-9). Read by [LayoutOwned::numbers].
    #[default = LaneNumbers::Auto]
    #[since = "w5.36"]
    pub numbers: LaneNumbers,
    /// A series lane's value range takes in zero, wherever its values lie; bounds given ([RangeRule::Bounds]) stay as given.
    #[default = false]
    #[since = "w5.36"]
    pub with_zero: bool,
    /// Whether the graphs of the track's numbers take in those that only count its items, an index or a sequence number
    /// ([GraphFields::counters](crate::decode::GraphFields::counters)).
    #[default = false]
    #[since = "w5.36"]
    pub counters: bool,
}

/// How many rows an event lane of overlapping items shows before the rest fold, where its [LaneDef] sets none (TL-199).
pub const ROWS_SHOWN_DEFAULT: u16 = 8;

/// One view lane's settings (TL-202), by the id its host registers the view under.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct ViewDef<'i> {
    /// The view's id, as its host registers it: `zyablik.pictures`, `eventfull.comments`.
    pub view: &'i str,
    /// Size across the time axis in points while time runs across; none is the view's default.
    pub across_px: Option<u16>,
    /// Size across the time axis in points while time runs down; none is the view's default.
    pub down_px: Option<u16>,
    /// Left out of the lanes and listed among the hidden.
    pub hidden: bool,
    /// Kept in the pinned area (TRK-20), or out of it; none is what the view's host registered it with.
    pub pinned: Option<bool>,
    /// How many rows it shows before the rest fold (TL-199); none is [ROWS_SHOWN_DEFAULT].
    pub rows_max: Option<u16>,
    /// Its folded rows are open: every row shows.
    pub rows_open: bool,
    /// Folded to one line (TL-313), as [LaneDef::folded]. Read by [LayoutOwned::view_folded].
    #[default = false]
    #[since = "w5.29"]
    pub folded: bool,
}

/// A lane with other tracks drawn over it (TRK-18): its host track and the layers, bottom first.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct OverlayDef<'i> {
    /// The track whose lane the layers are drawn in.
    pub host: TrackId,
    /// The layers over the host, bottom first; empty takes out every layer the producers' hints give the host.
    pub layers: RefVec<'i, LayerRef>,
    /// The project kept apart whose lane of [Self::host] it is ([LaneDef::project]); none for the merged lane.
    #[default = None]
    #[since = "w5.17"]
    pub host_project: Option<ProjectId>,
}

/// One layer of an overlay lane: a track, read at its current pointer or in one run.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct LayerRef {
    /// The track drawn.
    pub track: TrackId,
    /// The run it is read in alone: run 3 of a signal over run 5 of it; none reads the track's current pointer.
    pub run: Option<RunId>,
    /// The project kept apart whose lane of the track is drawn ([LaneDef::project]): another project's track over
    /// the host's lane. None for the merged lane.
    #[default = None]
    #[since = "w5.17"]
    pub project: Option<ProjectId>,
}

impl LayerRef {
    /// `track` at its current pointer, in the merged lane.
    pub fn current(track: TrackId) -> Self {
        Self::of(LaneTrack::of(track))
    }

    /// The lane `lane` at its track's current pointer.
    pub fn of(lane: LaneTrack) -> Self {
        Self { track: lane.track, run: None, project: lane.project }
    }

    /// The lane it draws: a run pins it to that run alone (TRK-23), read in place of its merged layers.
    pub fn lane(&self) -> LaneTrack {
        LaneTrack { track: self.track, project: self.project, run: self.run }
    }
}

impl OverlayDefOwned {
    /// The lane the layers are drawn in.
    pub fn host_lane(&self) -> LaneTrack {
        LaneTrack { track: self.host, project: self.host_project, run: None }
    }
}

/// A group a person made: a name and its members.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct GroupDef<'i> {
    /// The name it shows and is keyed by.
    pub name: &'i str,
    /// The tracks in it, in the order made.
    pub members: RefVec<'i, TrackId>,
    /// View lanes in it (TL-202), by the id the host registers each view under: they lead its lanes in this order and
    /// fold with it, pinned or not. A view in two groups sits in the first.
    #[default = Default::default()]
    #[since = "w5.11"]
    pub views: RefVec<'i, &'i str>,
}

/// Which group: a default one by its path prefix, or one a person made by its name.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq, Eq), derive_owned(PartialOrd, Ord, Hash), ww_repr = u4)]
pub enum GroupKey<'i> {
    /// The readable path segments every member's path starts with.
    Path {
        /// The segments, outermost first.
        segments: RefVec<'i, &'i str>,
    },
    /// A group a person made. Its members on another clock than the view's axis form a group of their own under the
    /// same name, which folds on its own.
    User {
        /// Its name.
        name: &'i str,
        /// The clock of the lane group the header is in; none on the view's axis.
        clock: Option<ClockKey>,
        /// The run whose definition of that clock is meant, as [ClockRef::run].
        #[default = None]
        #[since = "w5.35"]
        run: Option<RunId>,
    },
    /// The lanes hanging under a track's lane: its children and derived tracks (TRK-17).
    Under {
        /// The track of that lane.
        track: TrackId,
    },
    /// The graphs of a track's numbers past the first ones (TRK-9). It starts folded: listed among the folded groups, it
    /// is open.
    #[since = "w5.36"]
    MoreFields {
        /// The track whose items hold the numbers.
        track: TrackId,
    },
}

/// Named layouts of one capture or project, one of them in use.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct Layouts<'i> {
    /// The name of the layout in use.
    pub active: &'i str,
    /// Every layout, names unique.
    pub layouts: RefVec<'i, Layout<'i>>,
}

impl LaneDef {
    /// A lane of `lane` with no settings changed; a [TrackId] names its merged lane.
    pub fn new(lane: impl Into<LaneTrack>) -> Self {
        let LaneTrack { track, project, run: _ } = lane.into();
        Self {
            track,
            project,
            across_px: None,
            hidden: false,
            pinned: false,
            detach: false,
            channels: Channels::Auto,
            glyph: GroupGlyph::Histogram,
            range: RangeRule::Widen,
            values: ValueScale::Linear,
            scale: CountScale::To1M,
            look: LaneLook::Auto,
            rows: RowRule::Line,
            time: ItemTime::Shown,
            down_px: None,
            digits: None,
            digits_from: DigitsFrom::Span,
            cursor_readout: CursorReadout::Held,
            width: NumberWidth::Natural,
            colour: None,
            form: LaneForm::Auto,
            sync_off: false,
            icons_px: None,
            rows_max: None,
            rows_open: false,
            heat_map: None,
            fixed_axis: AxisDirection::Rising,
            level_span: None,
            level_floor: None,
            auto_range: AutoRange::Off,
            symmetric: false,
            folded: false,
            numbers: LaneNumbers::Auto,
            with_zero: false,
            counters: false,
        }
    }

    /// The lane it sets.
    pub fn lane(&self) -> LaneTrack {
        LaneTrack { track: self.track, project: self.project, run: None }
    }

    /// How many rows it shows before the rest fold (TL-199): as set, at least 1, else [ROWS_SHOWN_DEFAULT].
    pub fn rows_shown_max(&self) -> u16 {
        self.rows_max.map_or(ROWS_SHOWN_DEFAULT, |r| r.max(1))
    }

    /// Which levels its heat map shows as set (TL-294); None where it follows the view's default.
    pub fn levels(&self) -> Option<LevelsShown> {
        match (self.level_span, self.level_floor) {
            (Some(span), _) => Some(LevelsShown::Span(span)),
            (None, Some(LevelFloor::Lowest)) => Some(LevelsShown::All),
            (None, Some(LevelFloor::Quietest)) => Some(LevelsShown::Quietest),
            (None, None | Some(LevelFloor::Unknown(_))) => None,
        }
    }

    /// Sets which levels its heat map shows; None follows the view's default.
    pub fn set_levels(&mut self, levels: Option<LevelsShown>) {
        (self.level_span, self.level_floor) = match levels {
            None => (None, None),
            Some(LevelsShown::All) => (None, Some(LevelFloor::Lowest)),
            Some(LevelsShown::Quietest) => (None, Some(LevelFloor::Quietest)),
            Some(LevelsShown::Span(span)) => (Some(span), None),
        };
    }

    /// Whether a ripple on another edit track moves this lane's clips too (TL-165).
    pub fn sync_locked(&self) -> bool {
        !self.sync_off
    }

    /// The significant digits it writes its values with: as set, else [Digits::DEFAULT].
    pub fn digits(&self) -> Digits {
        self.digits.and_then(Digits::new).unwrap_or_default()
    }

    /// Sets the significant digits it writes its values with; none gives it [Digits::DEFAULT], also when it changes.
    pub fn set_digits(&mut self, digits: Option<Digits>) {
        self.digits = digits.map(Digits::get);
    }

    /// Its size across the time axis in points while time runs as `o` says: [Self::across_px] or [Self::down_px].
    pub fn size_px(&self, o: Orientation) -> Option<u16> {
        match o {
            Orientation::Vertical => self.down_px,
            Orientation::Horizontal => self.across_px,
        }
    }

    /// Sets its size across the time axis while time runs as `o` says; none gives it the widget's default.
    pub fn set_size_px(&mut self, o: Orientation, px: Option<u16>) {
        match o {
            Orientation::Vertical => self.down_px = px,
            Orientation::Horizontal => self.across_px = px,
        }
    }
}

impl ViewDefOwned {
    /// A view lane with no settings changed.
    pub fn new(view: impl Into<String>) -> Self {
        Self {
            view: view.into(),
            across_px: None,
            down_px: None,
            hidden: false,
            pinned: None,
            rows_max: None,
            rows_open: false,
            folded: false,
        }
    }

    /// How many rows it shows before the rest fold (TL-199): as set, at least 1, else [ROWS_SHOWN_DEFAULT].
    pub fn rows_shown_max(&self) -> u16 {
        self.rows_max.map_or(ROWS_SHOWN_DEFAULT, |r| r.max(1))
    }

    /// Its size across the time axis in points while time runs as `o` says.
    pub fn size_px(&self, o: Orientation) -> Option<u16> {
        match o {
            Orientation::Vertical => self.down_px,
            Orientation::Horizontal => self.across_px,
        }
    }

    /// Sets its size across the time axis while time runs as `o` says; none gives it the view's default.
    pub fn set_size_px(&mut self, o: Orientation, px: Option<u16>) {
        match o {
            Orientation::Vertical => self.down_px = px,
            Orientation::Horizontal => self.across_px = px,
        }
    }
}

/// Whether a lane set as `def` is left out: a person's setting wins over its producer's `hints`.
pub(crate) fn hides(def: Option<&LaneDef>, hints: &TrackHints) -> bool {
    def.map_or(hints.shown == ShownHint::Hidden, |def| def.hidden)
}

/// Whether the group `key` is folded while the layout says nothing of it: the layout lists it once it is open.
fn starts_folded(key: &GroupKeyOwned) -> bool {
    matches!(key, GroupKeyOwned::MoreFields { .. })
}

impl LayoutOwned {
    /// An empty layout called `name`: identity order, default groups [DEPTH_DEFAULT] deep.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            reference: None,
            window: None,
            lanes: Vec::new(),
            groups: Vec::new(),
            collapsed: Vec::new(),
            overlays: Vec::new(),
            depth_max: DEPTH_DEFAULT,
            nest_max: NEST_DEFAULT,
            ruler_style: RulerStyle::Instrument,
            overlay: OverlaySettings::default(),
            arrangement: WindowSettings::default(),
            cursor_snap: CursorSnap::Free,
            follow: FollowStyle::Scroll,
            views: Vec::new(),
            pick_min_px: None,
            apart: Vec::new(),
            order: Vec::new(),
            lanes_stay_open: false,
            folded_px: None,
            xy: Vec::new(),
            clocks: Vec::new(),
            numbers: LaneNumbers::Items,
        }
    }

    /// How the numbers in the items of `lane`'s track are drawn (TRK-9): as the lane says, else as the layout does.
    pub fn numbers(&self, lane: impl Into<LaneTrack>) -> LaneNumbers {
        self.lane(lane).map_or(LaneNumbers::Auto, |d| d.numbers).or(self.numbers)
    }

    /// How XY view `view` draws its path (TL-329): as set, else lines.
    pub fn xy_look(&self, view: &str) -> XyLook {
        self.xy.iter().find(|d| d.view == view).map_or(XyLook::default(), |d| d.look())
    }

    /// Sets how XY view `view` draws its path.
    pub fn set_xy_look(&mut self, view: &str, look: XyLook) {
        let def = XyDefOwned::new(view, look);
        match self.xy.iter_mut().find(|d| d.view == view) {
            Some(d) => *d = def,
            None => self.xy.push(def),
        }
    }

    /// Whether lane `lane` shows folded to one line (TL-313): a person folded it, and the layout folds lanes.
    pub fn lane_folded(&self, lane: impl Into<LaneTrack>) -> bool {
        !self.lanes_stay_open && self.lane(lane).is_some_and(|d| d.folded)
    }

    /// Whether view `view`'s lane shows folded to one line, as [Self::lane_folded].
    pub fn view_folded(&self, view: &str) -> bool {
        !self.lanes_stay_open && self.view(view).is_some_and(|d| d.folded)
    }

    /// The size of a folded lane across the time axis in points (TL-313): as set, held to [FOLDED_PX_LIMITS], else
    /// [FOLDED_PX_DEFAULT].
    pub fn folded_px(&self) -> u8 {
        let (min, max) = (*FOLDED_PX_LIMITS.start(), *FOLDED_PX_LIMITS.end());
        self.folded_px.map_or(FOLDED_PX_DEFAULT, |px| px.clamp(min, max))
    }

    /// How long an item alone must be drawn for the pointer to pick it alone, in points (TL-206): as set, else
    /// [PICK_MIN_PX_DEFAULT]. Shorter items and groups show the beam over what lies under the pointer.
    pub fn pick_min_px(&self) -> f64 {
        f64::from(self.pick_min_px.unwrap_or(PICK_MIN_PX_DEFAULT))
    }

    /// The settings of view `view`'s lane (TL-202), if any were saved.
    pub fn view(&self, view: &str) -> Option<&ViewDefOwned> {
        self.views.iter().find(|v| v.view == view)
    }

    /// The settings of view `view`'s lane, added at the end when missing.
    ///
    /// # Panics
    ///
    /// Only on a broken invariant of this crate: the index was found or just pushed.
    pub fn view_mut(&mut self, view: &str) -> &mut ViewDefOwned {
        let i = if let Some(i) = self.views.iter().position(|v| v.view == view) {
            i
        } else {
            self.views.push(ViewDefOwned::new(view));
            self.views.len() - 1
        };
        self.views.get_mut(i).expect("the index was found or just pushed")
    }

    /// The projects kept apart, each with lanes of its own.
    pub fn apart(&self) -> eventfull_store::Apart {
        self.apart.iter().copied().collect()
    }

    /// Keeps `project`'s tracks in lanes of their own, or merges them into the host's lanes; true when that changed
    /// anything. Its lanes' settings stay for when it is kept apart again.
    pub fn set_apart(&mut self, project: ProjectId, apart: bool) -> bool {
        let had = self.apart.contains(&project);
        if apart && !had {
            self.apart.push(project);
        } else if !apart && had {
            self.apart.retain(|p| *p != project);
        }
        had != apart
    }

    /// The settings of lane `lane`, if any were saved; a [TrackId] names its merged lane.
    pub fn lane(&self, lane: impl Into<LaneTrack>) -> Option<&LaneDef> {
        let lane = lane.into();
        self.lanes.iter().find(|l| l.lane() == lane)
    }

    /// Whether `lane` is left out: as a person set it, else as its producer's `hints` ask.
    pub fn hides(&self, lane: LaneTrack, hints: &TrackHints) -> bool {
        hides(self.lane(lane), hints)
    }

    /// The settings of lane `lane`, added at the end of the order when missing.
    ///
    /// # Panics
    ///
    /// Only on a broken invariant of this crate: the index was found or just pushed.
    pub fn lane_mut(&mut self, lane: impl Into<LaneTrack>) -> &mut LaneDef {
        let lane = lane.into();
        let i = if let Some(i) = self.lanes.iter().position(|l| l.lane() == lane) {
            i
        } else {
            self.lanes.push(LaneDef::new(lane));
            self.lanes.len() - 1
        };
        self.lanes.get_mut(i).expect("the index was found or just pushed")
    }

    /// Drops what names a track `gone` accepts: its lane settings, its place in the order and in groups, the fold of the lanes under
    /// it, its overlay and its layers, a group left with no member track or view and its fold, and an overlay left
    /// with no layer. Returns how many tracks' settings went.
    ///
    /// `gone` says a track will not return (its runs are deleted and collected): a track that is only not shown now,
    /// like a device not yet connected, keeps its lane. Without this, lanes of tracks that never return pile up.
    pub fn drop_gone(&mut self, gone: impl Fn(TrackId) -> bool) -> usize {
        let before = self.lanes.len();
        self.lanes.retain(|l| !gone(l.track));
        let dropped = before - self.lanes.len();
        self.order.retain(|p| !gone(p.track));
        for g in &mut self.groups {
            g.members.retain(|t| !gone(*t));
        }
        let empty = |g: &GroupDefOwned| g.members.is_empty() && g.views.is_empty();
        let emptied: Vec<String> = self.groups.iter().filter(|g| empty(g)).map(|g| g.name.clone()).collect();
        self.groups.retain(|g| !empty(g));
        self.overlays.retain_mut(|o| {
            let had = o.layers.len();
            o.layers.retain(|l| !gone(l.track));
            !gone(o.host) && (had == 0 || !o.layers.is_empty())
        });
        self.collapsed.retain(|k| match k {
            GroupKeyOwned::User { name, .. } => !emptied.contains(name),
            GroupKeyOwned::Under { track } | GroupKeyOwned::MoreFields { track } => !gone(*track),
            GroupKeyOwned::Path { .. } | GroupKeyOwned::Unknown(_) => true,
        });
        dropped
    }

    /// The overlay a person made on lane `host`, if any; a [TrackId] names its merged lane.
    pub fn overlay_of(&self, host: impl Into<LaneTrack>) -> Option<&OverlayDefOwned> {
        let host = host.into();
        self.overlays.iter().find(|o| o.host_lane() == host)
    }

    /// Writes each clock of the layout by its key and, where a run defines it, the run that is meant and what the clock is.
    /// A host saves the layout only after this: in memory a clock goes by its name ([ClockNames]), which no file holds.
    pub fn save_clocks(&mut self, names: &ClockNames) {
        self.each_clock(|clock| match clock.run {
            None => names.saved(clock.key),
            Some(_) => clock,
        });
        let mut clocks = std::mem::take(&mut self.clocks);
        self.each_clock(|clock| {
            let has = clocks.iter().any(|c| (c.key, Some(c.run)) == (clock.key, clock.run));
            clocks.extend(names.to_keep(clock).filter(|_| !has));
            clock
        });
        self.clocks = clocks;
    }

    /// The other way: each clock saved with its run gets its name in this project. A host does this to a layout it read,
    /// before it shows it. A layout serves more than one project: a clock of a run that this one does not know is the clock
    /// here of the same key, rate and origin ([ClockNames::alike]). Where there is none, it matches no clock.
    pub fn load_clocks(&mut self, names: &ClockNames) {
        let clocks = std::mem::take(&mut self.clocks);
        let mut unknown = Vec::new();
        self.each_clock(|clock| {
            let shown = names.shown(clock);
            let kept = clocks.iter().find(|c| (c.key, Some(c.run)) == (shown.key, shown.run));
            let Some(kept) = kept else { return shown };
            if let Some(name) = names.alike(kept) {
                return name.into();
            }
            if !unknown.contains(kept) {
                unknown.push(*kept);
            }
            shown
        });
        self.clocks = unknown;
    }

    /// Puts what `to` makes of each clock the layout names in its place.
    fn each_clock(&mut self, mut to: impl FnMut(SavedClock) -> SavedClock) {
        if let Some(r) = &mut self.reference {
            let clock = to(SavedClock { key: r.key, run: r.run });
            (r.key, r.run) = (clock.key, clock.run);
        }
        for k in &mut self.collapsed {
            if let GroupKeyOwned::User { clock: Some(key), run, .. } = k {
                let clock = to(SavedClock { key: *key, run: *run });
                (*key, *run) = (clock.key, clock.run);
            }
        }
        self.collapsed.sort();
    }

    /// Whether `key` is folded. The graphs past a track's first ones ([GroupKey::MoreFields]) are until a person opens
    /// them.
    pub fn is_collapsed(&self, key: &GroupKeyOwned) -> bool {
        self.collapsed.contains(key) != starts_folded(key)
    }

    /// Folds or unfolds `key`; true when that changed anything.
    pub fn set_collapsed(&mut self, key: &GroupKeyOwned, collapsed: bool) -> bool {
        let at = self.collapsed.iter().position(|k| k == key);
        match (at, collapsed != starts_folded(key)) {
            (None, true) => {
                self.collapsed.push(key.clone());
                self.collapsed.sort();
                true
            }
            (Some(i), false) => {
                self.collapsed.remove(i);
                true
            }
            _ => false,
        }
    }
}

impl LayoutsOwned {
    /// The layout in use, if one has the active name.
    pub fn active(&self) -> Option<&LayoutOwned> {
        self.layouts.iter().find(|l| l.name == self.active)
    }

    /// The layout named `name`.
    pub fn get(&self, name: &str) -> Option<&LayoutOwned> {
        self.layouts.iter().find(|l| l.name == name)
    }

    /// Adds `layout`, or replaces the one with its name.
    pub fn put(&mut self, layout: LayoutOwned) {
        match self.layouts.iter_mut().find(|l| l.name == layout.name) {
            Some(old) => *old = layout,
            None => self.layouts.push(layout),
        }
    }
}
