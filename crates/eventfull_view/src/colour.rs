//! A lane's colour (TL-161): an entry of the theme's palette, or a colour a person picked.
//!
//! The palette holds [HUES] hues for every lane and [FAULT_HUES] warm and red hues that only lanes of
//! [ColourFamily::Faults] take. Each lane takes its own hue by its key: its producer's [ColourHint], else its track's
//! name. The key gives the same hue in every run and session, whatever the lanes' order; a family orders the pick, its
//! own hues first, and lanes of one group never share a hue while one is free ([lane_colours]). A lane of several
//! channels gives each channel its own hue; channels named as axes take the axis convention, x red, y green and z blue
//! ([Axis]). A person's choice in the layout ([LaneDef::colour](crate::LaneDef::colour)) wins over all of it. The theme
//! of the painters holds each entry in a light and a dark value.

use shrink_wrap::prelude::*;

use std::collections::BTreeMap;

use eventfull_core::{ColourFamily, ColourHint};
use eventfull_store::LaneTrack;

use crate::LayoutOwned;
use crate::lanes::{Entry, Lanes, TrackInfo, lane_order};

/// How many hues of the palette every lane may take.
pub const HUES: u8 = 12;

/// How many warm and red hues of the palette only lanes of [ColourFamily::Faults] take, after the [HUES].
pub const FAULT_HUES: u8 = 3;

/// How many entries the palette has: the [HUES], then the [FAULT_HUES].
pub const PALETTE: u8 = HUES + FAULT_HUES;

/// Each palette entry's name for people, in the palette's order.
pub const HUE_NAMES: [&str; PALETTE as usize] = [
    "blue",
    "orange",
    "green",
    "purple",
    "olive",
    "sky",
    "vermilion",
    "teal",
    "magenta",
    "violet",
    "brown",
    "slate",
    "fault red",
    "fault rose",
    "fault maroon",
];

/// The palette entry of [Axis::Z]: blue.
pub const BLUE: u8 = 0;
/// The palette entry of [Axis::Y]: green.
pub const GREEN: u8 = 2;
/// The palette entry of [Axis::X]: vermilion, a red apart from the fault hues and from green without full colour vision.
pub const VERMILION: u8 = 6;

/// Each family's order of the [HUES], in the order of [ColourFamily::ALL]: its own hues first. A key picks a place in
/// it; a lane whose hue a lane of its group took moves on in it. The faults' row is unused: they take the fault hues.
const ORDERS: [[u8; HUES as usize]; ColourFamily::ALL.len()] = [
    // motion: blue, sky, violet, teal
    [0, 5, 9, 7, 1, 2, 3, 4, 6, 8, 10, 11],
    // sensors: green, teal, olive, sky
    [2, 7, 4, 5, 0, 1, 3, 6, 8, 9, 10, 11],
    // commands: orange, vermilion, brown, magenta
    [1, 6, 10, 8, 0, 2, 3, 4, 5, 7, 9, 11],
    // states: purple, magenta, violet, blue
    [3, 8, 9, 0, 1, 2, 4, 5, 6, 7, 10, 11],
    // faults
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
    // neutral: slate, brown, olive, teal
    [11, 10, 4, 7, 0, 1, 2, 3, 5, 6, 8, 9],
];

/// How many lightness steps the channels of a lane in a custom colour take before they repeat.
pub const CUSTOM_STEPS: u8 = 4;

/// How far each further channel of a lane in a custom colour moves toward white or black, in percent.
pub const CUSTOM_STEP_PERCENT: u32 = 22;

/// The luma, 0 to 255, from which a custom colour counts as light: its further channels step toward black.
const LIGHT_FROM: u32 = 140;

/// A lane's colour: an entry of the palette, or a colour a person picked.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum LaneColour {
    /// Entry `index` of the palette, counted modulo [PALETTE]: one of the [HUES], then the [FAULT_HUES].
    Palette {
        /// The entry.
        index: u8,
    },
    /// A colour of its own, `0xRRGGBB` in sRGB, the same in the light and the dark theme.
    Custom {
        /// The colour, `0xRRGGBB`.
        rgb: u32,
    },
}

impl LaneColour {
    /// Entry `index` of the palette.
    pub const fn palette(index: u8) -> Self {
        Self::Palette { index: index % PALETTE }
    }

    /// The colour the view gives a producer's `hint` alone: the entry it asks for, else the place its key picks in its
    /// family's order, so a key keeps its hue everywhere; a fault's key picks a fault hue. [lane_colours] moves a lane
    /// whose hue another lane of its group took.
    ///
    /// # Panics
    ///
    /// Never: every family's order has [HUES] places.
    pub fn of_hint(hint: ColourHint) -> Self {
        match hint.hue {
            Some(h) => Self::palette(h),
            None => Self::palette(picks(hint).next().expect("a family has hues")),
        }
    }

    /// The colour of a lane: the person's `chosen` one, else the one of the producer's `hint`; none for neither. A
    /// choice of a newer version, unknown here, is passed over.
    pub fn of_lane(hint: Option<ColourHint>, chosen: Option<Self>) -> Option<Self> {
        chosen.filter(|c| !matches!(c, Self::Unknown(_))).or_else(|| hint.map(Self::of_hint))
    }

    /// The colour of channel `channel` of a lane in this colour: a palette entry `channel` steps on, wrapping in its
    /// part of the palette, so neighbouring channels differ in hue; a custom colour [CUSTOM_STEP_PERCENT] of the way to
    /// white per step, or to black for a light colour, wrapping after [CUSTOM_STEPS] steps. A colour of a newer version
    /// is every channel's.
    ///
    /// # Panics
    ///
    /// Never: each step is below its part's length, each mixed value between the value and 0 or 255.
    #[must_use]
    pub fn channel(self, channel: usize) -> Self {
        match self {
            Self::Palette { index } => {
                let (from, len) = part(index);
                let step = u8::try_from(channel % usize::from(len)).expect("less than the part's length");
                Self::Palette { index: from + (index % PALETTE - from + step) % len }
            }
            Self::Custom { rgb } => {
                let step = u32::try_from(channel % usize::from(CUSTOM_STEPS)).expect("less than CUSTOM_STEPS");
                let [_, r, g, b] = rgb.to_be_bytes();
                // the sRGB weights of luma, in eighths: a light colour steps darker, a dark one lighter
                let light = 2 * u32::from(r) + 5 * u32::from(g) + u32::from(b) > 8 * LIGHT_FROM;
                let to: u32 = if light { 0 } else { 255 };
                let share = step * CUSTOM_STEP_PERCENT;
                let mix = |v: u8| {
                    let v = u32::from(v);
                    let mixed = if to > v {
                        v + (to - v) * share / 100
                    } else {
                        v - (v - to) * share / 100
                    };
                    u8::try_from(mixed).expect("between the value and 0 or 255")
                };
                Self::rgb(mix(r), mix(g), mix(b))
            }
            Self::Unknown(_) => self,
        }
    }

    /// The colour of a state whose value has colour category `category` in a lane of this colour: the hue at
    /// `category`, the same for one value in every lane; a fault hue at `category` in a lane of a fault hue; in a
    /// custom colour, the channel `category` takes.
    #[must_use]
    pub fn value(self, category: u8) -> Self {
        match self {
            Self::Palette { index } => {
                let (from, len) = part(index);
                Self::Palette { index: from + category % len }
            }
            Self::Custom { .. } | Self::Unknown(_) => self.channel(usize::from(category)),
        }
    }

    /// The palette entry, `0..PALETTE`; none for any other colour.
    pub fn index(self) -> Option<usize> {
        match self {
            Self::Palette { index } => Some(usize::from(index % PALETTE)),
            Self::Custom { .. } | Self::Unknown(_) => None,
        }
    }

    /// A custom colour from its sRGB channels.
    pub fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self::Custom { rgb: u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b) }
    }

    /// A custom colour's sRGB channels; none for any other colour.
    pub fn custom_rgb(self) -> Option<[u8; 3]> {
        match self {
            Self::Custom { rgb } => {
                let [_, r, g, b] = rgb.to_be_bytes();
                Some([r, g, b])
            }
            Self::Palette { .. } | Self::Unknown(_) => None,
        }
    }

    /// Its name for people: "teal", "fault red", "custom #3a7bd5"; "unknown" for a colour of a newer version.
    pub fn name(self) -> String {
        match self {
            Self::Palette { index } => HUE_NAMES.get(usize::from(index % PALETTE)).copied().unwrap_or("unknown").to_owned(),
            Self::Custom { rgb } => format!("custom #{:06x}", rgb & 0x00ff_ffff),
            Self::Unknown(_) => "unknown".to_owned(),
        }
    }
}

/// The part of the palette entry `index` is in: its first entry and length; the [HUES], or the [FAULT_HUES].
fn part(index: impl Into<usize>) -> (u8, u8) {
    let index = index.into() % usize::from(PALETTE);
    if index < usize::from(HUES) { (0, HUES) } else { (HUES, FAULT_HUES) }
}

/// The palette entries `hint`'s key picks, in the order a lane takes them while the earlier ones are taken: from its
/// key's place in its family's order onward, or the fault hues from its key's.
fn picks(hint: ColourHint) -> impl Iterator<Item = u8> {
    let fault = matches!(hint.family, ColourFamily::Faults);
    let len = if fault { FAULT_HUES } else { HUES };
    let start = u8::try_from(hint.key % u32::from(len)).expect("less than the part's length");
    let order = *ORDERS.get(hint.family.index()).expect("ColourFamily::index is below ColourFamily::ALL's length");
    (0..len).map(move |s| {
        let at = (start + s) % len;
        if fault {
            HUES + at
        } else {
            *order.get(usize::from(at)).expect("a place below HUES")
        }
    })
}

/// An axis of the convention x red, y green, z blue, in the palette's accessible variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Axis {
    /// x, u, roll, r: [VERMILION].
    X,
    /// y, v, pitch, g: [GREEN].
    Y,
    /// z, w, yaw, b: [BLUE].
    Z,
}

/// The names of the axes, by triad in order of priority: where two triads name one axis, the earlier keeps it.
const AXIS_WORDS: [[&str; 3]; 4] = [["x", "y", "z"], ["u", "v", "w"], ["roll", "pitch", "yaw"], ["r", "g", "b"]];

/// How many triads of [AXIS_WORDS] also count as the last word of a longer name, `accel_x` or `phase.u`; r, g and b
/// count only alone.
const TRIADS_IN_NAMES: usize = 3;

impl Axis {
    /// Every axis, in the order of each triad of names.
    pub const ALL: [Self; 3] = [Self::X, Self::Y, Self::Z];

    /// Its palette entry.
    pub const fn hue(self) -> u8 {
        match self {
            Self::X => VERMILION,
            Self::Y => GREEN,
            Self::Z => BLUE,
        }
    }

    /// Its name: x, y or z.
    pub const fn name(self) -> &'static str {
        match self {
            Self::X => "x",
            Self::Y => "y",
            Self::Z => "z",
        }
    }

    /// Its colour.
    pub const fn colour(self) -> LaneColour {
        LaneColour::Palette { index: self.hue() }
    }
}

/// The triad and axis `name` names: the whole name, any case, or its last word after `_`, `.`, `-`, `/`, `:` or a
/// space for the first [TRIADS_IN_NAMES] triads.
fn axis_word(name: &str) -> Option<(usize, Axis)> {
    let last = name.rsplit(['_', '.', '-', '/', ':', ' ']).next().unwrap_or(name);
    AXIS_WORDS.iter().enumerate().find_map(|(triad, words)| {
        let whole = |w: &&str| name.eq_ignore_ascii_case(w) || (triad < TRIADS_IN_NAMES && last.eq_ignore_ascii_case(w));
        Some((triad, *Axis::ALL.get(words.iter().position(whole)?)?))
    })
}

/// The axis each of `names` names, for the channels of one lane or the lanes of one group.
///
/// A triad counts where at least two of its axes are named, so `battery_v` alone is no axis; an axis named twice keeps the first name of the
/// earlier triad, so a quaternion's `w`, `x`, `y`, `z` give `x`, `y` and `z` their axes and `w` none.
pub fn axes_of<S: AsRef<str>>(names: &[S]) -> Vec<Option<Axis>> {
    let mut out = Vec::new();
    axes_into(names, &mut out);
    out
}

/// [axes_of] into `out`, its room kept.
pub fn axes_into<S: AsRef<str>>(names: &[S], out: &mut Vec<Option<Axis>>) {
    out.clear();
    out.resize(names.len(), None);
    for triad in 0..AXIS_WORDS.len() {
        let named = |a: Axis| names.iter().any(|n| axis_word(n.as_ref()) == Some((triad, a)));
        if Axis::ALL.iter().filter(|a| named(**a)).count() < 2 {
            continue;
        }
        for (k, name) in names.iter().enumerate() {
            let Some((t, a)) = axis_word(name.as_ref()) else { continue };
            let free = !out.contains(&Some(a));
            if let (true, true, Some(slot @ None)) = (t == triad, free, out.get_mut(k)) {
                *slot = Some(a);
            }
        }
    }
}

/// A lane's colour as the view gives it: its colour, and whether its channels named as axes take the axis convention,
/// which a person's choice of colour turns off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LaneHue {
    /// The lane's colour: its first channel's, its marks'.
    pub colour: LaneColour,
    /// Channels named as axes take [Axis::colour].
    pub axes: bool,
}

impl LaneHue {
    /// The colour of channel `channel` of a lane whose channels name the axes `axes` ([axes_of]): an axis' colour where
    /// [Self::axes] holds, else the lane's colour that many channels on, past the hues the axes took.
    pub fn channel(self, channel: usize, axes: &[Option<Axis>]) -> LaneColour {
        if !self.axes || axes.iter().all(Option::is_none) {
            return self.colour.channel(channel);
        }
        if let Some(a) = axes.get(channel).copied().flatten() {
            return a.colour();
        }
        let used: Vec<LaneColour> = axes.iter().flatten().map(|a| a.colour()).collect();
        let before = axes.iter().take(channel).filter(|a| a.is_none()).count();
        let len = self.colour.index().map_or(usize::from(CUSTOM_STEPS), |i| usize::from(part(i).1));
        let rest: Vec<LaneColour> = (0..len).map(|s| self.colour.channel(s)).filter(|c| !used.contains(c)).collect();
        rest.get(before % rest.len().max(1)).copied().unwrap_or(self.colour)
    }
}

/// Every lane's colour (TL-161), by track: the layout's choice, else its producer's hint, else its track's name as a
/// key of [ColourFamily::Neutral].
///
/// Within a group of `lanes` (the lanes under one group header, a lane's layers with it, or a lane group's lanes
/// outside any header) no two lanes share a hue while one is free, and each channel of a lane counts. Chosen colours,
/// hinted entries and the lanes of a group named as axes ([axes_of], by their tracks' names) take theirs first, then
/// the other lanes in lane order (path, [TrackId](eventfull_core::TrackId), then a kept-apart project by the order it
/// was kept apart, never by its id's random bytes), each the first place from its key on in its family's order whose
/// hues are free for all its channels, else whose first hue is. The same tracks and layout give the same colours in
/// every run.
///
/// # Panics
///
/// Never: every family's order has [HUES] places.
pub fn lane_colours(tracks: &[TrackInfo], lanes: &Lanes, layout: &LayoutOwned) -> BTreeMap<LaneTrack, LaneHue> {
    let groups = groups_of(lanes);
    let axes = group_axes(tracks, &groups, layout);
    // palette entries taken, a bit each, by group
    let mut taken: BTreeMap<usize, u16> = BTreeMap::new();
    let mut out = BTreeMap::new();
    let mut keyed: Vec<(&TrackInfo, ColourHint)> = Vec::new();
    for t in tracks {
        let chosen = layout.lane(t.lane()).and_then(|d| d.colour);
        let hint = hint_of(t);
        let hue = match (LaneColour::of_lane(None, chosen), hint.hue, axes.get(&t.lane())) {
            (Some(c), _, _) => LaneHue { colour: c, axes: false },
            (None, Some(h), _) => LaneHue { colour: LaneColour::palette(h), axes: true },
            (None, None, Some(a)) => LaneHue { colour: a.colour(), axes: true },
            (None, None, None) => {
                keyed.push((t, hint));
                continue;
            }
        };
        if let (Some(g), LaneColour::Palette { index }) = (groups.get(&t.lane()), hue.colour) {
            *taken.entry(*g).or_default() |= run(index, t.channels);
        }
        out.insert(t.lane(), hue);
    }
    let apart = layout.apart();
    keyed.sort_by(|(a, _), (b, _)| lane_order(a, &apart).cmp(&lane_order(b, &apart)));
    for (t, hint) in keyed {
        let colour = match groups.get(&t.lane()) {
            Some(g) => {
                let mask = taken.entry(*g).or_default();
                let free = |bits: u16| *mask & bits == 0;
                let pick = picks(hint)
                    .find(|p| free(run(*p, t.channels)))
                    .or_else(|| picks(hint).find(|p| free(run(*p, 1))))
                    .or_else(|| picks(hint).next())
                    .expect("a family has hues");
                *mask |= run(pick, t.channels);
                LaneColour::palette(pick)
            }
            // a hidden track shows in no group: its key's hue
            None => LaneColour::of_hint(hint),
        };
        out.insert(t.lane(), LaneHue { colour, axes: true });
    }
    out
}

/// The colour hint a track's lane goes by: its producer's, else its name as a key of [ColourFamily::Neutral].
pub fn hint_of(track: &TrackInfo) -> ColourHint {
    track
        .hints
        .colour
        .unwrap_or_else(|| ColourHint::named(ColourFamily::Neutral, track.path.last().map_or("", String::as_str)))
}

/// The palette entries a lane of `channels` channels from entry `index` takes, a bit each.
fn run(index: u8, channels: usize) -> u16 {
    let first = LaneColour::palette(index);
    let len = channels.clamp(1, usize::from(PALETTE));
    (0..len).filter_map(|k| first.channel(k).index()).fold(0, |bits, i| bits | 1 << i)
}

/// The axis of each track of a group whose lanes' names name axes ([axes_of]), by path and [TrackId]: a track's name
/// is its hint's axis name where its key is one, else its path's last part. Tracks with a chosen colour or a hinted
/// entry, and hidden ones, take part in none.
fn group_axes(tracks: &[TrackInfo], groups: &BTreeMap<LaneTrack, usize>, layout: &LayoutOwned) -> BTreeMap<LaneTrack, Axis> {
    let mut by_group: BTreeMap<usize, Vec<&TrackInfo>> = BTreeMap::new();
    for t in tracks {
        let free = layout.lane(t.lane()).and_then(|d| d.colour).is_none() && hint_of(t).hue.is_none();
        if let (true, Some(g)) = (free, groups.get(&t.lane())) {
            by_group.entry(*g).or_default().push(t);
        }
    }
    let mut out = BTreeMap::new();
    for mut members in by_group.into_values() {
        members.sort_by(|a, b| a.path.cmp(&b.path).then(a.lane().cmp(&b.lane())));
        let names: Vec<&str> = members.iter().map(|t| axis_name(t)).collect();
        out.extend(members.iter().zip(axes_of(&names)).filter_map(|(t, a)| Some((t.lane(), a?))));
    }
    out
}

/// The name `track` takes part in the axis convention with: the axis name its hint's key is, else its path's last part.
fn axis_name(track: &TrackInfo) -> &str {
    let key = track.hints.colour.map(|h| h.key);
    let hinted = AXIS_WORDS.iter().flatten().find(|w| Some(ColourHint::key_of(w)) == key).copied();
    hinted.unwrap_or_else(|| track.path.last().map_or("", String::as_str))
}

/// The group of each track shown in `lanes`, numbered in lane order: the innermost group header above its lane, or its
/// lane group where it stands outside every header; a layer in its host's, a folded group's members in that group.
fn groups_of(lanes: &Lanes) -> BTreeMap<LaneTrack, usize> {
    let mut out = BTreeMap::new();
    let mut next = 0;
    for lane_group in &lanes.groups {
        let outside = next;
        next += 1;
        for list in [&lane_group.pinned, &lane_group.entries] {
            // the open headers: depth and number
            let mut open: Vec<(u8, usize)> = Vec::new();
            for e in list {
                match e {
                    Entry::Group { depth, collapsed, members, .. } => {
                        open.retain(|(d, _)| d < depth);
                        open.push((*depth, next));
                        if *collapsed {
                            out.extend(members.iter().map(|m| (*m, next)));
                        }
                        next += 1;
                    }
                    Entry::Track { track, depth, over, .. } => {
                        open.retain(|(d, _)| d < depth);
                        let g = open.last().map_or(outside, |(_, g)| *g);
                        out.insert(*track, g);
                        out.extend(over.iter().map(|l| (l.lane(), g)));
                    }
                    // a view lane's host colours what it draws
                    Entry::View { .. } => {}
                }
            }
        }
    }
    out
}
