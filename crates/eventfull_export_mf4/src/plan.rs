//! What a request becomes in the file, and what the file does not keep of it.

use std::collections::{BTreeMap, BTreeSet};

use eventfull_export_module::api::{Clock, FactOwned, LOSSES_MAX, LossKind, LossOwned, Place, Ratio, RequestOwned, ShapeOwned, TrackOwned};
use eventfull_export_module::settings::{DecimalSign, OriginSettings, ValueSettings, read};
use eventfull_export_module::text::{NOT_RECORDED, Wording};
use eventfull_export_module::{Cell, Result, losses, unfit};

use crate::blocks::shown;
use crate::can::Can;
use crate::clip::Clip;
use crate::group::{Group, Linear};
use crate::table::Table;
use crate::xml::{Property, comment};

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
    /// Time 0 of every group, in nanoseconds from the Unix epoch; 0 where no clock has a date.
    pub(crate) start_ns: u64,
    pub(crate) losses: Vec<LossOwned>,
}

/// A track being written.
pub(crate) enum Track {
    Table(Table),
    Clip(Clip),
    Can(Can),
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
        let dates: Vec<Option<u64>> = request.tracks.iter().map(|track| date_ns(&track.clock)).collect();
        let start = dates.iter().flatten().min().copied();
        // the time the file was made
        let mut found = vec![losses::asked_as_zero(Place::Export, "the time of the export")];
        let mut tracks = Vec::with_capacity(request.tracks.len());
        for (n, (track, date)) in (0_u16..).zip(request.tracks.iter().zip(dates)) {
            if date.is_none() {
                found.push(without_date(Place::Track(n), &track.clock));
            }
            let offset = date.zip(start).map_or(0.0, |(date, start)| (date - start) as f64 / NS_PER_S as f64);
            let comment = if with_facts { origin(track) } else { String::new() };
            let mut draft = Draft { n, track, comment, offset, losses: Vec::new() };
            tracks.push(draft.plan()?);
            found.append(&mut draft.losses);
        }
        let mut properties = vec![property("Program", &request.program)];
        if with_facts {
            properties.extend(facts(&request.facts, &Wording::of_export()));
        }
        Ok(Self {
            tracks,
            comment: comment("HDcomment", &request.title, &properties),
            program: request.program.clone(),
            start_ns: start.unwrap_or(0),
            losses: folded(found),
        })
    }
}

impl Draft<'_> {
    fn plan(&mut self) -> Result<Track> {
        match &self.track.shape {
            ShapeOwned::Table { columns, .. } => Ok(Track::Table(Table::plan(self, columns)?)),
            ShapeOwned::Samples { channels, stored, rate, first, missing, .. } => {
                let of = crate::clip::Of { stored: *stored, rate: *rate, first: *first, whole: *missing == Some(0) };
                Ok(Track::Clip(Clip::plan(self, channels, of)?))
            }
            ShapeOwned::CanFrames { buses, .. } => Ok(Track::Can(Can::plan(self, buses))),
            ShapeOwned::Levels { .. } | ShapeOwned::Unknown(_) => {
                Err(unfit(Place::Track(self.n), "The format takes tables, samples and CAN frames."))
            }
        }
    }

    pub(crate) fn lose(&mut self, place: Place, kind: LossKind, text: impl Into<String>) {
        self.losses.push(LossOwned { place, kind, text: text.into() });
    }

    /// The conversion of a tick from the start of the track, told at `place` where a double does not hold it.
    pub(crate) fn ticks(&mut self, place: Place) -> Linear {
        let Ratio { num, den } = self.track.clock.ticks_per_second;
        self.seconds(place, 0.0, Ratio { num: den, den: num })
    }

    /// The conversion of a count of steps of `step` seconds from `first` seconds behind the start of the track.
    pub(crate) fn seconds(&mut self, place: Place, first: f64, step: Ratio) -> Linear {
        let offset = self.offset + first;
        if offset != 0.0 || !is_double(step.num.into(), step.den) {
            let text = "Times are whole steps in the file. Programs that read them as seconds round them to about 16 digits.";
            self.lose(place, LossKind::Rounded, text);
        }
        Linear { offset, factor: step.num as f64 / step.den as f64 }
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
    pub(crate) changed: bool,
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
        self.changed |= name != wanted;
        name
    }

    /// Tells the names that were changed.
    pub(crate) fn tell(&self, draft: &mut Draft<'_>) {
        if self.changed {
            let text = "The names in a group must differ and have a character. Some get a number.";
            draft.lose(Place::Track(draft.n), LossKind::Renamed, text);
        }
    }
}

/// Whether a double holds `num / den` exactly; `den` is not 0.
fn is_double(num: i128, den: u64) -> bool {
    let (mut a, mut b) = (num.unsigned_abs(), u128::from(den));
    while b != 0 {
        (a, b) = (b, a % b);
    }
    // the divisor of both is at least 1, as `den` is not 0
    let (num, den) = (num.unsigned_abs() / a, u128::from(den) / a);
    den.is_power_of_two() && (num == 0 || num >> num.trailing_zeros() <= WHOLE_MAX)
}

/// The date of the start of `clock` in nanoseconds from the Unix epoch, where it has one the format holds.
fn date_ns(clock: &Clock) -> Option<u64> {
    let zero = i128::from(clock.wall_zero?);
    let num = i128::from(clock.ticks_per_second.num);
    let scaled = i128::from(clock.start) * i128::from(clock.ticks_per_second.den);
    let past = (scaled.rem_euclid(num) * NS_PER_S + num / 2) / num;
    let ns = scaled.div_euclid(num).checked_mul(NS_PER_S)?.checked_add(past + zero)?;
    u64::try_from(ns).ok()
}

fn without_date(place: Place, clock: &Clock) -> LossOwned {
    if clock.wall_zero.is_none() {
        return losses::no_date(place);
    }
    let text = "The format holds dates from 1970 to 2554. Times are written as seconds from the start.";
    LossOwned { place, kind: LossKind::NotHeld, text: text.to_owned() }
}

fn property(name: &str, value: &str) -> Property {
    Property { name: name.to_owned(), unit: String::new(), value: value.to_owned() }
}

/// `facts` as properties of a comment, times as `words` has them.
fn facts(facts: &[FactOwned], words: &Wording) -> impl Iterator<Item = Property> {
    facts.iter().map(|fact| Property {
        name: fact.name.clone(),
        unit: words.fact_unit(fact).to_owned(),
        value: words.text(Cell::from(&fact.value)).unwrap_or_else(|| NOT_RECORDED.to_owned()),
    })
}

/// Where `track` is from, as the comment of its groups.
fn origin(track: &TrackOwned) -> String {
    let words = Wording::new(track.clock, ValueSettings::default(), DecimalSign::Point);
    let source = (!track.source.is_empty()).then(|| property("Source", &track.source));
    let properties: Vec<_> = source.into_iter().chain(facts(&track.facts, &words)).collect();
    if properties.is_empty() {
        return String::new();
    }
    comment("CGcomment", &track.name, &properties)
}

/// `found`, told for whole tracks or for the whole export where there are more than a module may tell.
pub(crate) fn folded(mut found: Vec<LossOwned>) -> Vec<LossOwned> {
    let track = |place| match place {
        Place::Track(track) | Place::Part { track, .. } => Place::Track(track),
        _ => Place::Export,
    };
    let export = |_| Place::Export;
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
mod tests {
    use super::{Names, date_ns, folded, is_double};
    use eventfull_export_module::api::{Clock, LOSSES_MAX, Place, Ratio};
    use eventfull_export_module::losses;

    #[test]
    fn a_double_holds_halves_and_no_thirds() {
        assert!(is_double(3, 8) && is_double(6, 3) && is_double(0, 7) && is_double(i128::from(i64::MIN), 1));
        assert!(!is_double(1, 3) && !is_double(1, 1000) && !is_double((1 << 53) + 1, 1));
    }

    #[test]
    fn the_date_of_a_start_is_whole_nanoseconds() {
        let clock = |start, wall_zero| Clock { ticks_per_second: Ratio { num: 3, den: 1 }, start, wall_zero };
        assert_eq!(date_ns(&clock(4, Some(10))), Some(1_333_333_343));
        assert_eq!(date_ns(&clock(-4, Some(10))), None, "before 1970");
        assert_eq!(date_ns(&clock(4, None)), None);
        let widest = Ratio { num: 1, den: u64::MAX };
        assert_eq!(date_ns(&Clock { ticks_per_second: widest, start: i64::MIN, wall_zero: Some(i64::MIN) }), None);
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
