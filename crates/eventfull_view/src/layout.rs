//! The saved layout (API-2): lanes by track identity, groups, the reference clock and the zoom, as wire_weaver types.

use shrink_wrap::prelude::*;

use eventfull_core::TrackId;
use eventfull_time::{ClockKey, Tick};

use crate::events::{CountScale, GroupGlyph};
use crate::overlay::OverlaySettings;
use crate::ruler::RulerStyle;
use crate::series::{Channels, RangeRule, ValueScale};

/// Group nesting depth of a new layout: path prefixes deeper than this do not make groups.
pub const DEPTH_DEFAULT: u8 = 4;

/// One view's layout: what lanes show in which order, how they group, and where the view looks.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct Layout<'i> {
    /// The name a person picks it by among [Layouts].
    pub name: &'i str,
    /// The clock the view's axis counts; none picks the first track's.
    pub reference: Option<ClockKey>,
    /// The visible window on the reference clock, as the view held it; none leaves the view where it is.
    pub window: Option<SavedWindow>,
    /// Lanes a person has placed or changed, in display order; tracks not listed follow in identity order.
    pub lanes: RefVec<'i, LaneDef>,
    /// Groups a person made, in order; a track sits in the first that names it.
    pub groups: RefVec<'i, GroupDef<'i>>,
    /// Groups shown folded, user groups and default ones alike.
    pub collapsed: RefVec<'i, GroupKey<'i>>,
    /// Levels of default groups made from the path prefix; 0 makes none.
    pub depth_max: u8,
    /// The time ruler's style (S2).
    pub ruler_style: RulerStyle,
    /// The debug overlay over the lanes, off by default (TL-68).
    pub overlay: OverlaySettings,
}

/// A view's window exactly: its anchor tick and the f64 seconds from it, so zoom below one tick survives a save.
/// On the wire, a window whose values are not finite or whose span is not above zero does not decode.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq), validate = SavedWindow::validate)]
pub struct SavedWindow {
    /// The tick of the reference clock the offsets count from.
    pub anchor: Tick,
    /// Seconds from the anchor to the window's start.
    pub start_s: f64,
    /// The visible span in seconds.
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

/// One lane's settings, by the identity of its track.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct LaneDef {
    /// The track the lane shows.
    pub track: TrackId,
    /// Size across the time axis in points; none is the widget's default.
    pub across_px: Option<u16>,
    /// Left out of the lanes and listed among the hidden.
    pub hidden: bool,
    /// Kept at the start of its lane group, out of any group.
    pub pinned: bool,
    /// A series lane's channels: overlaid or a lane each (S5).
    pub channels: Channels,
    /// An event lane's groups: histogram, block or hatched (OQ1).
    pub glyph: GroupGlyph,
    /// How a growing series track's value range follows its samples.
    pub range: RangeRule,
    /// The count an event lane's group draws at full height (S31).
    pub scale: CountScale,
    /// How a series lane spaces its values: linear or log (TL-45).
    pub values: ValueScale,
}

/// A group a person made: a name and its members.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct GroupDef<'i> {
    /// The name it shows and is keyed by.
    pub name: &'i str,
    /// The tracks in it, in the order made.
    pub members: RefVec<'i, TrackId>,
}

/// Which group: a default one by its path prefix, or one a person made by its name.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq, Eq), derive_owned(PartialOrd, Ord, Hash), ww_repr = u4)]
pub enum GroupKey<'i> {
    /// The readable path segments every member's path starts with.
    Path {
        /// The segments, outermost first.
        segments: RefVec<'i, &'i str>,
    },
    /// A group a person made.
    User {
        /// Its name.
        name: &'i str,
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
    /// A lane with no settings changed.
    pub fn new(track: TrackId) -> Self {
        Self {
            track,
            across_px: None,
            hidden: false,
            pinned: false,
            channels: Channels::Auto,
            glyph: GroupGlyph::Histogram,
            range: RangeRule::Widen,
            values: ValueScale::Linear,
            scale: CountScale::To1M,
        }
    }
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
            depth_max: DEPTH_DEFAULT,
            ruler_style: RulerStyle::Instrument,
            overlay: OverlaySettings::default(),
        }
    }

    /// The settings of `track`'s lane, if any were saved.
    pub fn lane(&self, track: TrackId) -> Option<&LaneDef> {
        self.lanes.iter().find(|l| l.track == track)
    }

    /// The settings of `track`'s lane, added at the end of the order when missing.
    ///
    /// # Panics
    ///
    /// Only on a broken invariant of this crate: the index was found or just pushed.
    pub fn lane_mut(&mut self, track: TrackId) -> &mut LaneDef {
        let i = if let Some(i) = self.lanes.iter().position(|l| l.track == track) {
            i
        } else {
            self.lanes.push(LaneDef::new(track));
            self.lanes.len() - 1
        };
        self.lanes.get_mut(i).expect("the index was found or just pushed")
    }

    /// Whether `key` is folded.
    pub fn is_collapsed(&self, key: &GroupKeyOwned) -> bool {
        self.collapsed.contains(key)
    }

    /// Folds or unfolds `key`; true when that changed anything.
    pub fn set_collapsed(&mut self, key: &GroupKeyOwned, collapsed: bool) -> bool {
        let at = self.collapsed.iter().position(|k| k == key);
        match (at, collapsed) {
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
