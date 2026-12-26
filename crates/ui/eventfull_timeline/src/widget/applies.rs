//! Which settings of a lane's menu apply to which lanes (TL-298): one table, [Setting::why_never], that every setting of
//! the menu asks. One a lane's kind can never use shows as a name with its reason, one its state rules out disabled.

use std::collections::BTreeMap;

use eventfull_store::{LaneTrack, TrackFacts, TrackShape};
use eventfull_view::icons::LaneForm;

use super::pictures::Pictures;

/// Why a lane whose values no icon fits draws them as its kind does.
pub(super) const NO_ICON_WHY: &str = "Its values are plain numbers: no icon says anything of them, so the lane draws them as lines.";

/// What a track's lane draws, as its menu's settings tell lanes apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LaneKind {
    /// Items as marks, spans or packets.
    Events,
    /// A state track: a band from each state to the next (TL-46).
    States,
    /// Samples as lines and envelopes.
    Series,
    /// A number in the items of an events track, as a line and envelopes (TRK-9).
    Graph,
    /// A grid track's heat map, such as a spectrogram (TL-223).
    HeatMap,
    /// An edit track's clips (TL-163).
    Clips,
    /// Frames the host hands (TL-38).
    Pictures,
}

impl LaneKind {
    /// The kind of the lane of the track of `facts`, whose items, where it is an events track, draw as `items`.
    pub(crate) fn of(facts: &TrackFacts, items: Self) -> Self {
        match facts.kind {
            TrackShape::Series { .. } => Self::Series,
            TrackShape::Grid { .. } => Self::HeatMap,
            TrackShape::Events { .. } => items,
        }
    }

    /// The kind of `track`'s lane as shown: pictures where the host hands them, else as `kinds` holds it; None before
    /// its first layout.
    pub(crate) fn shown(track: LaneTrack, kinds: &BTreeMap<LaneTrack, Self>, pictures: &Pictures) -> Option<Self> {
        if pictures.has(track) {
            return Some(Self::Pictures);
        }
        kinds.get(&track).copied()
    }

    /// Whether the lane can draw icons (TL-162), as its track says (`IconTrack::drawable`).
    pub(crate) fn iconable(self) -> bool {
        Setting::DrawAs.why_never(self).is_none()
    }

    /// What a person calls a lane of the kind, with its article.
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Events => "an events lane",
            Self::States => "a state lane",
            Self::Series => "a series lane",
            Self::Graph => "a graph of a number",
            Self::HeatMap => "a heat map",
            Self::Clips => "an edit track",
            Self::Pictures => "a picture lane",
        }
    }
}

/// A setting of a lane's menu that only some lanes have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Setting {
    /// Whether a ripple moves its clips (TL-165).
    SyncLock,
    /// As its kind, as icons, or as both (TL-162).
    DrawAs,
    /// The sizes of its icon row and data row (TL-186).
    IconRows,
    /// Its items, a graph of each number in them, or both (TRK-9).
    ShownAs,
    /// Its rows of overlapping items (TL-199).
    Fold,
    /// Where its items show (TL-142).
    ItemTime,
    /// How it ranges its value axis (TL-308).
    ValueRange,
    /// The significant digits of its values (TL-45).
    Digits,
    /// Where those are counted (TL-45).
    DigitsFrom,
    /// How wide its numbers are (TL-157).
    NumberWidth,
    /// What it writes between two samples (TRK-2).
    Readout,
    /// How it draws several channels (TL-292).
    Channels,
    /// Its colour (TL-161), or its colour map where it is a heat map (TL-258).
    Colour,
    /// Which levels its colours cover (TL-294).
    Levels,
    /// Which way its fixed axis runs (TL-270).
    FixedAxis,
}

impl Setting {
    /// The settings of Look in the menu, top to bottom.
    pub(super) const LOOK: [Self; 10] = [
        Self::ShownAs,
        Self::DrawAs,
        Self::IconRows,
        Self::Channels,
        Self::Fold,
        Self::ItemTime,
        Self::ValueRange,
        Self::Colour,
        Self::Levels,
        Self::FixedAxis,
    ];

    /// The settings of Numbers in the menu, top to bottom.
    pub(super) const NUMBERS: [Self; 4] = [Self::Digits, Self::DigitsFrom, Self::NumberWidth, Self::Readout];

    /// What the menu calls it.
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::SyncLock => "Sync lock",
            Self::ShownAs => "Numbers as",
            Self::DrawAs => "Draw as",
            Self::IconRows => "Row sizes",
            Self::Fold => "Rows",
            Self::ItemTime => "Placed at",
            Self::ValueRange => "Value range",
            Self::Digits => "Digits",
            Self::DigitsFrom => "Count over",
            Self::NumberWidth => "Width",
            Self::Readout => "At cursor",
            Self::Channels => "Channels",
            Self::Colour => "Colour",
            Self::Levels => "Levels",
            Self::FixedAxis => "Low end",
        }
    }

    /// Why no lane of `kind` can use it; None where one can.
    pub(super) fn why_never(self, kind: LaneKind) -> Option<&'static str> {
        use LaneKind::{Clips, Events, Graph, HeatMap, Pictures, Series, States};
        let why = match (self, kind) {
            (Self::SyncLock | Self::Colour, Clips)
            | (Self::DrawAs | Self::IconRows, Events | States | Series)
            | (Self::Digits | Self::Colour, Events | States | Series | Graph)
            | (Self::ShownAs, Events | States | Graph)
            | (Self::Fold | Self::ItemTime, Events)
            | (Self::ValueRange | Self::DigitsFrom | Self::NumberWidth | Self::Readout, Series | Graph)
            | (Self::Channels, Series)
            | (Self::Colour | Self::Levels | Self::FixedAxis, HeatMap) => return None,

            (Self::SyncLock, _) => "Only an edit track has clips a ripple could move.",

            (Self::ShownAs, _) => "Only an events track has items whose numbers draw as graphs.",

            (Self::DrawAs | Self::IconRows, Graph) => NO_ICON_WHY,
            (Self::DrawAs | Self::IconRows, HeatMap) => "A heat map has a column of levels at each time, not one value an icon could show.",
            (Self::DrawAs | Self::IconRows, Clips) => "An edit track draws its clips, not icons.",
            (Self::DrawAs | Self::IconRows, Pictures) => "A picture lane draws its frames, not icons.",

            (Self::Fold, States) => "A state lane shows one state at a time: nothing overlaps.",
            (Self::Fold, Graph) => "A graph is one line: nothing overlaps.",
            (Self::Fold, Series) => "Only events overlap: a series lane has no rows of items.",
            (Self::Fold, HeatMap) => "Only events overlap: a heat map has no rows of items.",
            (Self::Fold, Clips) => "An edit track draws its clips in one row.",
            (Self::Fold, Pictures) => "A picture lane draws its frames in one row.",

            (Self::ItemTime, States) => "A state shows from its start to the next state's.",
            (Self::ItemTime, Graph) => "A graph draws each number at its item's start.",
            (Self::ItemTime, Series) => "A series lane draws samples at their ticks.",
            (Self::ItemTime, HeatMap) => "A heat map draws its columns at their ticks.",
            (Self::ItemTime, Clips) => "A clip shows where it stands on the timeline.",
            (Self::ItemTime, Pictures) => "A picture lane draws each frame when it is shown.",

            (Self::ValueRange, Events) => "An events lane has no value axis.",
            (Self::ValueRange, States) => "A state lane has no value axis.",
            (Self::ValueRange, HeatMap) => "A heat map has no value axis: its levels are colours.",
            (Self::ValueRange, Clips) => "An edit track has no value axis.",
            (Self::ValueRange, Pictures) => "A picture lane has no value axis.",

            (Self::Digits | Self::DigitsFrom | Self::NumberWidth, HeatMap) => "A heat map counts its levels' digits over their range.",
            (Self::Digits | Self::DigitsFrom | Self::NumberWidth, Clips) => "An edit track writes no values.",
            (Self::Digits | Self::DigitsFrom | Self::NumberWidth, Pictures) => "A picture lane writes no values.",
            (Self::DigitsFrom, Events | States) => "Its decoder counts a float's digits at the float itself.",
            (Self::NumberWidth, Events | States) => "Its decoder writes its labels as wide as they need.",

            (Self::Readout, Events) => "An events lane has no value between its items.",
            (Self::Readout, States) => "A state holds until the next one: nothing lies between.",
            (Self::Readout, HeatMap) => "A heat map reads the level under the pointer, not at the cursor.",
            (Self::Readout, Clips) => "An edit track has clips, not samples.",
            (Self::Readout, Pictures) => "A picture lane has frames, not samples.",

            (Self::Channels, HeatMap) => "A heat map draws its channels as cells.",
            (Self::Channels, Graph) => "A graph draws one number.",
            (Self::Channels, Events | States | Clips | Pictures) => "Only a series lane has channels.",

            (Self::Colour, Pictures) => "A picture lane draws its frames in their own colours.",
            (Self::Levels, _) => "Only a heat map, such as a spectrogram, draws levels.",
            (Self::FixedAxis, _) => "Only a heat map, such as a spectrogram, has a fixed axis beside time.",
        };
        Some(why)
    }

    /// Why it does nothing on a lane drawn as icons alone; None where it does, or the lane draws its data.
    pub(super) fn off_as_icons(self, form: LaneForm) -> Option<&'static str> {
        let data = matches!(
            self,
            Self::ShownAs
                | Self::Fold
                | Self::ItemTime
                | Self::ValueRange
                | Self::Digits
                | Self::DigitsFrom
                | Self::NumberWidth
                | Self::Readout
                | Self::Channels
        );
        (data && form == LaneForm::Icons).then_some("The lane draws icons alone: another choice in Draw as shows its data.")
    }
}
