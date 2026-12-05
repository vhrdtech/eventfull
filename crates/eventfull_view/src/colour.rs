//! A lane's colour (TL-161): a shade of a colour family, or a colour a person picked.
//!
//! A producer hints a family and a channel key ([ColourHint]); the view maps the key to one of the family's
//! [SHADES], the same shade for the same key in every run and session, whatever the lanes' order. A person's choice in
//! the layout ([LaneDef::colour](crate::LaneDef::colour)) wins over the hint; a lane with neither keeps the theme's
//! category palette. A lane of several channels takes consecutive shades of its family from its own; in a custom
//! colour, steps of lightness. The theme of the painters holds each family's shades in a light and a dark value.

use shrink_wrap::prelude::*;

use std::collections::BTreeMap;

use eventfull_core::{ColourFamily, ColourHint, TrackId};

use crate::LayoutOwned;
use crate::lanes::{Entry, Lanes, TrackInfo};

/// How many shades each colour family has.
pub const SHADES: u8 = 4;

/// How far each further channel of a lane in a custom colour moves toward white or black, in percent.
pub const CUSTOM_STEP_PERCENT: u32 = 22;

/// The luma, 0 to 255, from which a custom colour counts as light: its further channels step toward black.
const LIGHT_FROM: u32 = 140;

/// A lane's colour: a family's shade, or a colour a person picked.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum LaneColour {
    /// Shade `shade` of `family`, counted modulo [SHADES]: 0 stands out most against the lane's background.
    Shade {
        /// The family.
        family: ColourFamily,
        /// The shade in it.
        shade: u8,
    },
    /// A colour of its own, `0xRRGGBB` in sRGB, the same in the light and the dark theme.
    Custom {
        /// The colour, `0xRRGGBB`.
        rgb: u32,
    },
}

impl LaneColour {
    /// The shade the view gives a producer's `hint` alone: the shade it asks for, else its key modulo [SHADES], so a
    /// key keeps its shade everywhere. [lane_colours] moves a key's shade that another lane of its group took.
    ///
    /// # Panics
    ///
    /// Never: a key modulo [SHADES] fits a `u8`.
    pub fn of_hint(hint: ColourHint) -> Self {
        let shade = match hint.shade {
            Some(s) => s % SHADES,
            None => u8::try_from(hint.key % u32::from(SHADES)).expect("less than SHADES"),
        };
        Self::Shade { family: hint.family, shade }
    }

    /// The colour of a lane: the person's `chosen` one, else the one of the producer's `hint`; none for neither, where
    /// the lane keeps the theme's category palette. A choice of a newer version, unknown here, is passed over.
    pub fn of_lane(hint: Option<ColourHint>, chosen: Option<Self>) -> Option<Self> {
        chosen.filter(|c| !matches!(c, Self::Unknown(_))).or_else(|| hint.map(Self::of_hint))
    }

    /// The colour of channel `channel` of a lane in this colour: a shade `channel` steps on in its family, wrapping
    /// after the last; a custom colour [CUSTOM_STEP_PERCENT] of the way to white per step, or to black for a light
    /// colour, so the channels stay apart; wrapping after [SHADES] steps as a family does. A colour of a newer version
    /// is every channel's.
    ///
    /// # Panics
    ///
    /// Never: a channel modulo [SHADES] fits a `u8`.
    #[must_use]
    pub fn channel(self, channel: usize) -> Self {
        let step = u8::try_from(channel % usize::from(SHADES)).expect("less than SHADES");
        match self {
            Self::Shade { family, shade } => Self::Shade { family, shade: (shade % SHADES + step) % SHADES },
            Self::Custom { rgb } => {
                let [_, r, g, b] = rgb.to_be_bytes();
                // the sRGB weights of luma, in eighths: a light colour steps darker, a dark one lighter
                let light = 2 * u32::from(r) + 5 * u32::from(g) + u32::from(b) > 8 * LIGHT_FROM;
                let to: u32 = if light { 0 } else { 255 };
                let share = u32::from(step) * CUSTOM_STEP_PERCENT;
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

    /// The colour of a state whose value has colour category `category` in a lane of this colour: the family's shade
    /// at `category` modulo [SHADES], the same for one value in every lane of the family; in a custom colour, the
    /// channel `category` modulo [SHADES] takes.
    #[must_use]
    pub fn value(self, category: u8) -> Self {
        match self {
            Self::Shade { family, .. } => Self::Shade { family, shade: category % SHADES },
            Self::Custom { .. } | Self::Unknown(_) => self.channel(usize::from(category % SHADES)),
        }
    }

    /// The shade's place in its family, `0..SHADES`; none for any other colour.
    pub fn shade(self) -> Option<usize> {
        match self {
            Self::Shade { shade, .. } => Some(usize::from(shade % SHADES)),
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
            Self::Shade { .. } | Self::Unknown(_) => None,
        }
    }

    /// Its name for people: "sensors 2", "custom #3a7bd5"; "unknown" for a colour of a newer version.
    pub fn name(self) -> String {
        match self {
            Self::Shade { family, shade } => format!("{} {}", family.name(), shade % SHADES + 1),
            Self::Custom { rgb } => format!("custom #{:06x}", rgb & 0x00ff_ffff),
            Self::Unknown(_) => "unknown".to_owned(),
        }
    }
}

/// Every lane's colour (TL-161), by track: the layout's choice, else its producer's hint; tracks with neither are left
/// out and keep the theme's category palette.
///
/// A hint without a shade of its own takes its key's shade, unless a lane of its group in `lanes` (the lanes under one
/// group header, a lane's layers with it, or a lane group's lanes outside any header) has it in the same family. Chosen
/// colours and hinted shades take theirs first, then the other lanes by path and [TrackId]. A lane whose shade is taken
/// moves to the next free one, so `front_left` and `front_right` never share a shade in a group while one is free. The
/// same tracks and layout give the same colours in every run.
pub fn lane_colours(tracks: &[TrackInfo], lanes: &Lanes, layout: &LayoutOwned) -> BTreeMap<TrackId, LaneColour> {
    let groups = groups_of(lanes);
    // shades taken, a bit each, by group and family
    let mut taken: BTreeMap<(Option<usize>, usize), u8> = BTreeMap::new();
    let mut out = BTreeMap::new();
    let mut keyed: Vec<(&TrackInfo, ColourHint)> = Vec::new();
    for t in tracks {
        let chosen = layout.lane(t.id).and_then(|d| d.colour);
        let colour = match (LaneColour::of_lane(None, chosen), t.hints.colour) {
            (Some(c), _) => c,
            (None, Some(hint)) if hint.shade.is_none() => {
                keyed.push((t, hint));
                continue;
            }
            (None, Some(hint)) => LaneColour::of_hint(hint),
            (None, None) => continue,
        };
        if let LaneColour::Shade { family, shade } = colour {
            *taken.entry((groups.get(&t.id).copied(), family.index())).or_default() |= 1 << (shade % SHADES);
        }
        out.insert(t.id, colour);
    }
    keyed.sort_by(|(a, _), (b, _)| a.path.cmp(&b.path).then(a.id.cmp(&b.id)));
    for (t, hint) in keyed {
        let own = LaneColour::of_hint(hint);
        let colour = match (groups.get(&t.id), own) {
            (Some(g), LaneColour::Shade { family, shade }) => {
                let mask = taken.entry((Some(*g), family.index())).or_default();
                let free = (0..SHADES).map(|step| (shade + step) % SHADES).find(|s| *mask & (1 << s) == 0);
                let shade = free.unwrap_or(shade);
                *mask |= 1 << shade;
                LaneColour::Shade { family, shade }
            }
            // a hidden track shows in no group: its key's shade
            _ => own,
        };
        out.insert(t.id, colour);
    }
    out
}

/// The group of each track shown in `lanes`, numbered in lane order: the innermost group header above its lane, or its
/// lane group where it stands outside every header; a layer in its host's, a folded group's members in that group.
fn groups_of(lanes: &Lanes) -> BTreeMap<TrackId, usize> {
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
                        out.extend(over.iter().map(|l| (l.track, g)));
                    }
                }
            }
        }
    }
    out
}
