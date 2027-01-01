//! Icon lanes (TL-162): a track's value drawn as small icons at regular times along the lane, like a video's
//! thumbnails.
//!
//! A lane set to [LaneForm::Icons] samples its track at multiples of a time step ([IconLane]): the step is the
//! shortest of 1, 2 and 5 times a power of ten ticks that leaves an icon's width of room between samples, so a pan
//! keeps every icon on its tick and only a zoom past a rung changes the step. At each sample the lane reads the
//! track's value as a series lane's cursor holds it: the last sample at or before it, up to the run's live edge; a
//! state track's state from its start to the next, within its run's stretch. The icon nearest the cursor shows the value at the cursor itself,
//! highlighted.
//!
//! An events track of no states draws an icon at each item's start instead (TL-203): a donation's coin at the
//! donation. Icons never overlap: an item that starts within an icon's side and gap of the icon before it takes no
//! icon of its own, and that icon counts it ([Icon::folded]). Each icon has the room up to the next one for a text
//! beside it ([Icon::room_px], [IconStyle::beside]); the icon at the cursor is the one whose item or square holds it.
//!
//! A lane set to [LaneForm::IconsAndData] draws both (TL-186): a row of icons, and after it across the lane its track
//! as its kind draws it, on one time axis with one cursor and one hover. The icon row takes its own size
//! ([LaneDef::icons_px](crate::LaneDef::icons_px)), the data row the rest of the lane's.
//!
//! An [IconRenderer] draws one value into a rect through an [IconPainter], the timeline's egui painter or a
//! recorder in a test. An app registers its renderers in [Decoders](crate::decode::Decoders) by track label or by
//! item type ([IconKey]), as it registers decoders; a track without one takes a default by what it holds
//! ([DefaultIcon]): an angle as a needle, x and y as a dot in a box, a pose as a dot with a heading tick, bits as
//! dots filled or empty, a state or an event as a swatch of its colour, any other value as a gauge.
//!
//! A renderer may read tracks besides the lane's own ([IconRenderer::inputs]): a robot's pose from its position and
//! its heading, two tracks. The host binds each input to a track of the lane's run and clock, by label or by type, and
//! each icon reads every input's held value at its own tick, each up to that track's live edge
//! ([IconValue::inputs]).
//!
//! A track whose convention says an orientation draws it as a turned model instead ([OrientationIcon], TL-389).
//!
//! ```
//! use std::sync::Arc;
//! use eventfull_view::decode::Decoders;
//! use eventfull_view::icons::{IconKey, IconPainter, IconRect, IconRenderer, IconStyle, IconTrack, IconValue, IconStroke};
//!
//! /// A drive mode's value as a letter.
//! struct ModeLetter;
//!
//! impl IconRenderer for ModeLetter {
//!     fn name(&self) -> &str {
//!         "mode letter"
//!     }
//!
//!     fn paint(&self, _track: &IconTrack, value: &IconValue<'_>, (rect, style): (IconRect, &IconStyle), p: &mut dyn IconPainter) {
//!         let letter = value.label.and_then(|l| l.get(..1)).unwrap_or("?");
//!         p.rect(rect.shrink(1.0), 2.0, Some(style.value), None);
//!         p.text(rect.centre(), (rect.height() * 0.7, rect.width()), letter, style.background);
//!     }
//! }
//!
//! let mut decoders = Decoders::default();
//! decoders.register_icons(IconKey::Label("drive.mode".to_owned()), Arc::new(ModeLetter));
//! let track = IconTrack::states("drive.mode");
//! assert_eq!(decoders.icon_renderer(&track).name(), "mode letter");
//! ```

mod axes;
mod defaults;
mod lane;
mod orientation;
mod paint;
mod through;

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use eventfull_core::TrackId;
use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use ww_tape::{Element, ItemsOwned, TrackDefOwned, TrackKindOwned};

use crate::decode::ItemType;
use crate::series::{LaneUnit, Wrap, radians_per};

pub use axes::{MODEL_EYE, paint_axes};
pub use defaults::{AngleIcon, DefaultIcon, FlagIcon, GaugeIcon, PointIcon, StateIcon};
pub use lane::{
    FieldNumbers, ICON_GAP_PX, ICON_MAX_PX, ICON_MIN_PX, ICON_ROOM_MAX_PX, ICONS_MAX, Icon, IconInputs, IconLane, IconLaneInput,
    IconStates, step_ticks,
};
pub use orientation::{FieldReads, OrientationIcon, OrientationPart, orientation_parts, paint_pose};
pub use paint::{IconPainter, IconPoint, IconRecorder, IconRect, IconShape, IconStroke, IconStyle, Rgba};

/// How a lane draws its track, saved per lane ([LaneDef::form](crate::LaneDef::form)).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum LaneForm {
    /// As its track's kind draws it: a series as lines and envelopes, events as glyphs or packet rows, states as
    /// bands.
    #[default]
    Auto,
    /// Icons of its value at regular times (TL-162), where its track is a series or a state track; an icon at each
    /// item of any other events track (TL-203); any other track draws as [Self::Auto] does.
    Icons,
    /// Both in one lane (TL-186): a row of icons, and under it the track as its kind draws it, on one time axis.
    /// Each row's size is the lane's setting ([LaneDef::icons_px](crate::LaneDef::icons_px)); any other track than a
    /// series or an events track draws as [Self::Auto] does.
    #[since = "w5.3"]
    IconsAndData,
}

impl LaneForm {
    /// Its name in a menu: "as its kind", "icons", "icons and data".
    pub fn name(self) -> &'static str {
        match self {
            Self::Auto | Self::Unknown(_) => "as its kind",
            Self::Icons => "icons",
            Self::IconsAndData => "icons and data",
        }
    }

    /// Whether it draws a row of icons, alone or over the data (TL-186).
    pub fn icons(self) -> bool {
        matches!(self, Self::Icons | Self::IconsAndData)
    }
}

/// What a track's icons are read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IconSource {
    /// A series: each sample's values, `channels` of `element` (a complex channel's parts in turn).
    Series {
        /// The element a value is stored as.
        element: Element,
        /// Values per sample.
        channels: usize,
    },
    /// A state events track: each state from its start to the next state's.
    #[default]
    States,
    /// An events track of no states (TL-203): each item an icon at its start, a span's or an instant's.
    Events,
}

/// What a renderer knows of the track whose icons it draws.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct IconTrack {
    /// The track, where the host knows it.
    pub id: Option<TrackId>,
    /// The track's label, `physics.heading`.
    pub label: String,
    /// What its values are read from.
    pub source: IconSource,
    /// Its channels' names, by channel, from the host's look of it; empty where it gives none.
    pub names: Vec<String>,
    /// Its values' unit, "rad", "m", or empty.
    pub unit: LaneUnit,
    /// The range of its values, low and high, as a series lane's axis holds it; none for a state track.
    pub range: Option<(f64, f64)>,
    /// The range its values wrap in, for angles.
    pub wrap: Option<Wrap>,
    /// The type of its items (a state's) or of its values (a series' unit type), for renderers keyed by type.
    pub item: Option<ItemType>,
    /// The tracks its renderer reads besides it, in the order of [IconRenderer::inputs], as the host bound them; an
    /// input the host found no track for has an empty label, and its icons no value.
    pub inputs: Vec<Self>,
}

impl IconTrack {
    /// A state track labelled `label`, nothing else known.
    pub fn states(label: &str) -> Self {
        Self { label: label.to_owned(), ..Self::default() }
    }

    /// An events track of no states labelled `label`, nothing else known (TL-203).
    pub fn events(label: &str) -> Self {
        Self {
            label: label.to_owned(),
            source: IconSource::Events,
            ..Self::default()
        }
    }

    /// A series track labelled `label` of `channels` values of `element` each, nothing else known.
    pub fn series(label: &str, element: Element, channels: usize) -> Self {
        Self {
            label: label.to_owned(),
            source: IconSource::Series { element, channels },
            ..Self::default()
        }
    }

    /// What renderers know of the track `def` defines before it is laid out: its label, a series' element and
    /// values per sample, and the type of its items or of a series' values.
    pub fn of_def(def: &TrackDefOwned) -> Self {
        let item = match &def.items {
            ItemsOwned::Numbers { unit: Some(t), .. } | ItemsOwned::ShrinkWrap(t) | ItemsOwned::WireWeaver { item: Some(t), .. } => {
                Some(ItemType::from(t))
            }
            _ => None,
        };
        let source = match (&def.kind, &def.items) {
            (TrackKindOwned::Series(s), ItemsOwned::Numbers { element, .. }) => element.element().map(|element| {
                let parts = if element.parts() == 2 { 2 } else { 1 };
                let channels = usize::try_from(s.channels.0).unwrap_or(usize::MAX).saturating_mul(parts);
                IconSource::Series { element, channels }
            }),
            (TrackKindOwned::Events(_), _) if def.repeat.state().is_none() => Some(IconSource::Events),
            _ => None,
        };
        Self {
            id: Some(eventfull_store::describe::track_def_id(def)),
            label: def.label.clone(),
            source: source.unwrap_or_default(),
            item,
            ..Self::default()
        }
    }

    /// Whether `key` names it: by itself, by its label, or by its items' type.
    pub fn is(&self, key: &IconKey) -> bool {
        match key {
            IconKey::Track(id) => self.id == Some(*id),
            IconKey::Label(l) => *l == self.label,
            IconKey::Type(t) => self.item.as_ref() == Some(t),
        }
    }

    /// Its channels named x and y, after their last `.`: a point's or a pose's, which its box spans (TL-162).
    pub fn xy(&self) -> Option<[usize; 2]> {
        let at = |n: &str| (0..self.names.len()).find(|c| self.channel_is(*c, &[n]));
        Some([at("x")?, at("y")?])
    }

    /// Whether the track `def` defines draws as icons: a series, or an events track, of states or not (TL-203),
    /// other than an edit track, which draws its clips. Not a grid: each of its time steps is many values over its
    /// fixed axes (TL-223), none an icon could show.
    pub fn drawable(def: &TrackDefOwned) -> bool {
        match def.kind {
            TrackKindOwned::Series(ref s) => s.axes.is_empty(),
            TrackKindOwned::Events(_) => !crate::clips::is_clip_track(def),
            _ => false,
        }
    }

    /// Values per sample of a series; 0 for an events track.
    pub fn channels(&self) -> usize {
        match self.source {
            IconSource::Series { channels, .. } => channels,
            IconSource::States | IconSource::Events => 0,
        }
    }

    /// Whether its values are bits.
    pub fn bits(&self) -> bool {
        matches!(self.source, IconSource::Series { element, .. } if element.scalar() == Element::Bool)
    }

    /// Radians in one unit of its values where they are angles: by the unit, as exact_units names it ("rad", "°",
    /// "deg", "rev"), else by the range they wrap in. None for values that are no angle.
    pub fn radians_per(&self) -> Option<f64> {
        radians_per(self.unit.symbol()).or(match self.wrap {
            Some(Wrap::PlusMinusPi | Wrap::ZeroToTwoPi) => Some(1.0),
            Some(Wrap::PlusMinus180Deg | Wrap::ZeroTo360Deg) => Some(core::f64::consts::PI / 180.0),
            None => None,
        })
    }

    /// Whether channel `c`'s name, after its last `.`, is one of `names`, ASCII case ignored.
    pub fn channel_is(&self, c: usize, names: &[&str]) -> bool {
        let Some(name) = self.names.get(c) else { return false };
        let last = name.rsplit('.').next().unwrap_or(name);
        names.iter().any(|n| n.eq_ignore_ascii_case(last))
    }
}

/// One value an icon shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IconValue<'a> {
    /// The tick it is read at: its sample's, or the cursor's for the icon at the cursor.
    pub tick: Tick,
    /// The tick of the sample or state it holds, at or before [Self::tick].
    pub held: Tick,
    /// A series' values, by channel, in the unit. For a state or an event the numbers of the fields its renderer reads
    /// ([IconRenderer::fields]), not a number where the item holds none.
    pub values: &'a [f64],
    /// The series' next sample and how far the tick is towards it, 0 to 1: at the cursor alone, between two samples of a
    /// lane that draws the way between them ([IconLaneInput::smooth]).
    pub next: Option<(&'a [f64], f64)>,
    /// A state's or an event's shortest label, from its decoder; none for a series.
    pub label: Option<&'a str>,
    /// A state's or an event's colour category, from its decoder or its bytes; none for a series.
    pub category: Option<u8>,
    /// A state's or an event's payload; empty for a series.
    pub payload: &'a [u8],
    /// The values of the renderer's other tracks at the same tick ([IconRenderer::inputs]).
    pub inputs: IconInputs<'a>,
}

/// Draws one value of a track as an icon: an app's own, or a default ([DefaultIcon]).
///
/// Called on the UI thread for each icon in view, often: it draws into the painter given and keeps no state.
pub trait IconRenderer: Send + Sync {
    /// Its name in a lane's menu and tooltips: "angle", "point".
    fn name(&self) -> &str;

    /// The tracks it reads besides the lane's own, by label or type: a pose's heading beside its position. The lane
    /// reads each at every icon's tick; [IconValue::inputs] gives them in this order. None by default.
    fn inputs(&self) -> &[IconKey] {
        &[]
    }

    /// The fields it reads of an events track's items, by path (`imu.q.w`): of input `input`, or of the lane's own track. The
    /// lane gives their numbers as [IconValue::values]. None by default.
    fn fields(&self, input: Option<usize>) -> &[String] {
        let _ = input;
        &[]
    }

    /// What a person is told of `value` beside its icon, where something is wrong with it: "length 0.71, not a rotation".
    fn note(&self, track: &IconTrack, value: &IconValue<'_>) -> Option<String> {
        let _ = (track, value);
        None
    }

    /// Draws `value` of `track` into `rect` through `painter`, in `style`'s colours: the lane's colour, the value's
    /// and the theme's.
    fn paint(&self, track: &IconTrack, value: &IconValue<'_>, place: (IconRect, &IconStyle), painter: &mut dyn IconPainter);
}

/// What a renderer is registered for.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IconKey {
    /// This very track; it wins over a label.
    Track(TrackId),
    /// The track labelled so, `physics.heading`; a label wins over a type.
    Label(String),
    /// Tracks whose items, or a series' values, are of this type.
    Type(ItemType),
}

/// The renderers an app registered, by track label and by type ([IconKey]), and the defaults.
#[derive(Clone)]
pub struct IconRenderers {
    by_track: BTreeMap<TrackId, Arc<dyn IconRenderer>>,
    by_label: BTreeMap<String, Arc<dyn IconRenderer>>,
    by_type: BTreeMap<ItemType, Arc<dyn IconRenderer>>,
    /// The default of each [DefaultIcon], in its order.
    defaults: [Arc<dyn IconRenderer>; DefaultIcon::ALL.len()],
}

impl Default for IconRenderers {
    fn default() -> Self {
        Self {
            by_track: BTreeMap::new(),
            by_label: BTreeMap::new(),
            by_type: BTreeMap::new(),
            defaults: DefaultIcon::ALL.map(DefaultIcon::renderer),
        }
    }
}

impl fmt::Debug for IconRenderers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IconRenderers")
            .field("tracks", &self.by_track.iter().map(|(k, r)| (k, r.name())).collect::<Vec<_>>())
            .field("labels", &self.by_label.iter().map(|(k, r)| (k, r.name())).collect::<Vec<_>>())
            .field("types", &self.by_type.iter().map(|(k, r)| (k, r.name())).collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl IconRenderers {
    /// Draws the icons of the tracks `key` names by `renderer`, in place of any renderer it had.
    pub fn register(&mut self, key: IconKey, renderer: Arc<dyn IconRenderer>) {
        match key {
            IconKey::Track(id) => self.by_track.insert(id, renderer),
            IconKey::Label(label) => self.by_label.insert(label, renderer),
            IconKey::Type(ty) => self.by_type.insert(ty, renderer),
        };
    }

    /// The renderer registered for `track`: for itself, else for its label, else for its type.
    pub(crate) fn registered(&self, track: &IconTrack) -> Option<&Arc<dyn IconRenderer>> {
        let typed = || track.item.as_ref().and_then(|t| self.by_type.get(t));
        let own = track.id.and_then(|id| self.by_track.get(&id));
        own.or_else(|| self.by_label.get(track.label.as_str())).or_else(typed)
    }

    /// Whether an icon says something of `track`'s values: a renderer is registered for it, or its default reads what
    /// they are. A plain number has only the gauge, whose needle hardly moves over the range of the number's type, so a
    /// lane of such icons looks empty.
    pub fn fit(&self, track: &IconTrack) -> bool {
        self.registered(track).is_some() || DefaultIcon::of(track) != DefaultIcon::Gauge
    }

    /// The renderer of `track`: registered for its label, else for its type, else its default ([DefaultIcon::of]).
    ///
    /// # Panics
    ///
    /// Never: [DefaultIcon::index] is below the count of defaults.
    pub fn for_track(&self, track: &IconTrack) -> &Arc<dyn IconRenderer> {
        self.registered(track)
            .unwrap_or_else(|| self.defaults.get(DefaultIcon::of(track).index()).expect("a default for each DefaultIcon"))
    }
}
