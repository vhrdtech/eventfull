//! What a request, a plan and a status must be, checked on both sides.

use std::collections::BTreeSet;
use std::fmt;

use eventfull_table_api::{SENTENCE_MAX, is_text};
use ww_tape::{
    ClockDefOwned, ClockNum, Dimension, ElementDesc, ItemsOwned, TrackDefOwned, TrackId, TrackKindOwned, TrackRepeat, TypeRefOwned,
};

use crate::{
    CLOCKS_MAX, GivesOwned, InputPortOwned, Lost, NOTES_MAX, OPEN_OPTIONS_MAX, OPENED_BYTES_MAX, OpenOptionsOwned, OpenedOwned,
    OpenedPartOwned, PipelineErrorOwned, PipelineInfoOwned, PlanOwned, PlannedOwned, RequestOwned, SamplesTakenOwned, StatusOwned,
    TRACKS_IN_MAX, TRACKS_OUT_MAX, TakesOwned,
};

/// A part of a message, as a [Breach] names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum What {
    /// The tracks.
    Track,
    /// The values of the settings groups.
    Setting,
    /// The switches of the outputs.
    Switch,
    /// The notes.
    Note,
    /// The positions of a status.
    Position,
    /// The clocks of a source.
    Clock,
    /// What the app opens for a source.
    Opens,
}

/// What is wrong with a message. It holds no text of the other side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Breach {
    /// There are more than allowed.
    TooMany {
        /// Of what.
        what: What,
        /// The most allowed.
        max: usize,
    },
    /// There are fewer than needed.
    TooFew(What),
    /// The same is there twice.
    Twice(What),
    /// It names a place that is not there, or they are not in the order of the places.
    NoPlace(What),
    /// It is not of the kind it must have.
    Unfit(What),
    /// A text is blank, too long, or has a character that misleads.
    Text(What),
}

impl fmt::Display for What {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Track => "tracks",
            Self::Setting => "settings",
            Self::Switch => "switches of the outputs",
            Self::Note => "notes",
            Self::Position => "positions",
            Self::Clock => "clocks",
            Self::Opens => "openings",
        })
    }
}

impl fmt::Display for Breach {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooMany { what, max } => write!(f, "more than {max} {what}"),
            Self::TooFew(what) => write!(f, "too few {what}"),
            Self::Twice(what) => write!(f, "the same twice among the {what}"),
            Self::NoPlace(what) => write!(f, "the {what} name a place that is not there"),
            Self::Unfit(what) => write!(f, "the {what} are not of the kind they must be"),
            Self::Text(what) => write!(f, "a text of the {what} cannot be shown"),
        }
    }
}

impl std::error::Error for Breach {}

impl From<Breach> for PipelineErrorOwned {
    /// What a module answers a host that broke the contract.
    fn from(breach: Breach) -> Self {
        Self::BadCall { reason: format!("The app broke the contract: {breach}.") }
    }
}

fn require(right: bool, breach: Breach) -> Result<(), Breach> {
    if right { Ok(()) } else { Err(breach) }
}

/// Whether each of `numbers` is there once.
fn is_unique<T: Ord>(numbers: impl IntoIterator<Item = T>) -> bool {
    let mut seen = BTreeSet::new();
    numbers.into_iter().all(|number| seen.insert(number))
}

impl RequestOwned {
    /// Whether it is a request for the pipeline `info`: tracks of the kinds it takes, in the order of its inputs, all its
    /// settings, and a switch for each output. What the settings say is for the module to check.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with it.
    pub fn check(&self, info: &PipelineInfoOwned) -> Result<(), Breach> {
        require(self.tracks.len() <= TRACKS_IN_MAX, Breach::TooMany { what: What::Track, max: TRACKS_IN_MAX })?;
        require(self.tracks.is_sorted_by_key(|track| track.input), Breach::NoPlace(What::Track))?;
        require(is_unique(self.tracks.iter().map(|track| track.def.number)), Breach::Twice(What::Track))?;
        for track in &self.tracks {
            let input = info.inputs.get(usize::from(track.input)).ok_or(Breach::NoPlace(What::Track))?;
            require(input.takes_track(&track.def) && track.clock.number == track.def.clock, Breach::Unfit(What::Track))?;
        }
        for (n, input) in info.inputs.iter().enumerate() {
            let tracks = self.tracks.iter().filter(|track| usize::from(track.input) == n).count();
            require(tracks >= usize::from(input.tracks_min), Breach::TooFew(What::Track))?;
            let max = usize::from(input.tracks_max);
            require(tracks <= max, Breach::TooMany { what: What::Track, max })?;
        }
        require(self.settings.len() == info.settings.len(), Breach::Unfit(What::Setting))?;
        let given = |id: &String| self.settings.iter().any(|group| group.group == *id);
        require(info.settings.iter().all(given), Breach::NoPlace(What::Setting))?;
        require(self.on.len() == info.outputs.len(), Breach::Unfit(What::Switch))?;
        let mut outputs = info.outputs.iter().zip(&self.on);
        require(outputs.all(|(output, on)| *on || output.optional), Breach::Unfit(What::Switch))
    }
}

impl InputPortOwned {
    /// Whether the input takes a track of the definition `def`.
    pub fn takes_track(&self, def: &TrackDefOwned) -> bool {
        def.repeat == TrackRepeat::Stream
            && self.takes.iter().any(|takes| match (takes, &def.kind) {
                (TakesOwned::AnyEvents, TrackKindOwned::Events(_)) | (TakesOwned::Signals, TrackKindOwned::Levels(_)) => true,
                (TakesOwned::Events(ty), TrackKindOwned::Events(_)) => item_type(&def.items).is_some_and(|item| same_type(ty, item)),
                (TakesOwned::Samples(samples), TrackKindOwned::Series(grid)) => {
                    grid.axes.is_empty() && samples.takes(&def.items, grid.channels.0)
                }
                _ => false,
            })
    }
}

impl SamplesTakenOwned {
    fn takes(&self, items: &ItemsOwned, channels: u32) -> bool {
        let ItemsOwned::Numbers { element, unit } = items else {
            return false;
        };
        let right_unit = self.unit.as_ref().is_none_or(|wanted| unit.as_ref().is_some_and(|unit| same_type(wanted, unit)));
        let right_element = self.elements.is_empty() || self.elements.iter().any(|wanted: &ElementDesc| wanted == element);
        (self.channels_min..=self.channels_max).contains(&channels) && right_unit && right_element
    }
}

/// The type of the items of a track, where it names one.
fn item_type(items: &ItemsOwned) -> Option<&TypeRefOwned> {
    match items {
        ItemsOwned::ShrinkWrap(ty) => Some(ty),
        ItemsOwned::WireWeaver { item, .. } => item.as_ref(),
        _ => None,
    }
}

/// Whether both name the same type on the same wire line. A type that states no line is only known by its name.
fn same_type(a: &TypeRefOwned, b: &TypeRefOwned) -> bool {
    let line = match (&a.wire, &b.wire) {
        (Some(a), Some(b)) => a.same_line(b),
        _ => true,
    };
    line && a.krate.crate_id == b.krate.crate_id && a.path == b.path
}

impl PlanOwned {
    /// Whether it can be what a pipeline `info` gives for `request`, which was checked before.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with it.
    pub fn check(&self, info: &PipelineInfoOwned, request: &RequestOwned) -> Result<(), Breach> {
        require(self.tracks.len() <= TRACKS_OUT_MAX, Breach::TooMany { what: What::Track, max: TRACKS_OUT_MAX })?;
        require(self.tracks.is_sorted_by_key(|track| track.output), Breach::NoPlace(What::Track))?;
        require(is_unique(self.tracks.iter().map(|track| track.def.number)), Breach::Twice(What::Track))?;
        require(is_unique(self.tracks.iter().map(|track| id(&track.def))), Breach::Twice(What::Track))?;
        self.check_source(info)?;
        for track in &self.tracks {
            track.check(info, request)?;
            require(info.source.is_none() || self.has_clock(track.def.clock), Breach::NoPlace(What::Clock))?;
        }
        require(self.notes.len() <= NOTES_MAX, Breach::TooMany { what: What::Note, max: NOTES_MAX })?;
        require(self.notes.iter().all(|note| is_text(note, SENTENCE_MAX)), Breach::Text(What::Note))
    }
}

impl PlanOwned {
    /// Whether the source has a clock of this number.
    pub fn has_clock(&self, number: ClockNum) -> bool {
        self.clocks.iter().any(|clock| clock.number == number)
    }

    /// Checks what only a source has: its clocks, and the options of what the app opens for it.
    fn check_source(&self, info: &PipelineInfoOwned) -> Result<(), Breach> {
        let opens = info.source.as_ref().map_or(0, |source| source.opens.len());
        require(info.source.is_some() || self.clocks.is_empty(), Breach::Unfit(What::Clock))?;
        require(self.clocks.len() <= CLOCKS_MAX, Breach::TooMany { what: What::Clock, max: CLOCKS_MAX })?;
        require(is_unique(self.clocks.iter().map(|clock| clock.number)), Breach::Twice(What::Clock))?;
        require(is_unique(self.clocks.iter().map(|clock| clock.key)), Breach::Twice(What::Clock))?;
        let is_own = |clock: &ClockDefOwned| clock.owner == [0; 32];
        require(self.clocks.iter().all(is_own), Breach::Unfit(What::Clock))?;
        let is_named = |clock: &ClockDefOwned| is_text(&clock.label, eventfull_module_api::LABEL_MAX);
        require(self.clocks.iter().all(is_named), Breach::Text(What::Clock))?;
        require(self.options.iter().all(|options| usize::from(options.opens) < opens), Breach::NoPlace(What::Opens))?;
        require(is_unique(self.options.iter().map(|options| options.opens)), Breach::Twice(What::Opens))?;
        let is_short = |options: &OpenOptionsOwned| options.options.len() <= OPEN_OPTIONS_MAX;
        require(self.options.iter().all(is_short), Breach::Unfit(What::Opens))
    }
}

impl OpenedPartOwned {
    /// Whether it can be news for the source `info`: of something that the app opens for it, and no more bytes than allowed.
    ///
    /// # Errors
    ///
    /// What is wrong with it.
    pub fn check(&self, info: &PipelineInfoOwned) -> Result<(), Breach> {
        let opens = info.source.as_ref().map_or(0, |source| source.opens.len());
        require(usize::from(self.opens) < opens, Breach::NoPlace(What::Opens))?;
        match &self.news {
            OpenedOwned::Bytes(bytes) => require((1..=OPENED_BYTES_MAX).contains(&bytes.len()), Breach::Unfit(What::Opens)),
            OpenedOwned::Open | OpenedOwned::Lost { .. } | OpenedOwned::End { .. } => Ok(()),
            OpenedOwned::Unknown(_) => Err(Breach::Unfit(What::Opens)),
        }
    }
}

/// The id of a track: its key and its dimensions.
fn id(def: &TrackDefOwned) -> TrackId {
    let dimensions = def.dimensions.iter();
    ww_tape::track_id(def.key, dimensions.map(|one| Dimension { name: &one.name, value: &one.value }))
}

impl PlannedOwned {
    /// Whether an output of `info` can have this track.
    ///
    /// # Errors
    ///
    /// What is wrong with it.
    pub fn check(&self, info: &PipelineInfoOwned, request: &RequestOwned) -> Result<(), Breach> {
        let output = info.outputs.get(usize::from(self.output)).ok_or(Breach::NoPlace(What::Track))?;
        let kind = match (&output.gives, &self.def.kind) {
            (GivesOwned::Events(ty), TrackKindOwned::Events(_)) => item_type(&self.def.items) == Some(ty),
            (GivesOwned::Samples, TrackKindOwned::Series(grid)) => {
                grid.axes.is_empty() && grid.media.is_none() && matches!(self.def.items, ItemsOwned::Numbers { .. })
            }
            (GivesOwned::Signals, TrackKindOwned::Levels(_)) => matches!(self.def.items, ItemsOwned::RawBytes),
            _ => false,
        };
        // a pipeline without inputs brings a clock of its own
        let clock = request.tracks.is_empty() || request.tracks.iter().any(|track| track.def.clock == self.def.clock);
        let plain = self.def.repeat == TrackRepeat::Stream && self.def.owner == [0; 32];
        require(kind && clock && plain, Breach::Unfit(What::Track))?;
        require(is_text(&self.def.label, eventfull_module_api::LABEL_MAX), Breach::Text(What::Track))
    }
}

impl StatusOwned {
    /// The status of a job that did nothing yet.
    pub const fn idle() -> Self {
        Self {
            done: Vec::new(),
            refused: 0,
            last_refused: None,
            busy: exact_units::Permille::new(0),
            working: None,
            out_of_order: 0,
            lost: Lost { items: 0, uncounted: 0 },
            error: None,
        }
    }

    /// Whether it can be the status of the job of `request`.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with it.
    pub fn check(&self, request: &RequestOwned) -> Result<(), Breach> {
        let known = |number| request.tracks.iter().any(|track| track.def.number == number);
        require(self.done.iter().all(|done| known(done.track)), Breach::NoPlace(What::Position))?;
        require(is_unique(self.done.iter().map(|done| done.track)), Breach::Twice(What::Position))
    }

    /// The status with texts fit to be shown.
    #[must_use]
    pub fn shown(self) -> Self {
        Self {
            last_refused: self.last_refused.map(|why| eventfull_table_api::sentence(&why)),
            error: self.error.map(PipelineErrorOwned::shown),
            ..self
        }
    }
}
