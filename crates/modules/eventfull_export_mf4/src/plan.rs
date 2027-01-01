//! What a request becomes in the file, and what the file does not keep of it.

use std::collections::{BTreeMap, BTreeSet};

use eventfull_export_module::api::{
    Clock, FactOwned, LOSSES_MAX, LossKind, LossOwned, Place, Ratio, RequestOwned, ScalarOwned, ShapeOwned, TrackOwned,
};
use eventfull_export_module::settings::{DecimalSign, OriginSettings, TimeForm, ValueSettings, read};
use eventfull_export_module::text::{NOT_RECORDED, Wording};
use eventfull_export_module::{Cell, Result, losses, unfit};
use exact_units::origins::UnixNanos;

use crate::blocks::shown;
use crate::can::Can;
use crate::clip::Clip;
use crate::group::{Group, Linear};
use crate::table::Table;
use crate::xml::{Property, comment, is_changed};

/// Nanoseconds a second.
const NS_PER_S: i128 = 1_000_000_000;
/// The largest whole number up to which a double holds every one.
pub(crate) const WHOLE_MAX: u128 = 1 << 53;

/// The file to write.
pub(crate) struct Plan {
    pub(crate) tracks: Vec<Track>,
    /// The header's comment.
    pub(crate) comment: String,
    pub(crate) program: String,
    /// Time 0 of every group; the epoch where no clock has a date the format holds.
    pub(crate) start: UnixNanos<u64>,
    pub(crate) losses: Vec<LossOwned>,
}

/// A track being written.
pub(crate) enum Track {
    Table(Table),
    Clip(Clip),
    Can(Box<Can>),
}

/// What a track of any shape is planned from.
pub(crate) struct Draft<'a> {
    pub(crate) n: u16,
    pub(crate) track: &'a TrackOwned,
    /// The comment of its groups.
    pub(crate) comment: String,
    /// Seconds from the start of the file to that of the track.
    pub(crate) offset: f64,
    pub(crate) losses: Vec<LossOwned>,
}

impl Plan {
    pub(crate) fn of(request: &RequestOwned) -> Result<Self> {
        let with_facts = read::<OriginSettings>(request)?.facts;
        let dates: Vec<Option<i128>> = request.tracks.iter().map(|track| date_ns(&track.clock)).collect();
        let start = dates.iter().flatten().min().copied();
        // the time the file was made
        let mut found = vec![losses::asked_as_zero(Place::Export, "the time of the export")];
        let mut tracks = Vec::with_capacity(request.tracks.len());
        for (n, (track, date)) in (0_u16..).zip(request.tracks.iter().zip(dates)) {
            found.extend(date_loss(Place::Track(n), &track.clock, date, start));
            let offset = date.zip(start).map_or(0.0, |(date, start)| (date - start) as f64 / NS_PER_S as f64);
            let mut draft = Draft { n, track, comment: String::new(), offset, losses: Vec::new() };
            draft.tell_nul();
            if with_facts {
                draft.origin();
            }
            tracks.push(draft.plan()?);
            found.append(&mut draft.losses);
        }
        let mut properties = vec![property("Program", &request.program)];
        if with_facts {
            properties.extend(facts(&request.facts, &Wording::of_export()));
        }
        found.extend(replaced(Place::Export, &request.title, &properties));
        Ok(Self {
            tracks,
            comment: comment("HDcomment", &request.title, &properties),
            program: request.program.clone(),
            start: UnixNanos::from_raw(start.and_then(held).unwrap_or(0)),
            losses: folded(found),
        })
    }
}

impl Draft<'_> {
    fn plan(&mut self) -> Result<Track> {
        let track = self.track;
        match &track.shape {
            ShapeOwned::Table { columns, .. } => Ok(Track::Table(Table::plan(self, columns)?)),
            ShapeOwned::Samples { channels, stored, rate, first, missing, .. } => {
                let of = crate::clip::Of {
                    stored: *stored,
                    rate: *rate,
                    first: *first,
                    whole: *missing == Some(0),
                };
                Ok(Track::Clip(Clip::plan(self, channels, of)?))
            }
            ShapeOwned::CanFrames { buses, .. } => Ok(Track::Can(Box::new(Can::plan(self, buses)))),
            ShapeOwned::Levels { .. }
            | ShapeOwned::Grid { .. }
            | ShapeOwned::SampleBlocks { .. }
            | ShapeOwned::SignalBlocks { .. }
            | ShapeOwned::Unknown(_) => Err(unfit(Place::Track(self.n), "The format takes tables, samples and CAN frames.")),
        }
    }

    pub(crate) fn lose(&mut self, place: Place, kind: LossKind, text: impl Into<String>) {
        self.losses.push(LossOwned { place, kind, text: text.into() });
    }

    /// The conversion of a tick from the start of the track, told at `place` where a double does not hold it.
    pub(crate) fn ticks(&mut self, place: Place) -> Linear {
        self.seconds(place, 0.0, tick(&self.track.clock))
    }

    /// The times of the track as its ticks.
    pub(crate) fn exact_ticks(&self) -> Exact {
        self.exact(0.0, tick(&self.track.clock))
    }

    /// The times of the track as steps of `step` seconds from `first` seconds behind its start.
    pub(crate) fn exact(&self, first: f64, step: Ratio) -> Exact {
        let steps_max = if self.offset + first == 0.0 {
            steps_max(lowest(step))
        } else {
            None
        };
        Exact { place: Place::Track(self.n), steps_max, past: false }
    }

    /// The conversion of a count of steps of `step` seconds from `first` seconds behind the start of the track.
    pub(crate) fn seconds(&mut self, place: Place, first: f64, step: Ratio) -> Linear {
        let offset = self.offset + first;
        let step = lowest(step);
        if self.exact(first, step).steps_max.is_none() {
            let text = "Times are whole steps in the file. Programs that read them as seconds round them to about 16 digits.";
            self.lose(place, LossKind::Rounded, text);
        }
        Linear { offset, factor: step.num as f64 / step.den as f64 }
    }

    /// Tells a NUL in the names, units and descriptions of the track.
    fn tell_nul(&mut self) {
        if texts(self.track).into_iter().any(|text| text.contains('\0')) {
            let text = "The character NUL ends a text in this format. In names, units and descriptions it is written as \u{2400}.";
            self.lose(Place::Track(self.n), LossKind::NotHeld, text);
        }
    }

    /// Makes the comment of the groups: where the track is from, times as dates where its clock has one.
    fn origin(&mut self) {
        let track = self.track;
        let values = ValueSettings { time: TimeForm::Absolute, ..ValueSettings::default() };
        let words = Wording::new(track.clock, values, DecimalSign::Point);
        let source = (!track.source.is_empty()).then(|| property("Source", &track.source));
        let properties: Vec<_> = source.into_iter().chain(facts(&track.facts, &words)).collect();
        if properties.is_empty() {
            return;
        }
        let place = Place::Track(self.n);
        // that a clock has no date is told of the track itself
        if track.clock.wall_zero.is_some() && track.facts.iter().any(|fact| matches!(fact.value, ScalarOwned::Time(_))) {
            self.losses.extend(words.time_loss(place));
        }
        self.losses.extend(replaced(place, &track.name, &properties));
        self.comment = comment("CGcomment", &track.name, &properties);
    }
}

/// How far the times of a track are exact for a reader that takes them as doubles.
pub(crate) struct Exact {
    place: Place,
    /// The most steps from the start of the file that are exact; none where that is told before the export.
    steps_max: Option<u128>,
    /// A time lies past them.
    past: bool,
}

impl Exact {
    /// Takes note of a time of so many steps.
    pub(crate) fn see(&mut self, steps: i64) {
        self.past |= self.steps_max.is_some_and(|max| u128::from(steps.unsigned_abs()) > max);
    }

    /// What the times seen lose.
    pub(crate) fn loss(&self) -> Option<LossOwned> {
        let text = "Times far from the start are exact in the file. Programs that read them as seconds round them to about 16 digits.";
        self.past.then(|| LossOwned {
            place: self.place,
            kind: LossKind::ReadRounded,
            text: text.to_owned(),
        })
    }
}

impl Track {
    /// Its groups to be written. One without a record only where the track has none.
    pub(crate) fn groups(&self) -> Vec<&Group> {
        match self {
            Self::Table(table) => vec![&table.group],
            Self::Clip(clip) => vec![&clip.group],
            Self::Can(can) => can.groups(),
        }
    }
}

/// The names of the channels of a group, which must differ.
#[derive(Default)]
pub(crate) struct Names {
    taken: BTreeSet<String>,
    /// The number last tried behind a name.
    tried: BTreeMap<String, u32>,
    changed: bool,
}

impl Names {
    /// The name of the time axis that no column gives.
    pub(crate) fn with_time() -> Self {
        Self { taken: BTreeSet::from(["Time".to_owned()]), ..Self::default() }
    }

    /// The name of channel `n`: `wanted` where it can be had.
    pub(crate) fn name(&mut self, wanted: &str, n: usize) -> String {
        let base = match wanted {
            "" => format!("Channel {}", n + 1),
            _ => shown(wanted).into_owned(),
        };
        let mut name = base.clone();
        while self.taken.contains(&name) {
            let tried = self.tried.entry(base.clone()).or_insert(1);
            *tried += 1;
            name = format!("{base} ({tried})");
        }
        self.taken.insert(name.clone());
        self.changed |= name != shown(wanted);
        name
    }

    /// Tells the names that were changed.
    pub(crate) fn tell(&self, draft: &mut Draft<'_>) {
        if self.changed {
            let text = "Names that are empty or stand twice in a group are changed.";
            draft.lose(Place::Track(draft.n), LossKind::Renamed, text);
        }
    }
}

/// `ratio`, whose parts are above 0, in its lowest terms.
fn lowest(ratio: Ratio) -> Ratio {
    let Ratio { num, den } = ratio;
    let (mut a, mut b) = (num, den);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    Ratio { num: num / a, den: den / a }
}

/// The seconds of a tick of `clock`.
const fn tick(clock: &Clock) -> Ratio {
    let Ratio { num, den } = clock.ticks_per_second;
    Ratio { num: den, den: num }
}

/// The largest count of `step`, in its lowest terms, up to which doubles hold every one; none where they do not hold one.
fn steps_max(step: Ratio) -> Option<u128> {
    let Ratio { num, den } = step;
    let odd = u128::from(num >> num.trailing_zeros());
    (den.is_power_of_two() && odd <= WHOLE_MAX).then(|| WHOLE_MAX / odd)
}

/// The names, units and descriptions of `track` that the file has as plain texts.
fn texts(track: &TrackOwned) -> Vec<&str> {
    let mut texts = vec![track.name.as_str()];
    match &track.shape {
        ShapeOwned::Table { columns, .. } => {
            texts.extend(columns.iter().flat_map(|column| [&*column.name, &*column.unit, &*column.description]));
        }
        ShapeOwned::Samples { channels, .. } => {
            texts.extend(channels.iter().flat_map(|channel| [&*channel.name, &*channel.unit, &*channel.description]));
        }
        ShapeOwned::CanFrames { buses, .. } => texts.extend(buses.iter().map(String::as_str)),
        _ => {}
    }
    texts
}

/// The characters that a comment of `text` and `properties` does not keep.
fn replaced(place: Place, text: &str, properties: &[Property]) -> Option<LossOwned> {
    let all = properties.iter().flat_map(|of| [&*of.name, &*of.unit, &*of.value]);
    let changed = core::iter::once(text).chain(all).any(is_changed);
    let text = "Control characters in facts and titles are written as U+FFFD: a comment of the file cannot have them.";
    changed.then(|| LossOwned { place, kind: LossKind::NotHeld, text: text.to_owned() })
}

/// `date` as the header has it, where the format holds it.
fn held(date: i128) -> Option<u64> {
    u64::try_from(date).ok()
}

/// The date of the start of `clock` in nanoseconds from the Unix epoch, where it has one that can be counted.
// spirit-level: allow(exact-units-quantity) the format holds dates past i64 nanoseconds, exact_units has no i128
fn date_ns(clock: &Clock) -> Option<i128> {
    let zero = i128::from(clock.wall_zero?);
    let num = i128::from(clock.ticks_per_second.num);
    let scaled = i128::from(clock.start) * i128::from(clock.ticks_per_second.den);
    let past = (scaled.rem_euclid(num) * NS_PER_S + num / 2) / num;
    scaled.div_euclid(num).checked_mul(NS_PER_S)?.checked_add(past + zero)
}

/// What the file does not keep of `date`, the start of `clock`; `start` is that of the file.
fn date_loss(place: Place, clock: &Clock, date: Option<i128>, start: Option<i128>) -> Option<LossOwned> {
    let (kind, text) = match date {
        None if start.is_some() => {
            let text = "The start has no date that can be used. The track is put at the earliest start of the others.";
            (LossKind::NotHeld, text)
        }
        None if clock.wall_zero.is_none() => return Some(losses::no_date(place)),
        _ if start.and_then(held).is_none() => {
            let text = "The format holds dates from 1970 to 2554. Times are written as seconds from the earliest start.";
            (LossKind::NotHeld, text)
        }
        _ => {
            let Ratio { num, den } = clock.ticks_per_second;
            let past = (i128::from(clock.start) * i128::from(den)).rem_euclid(i128::from(num));
            if (past * NS_PER_S) % i128::from(num) == 0 {
                return None;
            }
            (LossKind::Rounded, "The date of the start is rounded to the nanosecond.")
        }
    };
    Some(LossOwned { place, kind, text: text.to_owned() })
}

fn property(name: &str, value: &str) -> Property {
    Property {
        name: name.to_owned(),
        unit: String::new(),
        value: value.to_owned(),
    }
}

/// `facts` as properties of a comment, times as `words` has them.
fn facts(facts: &[FactOwned], words: &Wording) -> impl Iterator<Item = Property> {
    facts.iter().map(|fact| Property {
        name: fact.name.clone(),
        unit: words.fact_unit(fact).to_owned(),
        value: words.text(Cell::from(&fact.value)).unwrap_or_else(|| NOT_RECORDED.to_owned()),
    })
}

/// `found`, told for whole tracks or for the whole export where there are more than a module may tell.
pub(crate) fn folded(mut found: Vec<LossOwned>) -> Vec<LossOwned> {
    let track = |place: Place| match place {
        Place::Track(track) | Place::Part { track, .. } => Place::Track(track),
        _ => Place::Export,
    };
    let export = |_: Place| Place::Export;
    for wider in [&track as &dyn Fn(Place) -> Place, &export] {
        if found.len() <= LOSSES_MAX {
            break;
        }
        let mut told = BTreeSet::new();
        for loss in &mut found {
            loss.place = wider(loss.place);
        }
        found.retain(|loss| {
            let of = if let Place::Track(n) = loss.place { Some(n) } else { None };
            told.insert((of, loss.text.clone()))
        });
    }
    found
}

#[cfg(test)]
#[expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]
mod tests {
    use eventfull_export_module::api::{
        Clock, ColumnOwned, Kind, LOSSES_MAX, LossKind, Place, Ratio, RequestOwned, Role, ShapeOwned, TrackOwned,
    };
    use eventfull_export_module::losses;
    use eventfull_export_module::settings::{OriginSettings, value};

    use super::{Names, Plan, date_loss, date_ns, folded, lowest, steps_max};
    use crate::group::Linear;

    #[test]
    fn a_double_holds_halves_and_no_thirds() {
        let steps = |(num, den)| steps_max(lowest(Ratio { num, den }));
        let whole = 1_u128 << 53;
        assert_eq!([(3, 8), (6, 3), (1 << 63, 1)].map(steps), [Some(whole / 3), Some(whole), Some(whole)]);
        assert_eq!([(1, 3), (1, 1000), ((1 << 53) + 1, 1)].map(steps), [None; 3]);
    }

    /// A table of times on a clock of milliseconds that starts at `start`.
    fn track(start: i64, wall_zero: Option<i64>) -> TrackOwned {
        let time = ColumnOwned {
            name: "Time".to_owned(),
            unit: String::new(),
            description: String::new(),
            role: Role::Start,
            kind: Kind::Time,
        };
        TrackOwned {
            name: "Track".to_owned(),
            source: String::new(),
            clock: Clock { ticks_per_second: Ratio { num: 1000, den: 1 }, start, wall_zero },
            facts: Vec::new(),
            shape: ShapeOwned::Table { columns: vec![time], rows: None },
        }
    }

    fn plan(tracks: Vec<TrackOwned>) -> Plan {
        let request = RequestOwned {
            format: "mf4".to_owned(),
            title: "Test".to_owned(),
            program: "test".to_owned(),
            facts: Vec::new(),
            tracks,
            settings: vec![value(&OriginSettings::default()).unwrap()],
        };
        Plan::of(&request).unwrap()
    }

    fn assert_offsets(plan: &Plan, want: &[f64]) {
        let times = plan.tracks.iter().flat_map(|track| track.groups()).map(|group| group.about.channels[0].scale);
        let want: Vec<_> = want.iter().map(|offset| Some(Linear { offset: *offset, factor: 0.001 })).collect();
        assert_eq!(times.collect::<Vec<_>>(), want);
    }

    /// The texts of what is told as not held of track `n`.
    fn not_held(plan: &Plan, n: u16) -> Vec<&str> {
        let of = plan.losses.iter().filter(|loss| loss.place == Place::Track(n) && loss.kind == LossKind::NotHeld);
        of.map(|loss| loss.text.as_str()).collect()
    }

    #[test]
    fn tracks_share_the_earliest_start() {
        let plan = plan(vec![track(2500, Some(0)), track(1000, Some(0)), track(7, None)]);
        assert_eq!(plan.start.raw(), 1_000_000_000);
        assert_offsets(&plan, &[1.5, 0.0, 0.0]);
        assert_eq!(not_held(&plan, 0), Vec::<&str>::new());
        let put = "The start has no date that can be used. The track is put at the earliest start of the others.";
        assert_eq!(not_held(&plan, 2), [put]);
    }

    #[test]
    fn tracks_keep_their_distance_without_a_date_the_format_holds() {
        let plan = plan(vec![track(-5000, Some(0)), track(10_000, Some(0))]);
        assert_eq!(plan.start.raw(), 0);
        assert_offsets(&plan, &[0.0, 15.0]);
        let text = "The format holds dates from 1970 to 2554. Times are written as seconds from the earliest start.";
        assert_eq!((not_held(&plan, 0), not_held(&plan, 1)), (vec![text], vec![text]));
    }

    #[test]
    fn a_track_alone_without_a_date_is_told() {
        assert!(plan(vec![track(7, None)]).losses.contains(&losses::no_date(Place::Track(0))));
    }

    #[test]
    fn a_nul_in_a_name_or_unit_is_told_and_is_no_other_name() {
        let mut named = track(0, Some(0));
        let ShapeOwned::Table { columns, .. } = &mut named.shape else {
            unreachable!("a table")
        };
        columns[0].name = "A\0".to_owned();
        let plan = plan(vec![named]);
        let text = "The character NUL ends a text in this format. In names, units and descriptions it is written as \u{2400}.";
        assert_eq!(not_held(&plan, 0), [text]);
        assert!(plan.losses.iter().all(|loss| loss.kind != LossKind::Renamed));
    }

    #[test]
    fn the_date_of_a_start_is_whole_nanoseconds() {
        let clock = |start, wall_zero| Clock { ticks_per_second: Ratio { num: 3, den: 1 }, start, wall_zero };
        assert_eq!(date_ns(&clock(4, Some(10))), Some(1_333_333_343));
        assert_eq!(date_ns(&clock(-4, Some(10))), Some(-1_333_333_323), "before 1970");
        assert_eq!(date_ns(&clock(4, None)), None);
        assert!(date_loss(Place::Export, &clock(4, Some(10)), Some(1), Some(1)).is_some(), "a third of a second");
        assert!(date_loss(Place::Export, &clock(3, Some(10)), Some(1), Some(1)).is_none());
        let widest = Ratio { num: 1, den: u64::MAX };
        assert_eq!(
            date_ns(&Clock {
                ticks_per_second: widest,
                start: i64::MIN,
                wall_zero: Some(i64::MIN)
            }),
            None
        );
    }

    #[test]
    fn names_that_stand_twice_get_a_number() {
        let mut names = Names::with_time();
        let got = ["A", "A", "A (2)", "", "Time"].map(|name| names.name(name, 3));
        assert_eq!(got, ["A", "A (2)", "A (2) (2)", "Channel 4", "Time (2)"]);
        assert!(names.changed);
    }

    #[test]
    fn too_many_losses_are_told_for_whole_tracks() {
        let part = |n: usize| Place::Part { track: (n / 1024) as u16, part: (n % 1024) as u16 };
        let found: Vec<_> = (0..=LOSSES_MAX).map(|n| losses::ratio_to_double(part(n))).collect();
        let told: Vec<_> = folded(found).into_iter().map(|loss| loss.place).collect();
        assert_eq!(told, [0, 1, 2, 3, 4].map(Place::Track));
    }
}
