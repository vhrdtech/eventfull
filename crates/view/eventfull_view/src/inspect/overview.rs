//! The overview of a track, what its i button opens (TL-328): a header with the track's state, three numbers, a line
//! per section, and what the file does not hold.
//!
//! [overview] writes it from the track's definition, its clock, its run's record and what the store counts, so a new
//! item type needs no code here. The picture is the track's own lane, laid out over [Picture::axis]: every layout
//! ([crate::events], [crate::series], [crate::heatmap]) reads summaries within a budget. Two numbers take reads of
//! their own: [MeanLength] a step at a time, and [grid_mean] from the coarsest summaries.

use core::ops::Range;

use eventfull_core::{RunId, RunRecordOwned};
use eventfull_store::{ChainReader, Damage, GridBlocks, GridIndex, Hole, PieceSources, StoreError, TrackBytes, TrackFacts};
use eventfull_time::{AxisAnchor, Clock, ClockOrigin, FloatSecs, Period, Tick, TickSpan};

use ww_tape::{AxisCoordsOwned, ElementDesc, Ends, FixedAxisOwned, ItemsOwned, TrackDefOwned, TrackKindOwned, TypeRefOwned};

use super::end_after;
use super::section::Section;
use super::time::length_text;
use super::type_tree::{Shape, TypeTree};
use super::words::{kind_name, type_name};
use crate::amount::{Size, sample_rate};
use crate::axis::{IdleMode, TimeAxis};
use crate::digits::group_digits;
use crate::events::LayerReads;
use crate::holes::{HoleKind, why_text};
use crate::series::{DisplayUnit, LaneDigits, worth_text};
use crate::spans::NO_SPANS;
use crate::status::{StoreFacts, stale_text};
use crate::time_text::{clock_time, duration, duration_on};
use crate::window::{Viewport, Window};

/// What stands for a number that is not known.
pub const UNKNOWN: &str = "–";
/// The most items [MeanLength] reads: a track of more shows no mean length.
pub const MEAN_ITEMS_MAX: u64 = 1 << 16;
/// The items one [MeanLength::step] reads at most.
pub const MEAN_STEP_ITEMS: u64 = 1 << 12;
/// The least room a tick of a [Picture]'s axis between its ends takes, in points: a wider picture has a finer axis.
pub const PICTURE_TICK_PX: f64 = 90.0;
/// The most tracks a line names, and the most parts of an item type; the section it opens lists every one.
pub const NAMES_MAX: usize = 12;
/// The significant digits of a number.
const NUMBER_DIGITS: u8 = 3;
/// How near its end a [Picture]'s axis has no tick, in points: the end's own text stands there.
const END_CLEAR_PX: f64 = 64.0;

/// What one run holds of a track, as its lane reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunFigures {
    /// The run.
    pub run: RunId,
    /// Whether it is being written and the track in it, which may stop before its run (TL-370).
    pub live: bool,
    /// Items or samples it shows of the track.
    pub items: u64,
    /// The first item's start or sample's tick shown; None when it shows none.
    pub first: Option<Tick>,
    /// The latest end of an item shown, which an earlier one may have; a series' last sample's tick and a grid's last
    /// time step's.
    pub end: Option<Tick>,
    /// Its chunks of the track; None where the reads do not say.
    pub chunks: Option<u64>,
    /// What the track takes of the run: in memory, by what holds it, and in the run's file (TL-169).
    pub bytes: TrackBytes,
    /// What the whole run takes, every track of it; None where the run is not read.
    pub run_bytes: Option<TrackBytes>,
}

/// What [overview] writes a track's overview from.
#[derive(Debug, Clone, Copy)]
pub struct OverviewInput<'a> {
    /// The track's facts in the catalogue.
    pub facts: &'a TrackFacts,
    /// Its definition, in the run of its facts.
    pub def: &'a TrackDefOwned,
    /// Its clock.
    pub clock: &'a Clock,
    /// The record of the run of its facts; None where it does not read.
    pub record: Option<&'a RunRecordOwned>,
    /// What each of its runs holds, in the order its lane shows them.
    pub runs: &'a [RunFigures],
    /// What the Time section says the track covers ([TimeFacts::span](super::time::TimeFacts::span)); None for a lane
    /// that shows one run of it, whose length is that of [Self::runs].
    pub covers: Option<TickSpan>,
    /// What the store says of its state.
    pub status: &'a StoreFacts,
    /// Its holes, in order of start.
    pub holes: &'a [Hole],
    /// Its item type; None for numbers and bytes, and where no definition is at hand.
    pub tree: Option<&'a TypeTree>,
    /// The names of the tracks it was made from.
    pub sources: &'a [String],
    /// The names of the tracks made from it.
    pub readers: &'a [String],
    /// The numbers its summaries give.
    pub measured: Measured,
}

/// The numbers of a track that take a read of its summaries or times.
#[derive(Debug, Clone, Copy, Default)]
pub struct Measured {
    /// The mean length of an events track's spans.
    pub mean_length: Option<FloatSecs>,
    /// The lowest and the highest value of a series, in its unit.
    pub extents: Option<(f64, f64)>,
    /// The mean of a grid's cells.
    pub mean: Option<GridMean>,
}

/// A track's overview.
#[derive(Debug, Clone, PartialEq)]
pub struct Overview {
    /// The track's name.
    pub title: String,
    /// What it is, under its name: `events · Burst`.
    pub line: String,
    /// The state its header names.
    pub state: TrackState,
    /// Its three numbers.
    pub numbers: [Number; 3],
    /// A line per section, in order.
    pub lines: Vec<Line>,
    /// What the file does not hold, a sentence each.
    pub absent: Vec<String>,
    /// A short fact per section, in the order of [Section::ALL].
    facts: [String; Section::ALL.len()],
}

/// The state an overview's header names: the first of these that holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrackState {
    /// Some of its data does not read.
    Damaged,
    /// An input or a setting it was computed from changed since.
    Stale,
    /// A run of it is being written.
    Live,
    /// It holds nothing.
    Empty,
    /// Its runs are finished.
    Closed,
}

/// One of an overview's three numbers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Number {
    /// The number; [UNKNOWN] where it is not known.
    pub value: String,
    /// Its unit; empty for none.
    pub unit: String,
    /// What it counts or measures.
    pub caption: String,
}

/// A line of an overview: what one section says in short. A click opens the section.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Line {
    /// The section it opens.
    pub section: Section,
    /// Its name.
    pub name: &'static str,
    /// The names of the item type's parts, drawn as badges.
    pub badges: Vec<String>,
    /// The part of the run's bytes that is the track's, 0 to 1.
    pub share: Option<f32>,
    /// What it says first.
    pub value: String,
    /// What it says after that, dimmed.
    pub note: String,
    /// What is wrong there; empty for nothing.
    pub trouble: String,
}

impl Overview {
    /// What section `s` holds in a few words, for the inspector's rail: `6 fields`, `31.8 kB, 1 chunk`.
    pub fn fact(&self, s: Section) -> &str {
        let at = Section::ALL.iter().position(|x| *x == s);
        at.and_then(|i| self.facts.get(i)).map_or("", String::as_str)
    }

    /// The line named `name`.
    pub fn named(&self, name: &str) -> Option<&Line> {
        self.lines.iter().find(|l| l.name == name)
    }
}

impl TrackState {
    /// Its word in the header.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Damaged => "damaged",
            Self::Stale => "stale",
            Self::Live => "being written",
            Self::Empty => "empty",
            Self::Closed => "closed",
        }
    }

    /// What its word means, for the pointer resting on it.
    pub const fn meaning(self) -> &'static str {
        match self {
            Self::Damaged => "Some of its data does not read",
            Self::Stale => "An input or a setting it was computed from changed since",
            Self::Live => "A run of it is being written",
            Self::Empty => "It holds nothing",
            Self::Closed => "Written to its end and current",
        }
    }
}

impl Number {
    fn new(value: impl Into<String>, unit: impl Into<String>, caption: impl Into<String>) -> Self {
        Self { value: value.into(), unit: unit.into(), caption: caption.into() }
    }

    /// A `text` that ends with its unit, taken apart at the last space.
    fn split(text: &str, caption: impl Into<String>) -> Self {
        match text.trim().rsplit_once(char::is_whitespace) {
            Some((value, unit)) => Self::new(value, unit, caption),
            None => Self::new(text.trim(), "", caption),
        }
    }
}

/// How long `ticks` ticks of `clock` are; none on a clock that counts places.
fn length_of(clock: &Clock, ticks: f64) -> Option<FloatSecs> {
    let (num, den) = clock.ticks_per_second()?.parts();
    Some(FloatSecs::of(ticks * den as f64 / num as f64))
}

/// What a track's runs hold together.
struct Totals {
    items: u64,
    /// From the first item to the latest end: a series' last sample lasts one period.
    span: Option<(Tick, Tick)>,
    bytes: TrackBytes,
    /// The bytes on disk of its runs, every track of them.
    runs_disk: Option<u64>,
    chunks: Option<u64>,
    live: bool,
}

impl Totals {
    fn of(def: &TrackDefOwned, runs: &[RunFigures]) -> Self {
        let end = runs.iter().filter_map(|r| r.end).max();
        Self {
            items: runs.iter().map(|r| r.items).sum(),
            span: runs.iter().filter_map(|r| r.first).min().zip(end.map(|t| end_after(&def.kind, t))),
            bytes: runs.iter().map(|r| r.bytes).fold(TrackBytes::default(), TrackBytes::plus),
            runs_disk: runs.iter().map(|r| r.run_bytes.and_then(|b| b.disk)).sum(),
            chunks: runs.iter().map(|r| r.chunks).sum(),
            live: runs.iter().any(|r| r.live),
        }
    }

    /// How long it lasts on `clock`.
    fn length(&self, clock: &Clock) -> Option<FloatSecs> {
        let (a, b) = self.span?;
        let ticks = i128::from(b.0) - i128::from(a.0);
        (ticks > 0).then(|| length_of(clock, ticks as f64)).flatten()
    }

    fn size(&self) -> Size {
        Size(self.bytes.disk.unwrap_or_else(|| self.bytes.ram()))
    }
}

/// The overview of a track.
pub fn overview(input: &OverviewInput<'_>) -> Overview {
    let totals = Totals::of(input.def, input.runs);
    let mut absent = Vec::new();
    let mut lines = vec![
        type_line(input, &mut absent),
        storage_line(input, &totals),
        made_from_line(input, &mut absent),
    ];
    if !input.readers.is_empty() {
        lines.push(Line {
            section: Section::MadeFrom,
            name: "Read by",
            value: names_text(input.readers),
            ..Line::default()
        });
    }
    lines.push(time_line(input, &totals));
    Overview {
        title: input.facts.display.clone(),
        line: format!("{} · {}", kind_name(input.def), items_text(input.def)),
        state: state_of(input, &totals),
        numbers: numbers(input, &totals),
        lines,
        absent,
        facts: Section::ALL.map(|s| fact(s, input, &totals)),
    }
}

/// The holes of `holes` whose data does not read.
fn damaged(holes: &[Hole]) -> impl Iterator<Item = &Hole> {
    holes.iter().filter(|h| HoleKind::of(&h.why) == HoleKind::Damaged)
}

fn state_of(input: &OverviewInput<'_>, totals: &Totals) -> TrackState {
    if damaged(input.holes).next().is_some() {
        TrackState::Damaged
    } else if !input.status.stale.is_empty() {
        TrackState::Stale
    } else if totals.live || input.status.live {
        TrackState::Live
    } else if totals.items == 0 {
        TrackState::Empty
    } else {
        TrackState::Closed
    }
}

/// `n` of `one`, `many` of them otherwise: `1 chunk`, `17 chunks`.
fn count(n: u64, one: &str, many: &str) -> String {
    format!("{} {}", group_digits(n), if n == 1 { one } else { many })
}

/// The first [NAMES_MAX] of `names`, and how many more there are.
fn names_text(names: &[String]) -> String {
    let named = names.get(..NAMES_MAX).unwrap_or(names).join(", ");
    match more_text(names.len()) {
        Some(more) => format!("{named} {more}"),
        None => named,
    }
}

/// How many of `n` names a line leaves to its section: `and 1 088 more`; None where it names them all.
fn more_text(n: usize) -> Option<String> {
    let more = n.saturating_sub(NAMES_MAX);
    (more > 0).then(|| format!("and {} more", group_digits(more as u64)))
}

/// The last name of type path `path`.
fn last_name(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path)
}

/// The symbol of unit type `unit`: exact_units' for a name it knows, else the name itself.
fn unit_symbol(unit: Option<&TypeRefOwned>) -> String {
    unit.map_or_else(String::new, eventfull_field::unit_symbol)
}

/// What a track's items are, in a few words: `Burst`, `i16`, `frequency × time · i16 dB`.
fn items_text(def: &TrackDefOwned) -> String {
    let items = match &def.items {
        ItemsOwned::Numbers { element, unit } => format!("{element} {}", unit_symbol(unit.as_ref())).trim_end().to_owned(),
        ItemsOwned::ShrinkWrap(t) | ItemsOwned::WireWeaver { item: Some(t), .. } => last_name(&t.path).to_owned(),
        _ => super::words::item_type_name(def),
    };
    match &def.kind {
        TrackKindOwned::Series(g) if !g.axes.is_empty() => {
            let axes: Vec<&str> = g.axes.iter().map(|a| a.name.as_str()).chain(["time"]).collect();
            format!("{} · {items}", axes.join(" × "))
        }
        _ => items,
    }
}

fn numbers(input: &OverviewInput<'_>, totals: &Totals) -> [Number; 3] {
    let items = |one: &str, many: &str| count(totals.items, one, many);
    match &input.def.kind {
        TrackKindOwned::Series(g) if !g.axes.is_empty() => {
            let rate = sample_rate(input.clock, Period::new(g.period)).unwrap_or_default();
            let unit = match &input.def.items {
                ItemsOwned::Numbers { unit, .. } => unit_symbol(unit.as_ref()),
                _ => String::new(),
            };
            [
                Number::split(&rate, items("time step", "time steps")),
                cells_number(&g.axes),
                mean_number(input.measured.mean, &unit),
            ]
        }
        TrackKindOwned::Series(g) => {
            let rate = sample_rate(input.clock, Period::new(g.period)).unwrap_or_default();
            let channels = u64::from(g.channels.0);
            [
                Number::split(&rate, items("sample", "samples")),
                magnitude_number(input, g.scale.to_f64()),
                Number::new(group_digits(channels), "", if channels == 1 { "channel" } else { "channels" }),
            ]
        }
        _ => [
            Number::new(group_digits(totals.items), "", if totals.items == 1 { "item" } else { "items" }),
            rate_number(input, totals),
            length_number(input, totals),
        ],
    }
}

/// Items a second over the whole track.
fn rate_number(input: &OverviewInput<'_>, totals: &Totals) -> Number {
    let value = totals.length(input.clock).filter(|_| totals.items > 1).map_or_else(
        || UNKNOWN.to_owned(),
        |s| {
            let rate = totals.items as f64 / s.get();
            if rate >= 1_000.0 {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "a positive count over a positive time"
                )]
                let whole = rate.round() as u64;
                group_digits(whole)
            } else {
                number_text(rate, "")
            }
        },
    );
    Number::new(value, "/s", "on average")
}

/// The mean length of items that have one, else how many fields an item has, else the chunks.
fn length_number(input: &OverviewInput<'_>, totals: &Totals) -> Number {
    let spans = matches!(&input.def.kind, TrackKindOwned::Events(e) if matches!(e.ends, Ends::Spans));
    match input.measured.mean_length {
        Some(mean) if mean.get() > 0.0 => return Number::split(&duration(mean).to_string(), "mean length"),
        // not read yet
        None if spans && totals.items <= MEAN_ITEMS_MAX => return Number::new(UNKNOWN, "", "mean length"),
        _ => {}
    }
    match (input.tree.and_then(parts_of), totals.chunks) {
        (Some((n, one, many)), _) => Number::new(group_digits(n.len() as u64), "", if n.len() == 1 { one } else { many }),
        (None, Some(n)) => Number::new(group_digits(n), "", if n == 1 { "chunk" } else { "chunks" }),
        (None, None) => Number::new(UNKNOWN, "", "chunks"),
    }
}

/// `line` with what is in an item of type `tree`: the names of its parts, else the type's own.
fn tree_line(tree: &TypeTree, line: Line) -> Line {
    match parts_of(tree) {
        Some((names, ..)) if !names.is_empty() => Line {
            note: more_text(names.len()).unwrap_or_default(),
            badges: names.into_iter().take(NAMES_MAX).map(str::to_owned).collect(),
            ..line
        },
        _ => Line { value: tree.root.name.clone(), ..line },
    }
}

/// The names of the parts of an item, and what one and many are called; None for a type without named parts.
fn parts_of(tree: &TypeTree) -> Option<(Vec<&str>, &'static str, &'static str)> {
    match &tree.root.shape {
        Shape::Struct { fields } => Some((fields.iter().map(|f| f.name.as_str()).collect(), "field", "fields")),
        Shape::Enum { variants } => Some((variants.iter().map(|v| v.name.as_str()).collect(), "variant", "variants")),
        _ => None,
    }
}

/// `v` to three digits, with `unit`.
fn number_text(v: f64, unit: &str) -> String {
    let unit = DisplayUnit::new(unit, None);
    LaneDigits::of_value(v, NUMBER_DIGITS, unit).value_text(v, unit).trim().to_owned()
}

/// The value furthest from zero, beside the largest one the numbers can hold where that is 1.
fn magnitude_number(input: &OverviewInput<'_>, scale: f64) -> Number {
    let (unit, full) = match &input.def.items {
        ItemsOwned::Numbers { element, unit } => (unit_symbol(unit.as_ref()), full_scale(*element).map(|f| f * scale)),
        _ => (String::new(), None),
    };
    let one = unit.is_empty() && full.is_some_and(|f| (f - 1.0).abs() < 1e-9);
    let caption = if one { "largest magnitude, of 1" } else { "largest magnitude" };
    let Some((lo, hi)) = input.measured.extents.filter(|(lo, hi)| lo.is_finite() && hi.is_finite()) else {
        return Number::new(UNKNOWN, unit, caption);
    };
    let v = if lo.abs() > hi.abs() { lo.abs() } else { hi.abs() };
    // three decimals show a level under 0.1 as less than it is, and one under 0.0005 as none
    if one && (v == 0.0 || v >= 0.1) {
        return Number::new(format!("{v:.3}"), "", caption);
    }
    number_of(v, &unit, caption)
}

/// `v` as a number, its unit apart.
fn number_of(v: f64, unit: &str, caption: &str) -> Number {
    if unit.is_empty() {
        Number::new(number_text(v, unit), "", caption)
    } else {
        Number::split(&number_text(v, unit), caption)
    }
}

/// The largest magnitude a signed integer element holds; None for the others.
fn full_scale(e: ElementDesc) -> Option<f64> {
    (e.signed && e.exponent_bits == 0 && e.bits > 0).then(|| f64::from(e.bits - 1).exp2())
}

/// How many cells a time step has, and what one axis covers.
fn cells_number(axes: &[FixedAxisOwned]) -> Number {
    let cells: Vec<String> = axes.iter().map(|a| group_digits(u64::from(a.extent.0))).collect();
    let caption = match axes {
        [a] => axis_range(a).map_or_else(|| a.name.clone(), |r| format!("{}, {r}", a.name)),
        _ => axes.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(" × "),
    };
    Number::new(cells.join(" × "), "", caption)
}

/// From an axis' first coordinate to its last: `0 to 96 kHz`.
fn axis_range(a: &FixedAxisOwned) -> Option<String> {
    let unit = unit_symbol(a.unit.as_ref());
    let scale = a.scale.to_f64();
    let (first, last) = match &a.coords {
        AxisCoordsOwned::Regular { origin, step } => {
            let first = *origin as f64;
            (first, first + *step as f64 * f64::from(a.extent.0.saturating_sub(1)))
        }
        AxisCoordsOwned::Listed(v) => (*v.first()? as f64, *v.last()? as f64),
        AxisCoordsOwned::Unknown(_) => return None,
    };
    let (first, last) = (first * scale, last * scale);
    let from = if first == 0.0 { "0".to_owned() } else { number_text(first, &unit) };
    Some(format!("{from} to {}", worth_or(last, &unit)))
}

/// `v` with `unit`, without decimals that are zero.
fn worth_or(v: f64, unit: &str) -> String {
    let text = number_text(v, unit);
    let (number, unit) = text.split_once(char::is_whitespace).unwrap_or((&text, ""));
    let number = if number.contains('.') {
        number.trim_end_matches('0').trim_end_matches('.')
    } else {
        number
    };
    format!("{number} {unit}").trim_end().to_owned()
}

fn mean_number(mean: Option<GridMean>, unit: &str) -> Number {
    // a grid may hold cells that are no number
    match mean.filter(|m| m.value.is_finite()) {
        Some(m) if m.whole => number_of(m.value, unit, "mean of all cells"),
        Some(m) => number_of(m.value, unit, "mean of the cells in summaries"),
        None => Number::new(UNKNOWN, unit, "mean of all cells"),
    }
}

fn type_line(input: &OverviewInput<'_>, absent: &mut Vec<String>) -> Line {
    let line = Line { section: Section::Type, name: "Type", ..Line::default() };
    match &input.def.items {
        ItemsOwned::Numbers { element, unit } => {
            let symbol = unit_symbol(unit.as_ref());
            let note = match (&input.def.kind, symbol.is_empty()) {
                (_, true) => "no unit in the track".to_owned(),
                (TrackKindOwned::Series(g), false) if element.exponent_bits == 0 => {
                    format!("in steps of {}", worth_text(g.scale, DisplayUnit::new(&symbol, None)))
                }
                (_, false) => format!("in {symbol}"),
            };
            Line { value: element.to_string(), note, ..line }
        }
        ItemsOwned::ShrinkWrap(t) | ItemsOwned::WireWeaver { item: Some(t), .. } => {
            let Some(tree) = input.tree else {
                absent.push(format!("The file does not hold the definition of {}.", type_name(t)));
                return Line { value: last_name(&t.path).to_owned(), ..line };
            };
            tree_line(tree, line)
        }
        // told by its path
        ItemsOwned::WireWeaver { .. } if let Some(tree) = input.tree => tree_line(tree, line),
        _ => Line { value: super::words::item_type_name(input.def), ..line },
    }
}

fn storage_line(input: &OverviewInput<'_>, totals: &Totals) -> Line {
    let share = totals.bytes.disk.zip(totals.runs_disk).filter(|(_, all)| *all > 0);
    let mut note: Vec<String> = Vec::new();
    if totals.bytes.disk.is_none() {
        note.push("in memory only".to_owned());
    } else {
        // the size counts the files alone
        let n = input.runs.iter().filter(|r| r.items > 0 && r.bytes.disk.is_none()).count() as u64;
        note.extend((n > 0).then(|| format!("{} in memory only", count(n, "run", "runs"))));
    }
    note.extend(totals.chunks.map(|n| count(n, "chunk", "chunks")));
    if input.runs.len() > 1 {
        note.push(count(input.runs.len() as u64, "run", "runs"));
    }
    let mut bad = damaged(input.holes);
    let trouble = bad.next().map_or_else(String::new, |h| match bad.count() {
        0 => why_text(&h.why),
        more => format!("{} places do not read; the first: {}", more + 1, why_text(&h.why)),
    });
    Line {
        section: Section::Storage,
        name: "Storage",
        #[expect(clippy::cast_possible_truncation, reason = "a share from 0 to 1, drawn")]
        share: share.map(|(own, all)| (own as f64 / all as f64).clamp(0.0, 1.0) as f32),
        value: totals.size().label(NUMBER_DIGITS).to_string(),
        note: note.join(", "),
        trouble,
        ..Line::default()
    }
}

fn made_from_line(input: &OverviewInput<'_>, absent: &mut Vec<String>) -> Line {
    let by = input.record.map(|r| {
        let v = &r.producer.version.version;
        format!("by {} {}.{}.{}", r.producer.id, v.major.0, v.minor.0, v.patch.0)
    });
    if by.is_none() {
        absent.push("The record of its run does not read, so who wrote it is not known.".to_owned());
    }
    let mut note = by.unwrap_or_default();
    if input.sources.is_empty() && !note.is_empty() {
        note.push_str(", no input");
    }
    let trouble = if input.status.stale.is_empty() {
        String::new()
    } else {
        stale_text(&input.status.stale)
    };
    Line {
        section: Section::MadeFrom,
        name: "Made from",
        value: if input.record.is_none() && input.sources.is_empty() {
            UNKNOWN.to_owned()
        } else {
            names_text(input.sources)
        },
        note,
        trouble,
        ..Line::default()
    }
}

/// Tick `t` of `clock`: a date on a clock that counts from the Unix epoch, else the time from its start.
fn time_of(clock: &Clock, t: Tick) -> String {
    if clock.origin() == ClockOrigin::UnixEpoch {
        clock_time(clock, t, None).to_string()
    } else {
        duration_on(clock, i128::from(t.0)).to_string()
    }
}

/// The ticks the track's length and its Time line are of.
fn covers(input: &OverviewInput<'_>, totals: &Totals) -> Option<TickSpan> {
    input.covers.or_else(|| totals.span.and_then(|(a, b)| TickSpan::new(a, b)))
}

fn time_line(input: &OverviewInput<'_>, totals: &Totals) -> Line {
    let value = covers(input, totals).map_or_else(
        || UNKNOWN.to_owned(),
        |s| {
            let (a, b) = (s.start(), s.end());
            let from = if a.0 == 0 { "0".to_owned() } else { time_of(input.clock, a) };
            format!("{from} to {}", time_of(input.clock, b))
        },
    );
    let tick = duration_on(input.clock, 1);
    Line {
        section: Section::Time,
        name: "Time",
        value,
        note: format!("clock “{}”, {tick} a tick, {}", input.clock.label(), gaps_text(input.holes)),
        ..Line::default()
    }
}

/// A track's holes by kind: `no gaps`, `gap in 2 places`.
fn gaps_text(holes: &[Hole]) -> String {
    let kinds = HoleKind::ALL.into_iter().filter_map(|k| {
        let n = holes.iter().filter(|h| HoleKind::of(&h.why) == k).count() as u64;
        let title = k.title();
        let first = title.get(..1).unwrap_or_default().to_lowercase();
        (n > 0).then(|| format!("{first}{} in {}", title.get(1..).unwrap_or_default(), count(n, "place", "places")))
    });
    let text = kinds.collect::<Vec<_>>().join(", ");
    if text.is_empty() { "no gaps".to_owned() } else { text }
}

fn fact(section: Section, input: &OverviewInput<'_>, totals: &Totals) -> String {
    let def = input.def;
    let long = covers(input, totals).map(|s| length_text(input.clock, s));
    let long = long.filter(|l| !l.is_empty()).unwrap_or_else(|| UNKNOWN.to_owned());
    match section {
        Section::Overview => match &def.kind {
            TrackKindOwned::Series(_) => long,
            _ => count(totals.items, "item", "items"),
        },
        Section::Contents => match &def.kind {
            TrackKindOwned::Series(g) if !g.axes.is_empty() => {
                let cells = g.axes.iter().map(|a| u64::from(a.extent.0)).product::<u64>();
                count(totals.items.saturating_mul(cells), "cell", "cells")
            }
            TrackKindOwned::Series(_) => count(totals.items, "sample", "samples"),
            _ => match input.tree.and_then(parts_of) {
                Some((names, one, many)) => count(names.len() as u64, one, many),
                None => count(totals.items, "item", "items"),
            },
        },
        Section::Type => type_fact(def),
        Section::Storage => {
            let size = totals.size().label(NUMBER_DIGITS).to_string();
            totals.chunks.map_or_else(|| size.clone(), |n| format!("{size}, {}", count(n, "chunk", "chunks")))
        }
        Section::MadeFrom => {
            let inputs = match input.sources.len() as u64 {
                0 => "no input".to_owned(),
                n => count(n, "input", "inputs"),
            };
            match input.readers.len() as u64 {
                0 => inputs,
                n => format!("{inputs}, {}", count(n, "reader", "readers")),
            }
        }
        Section::Time => format!("{long}, {}", gaps_text(input.holes)),
    }
}

/// A track's item type for the rail: `Burst, wire w4.15`, `i16, 1 channel`, `i16 dB, 1 axis`.
fn type_fact(def: &TrackDefOwned) -> String {
    match (&def.kind, &def.items) {
        (TrackKindOwned::Series(g), ItemsOwned::Numbers { element, unit }) => {
            let shape = if g.axes.is_empty() {
                count(u64::from(g.channels.0), "channel", "channels")
            } else {
                count(g.axes.len() as u64, "axis", "axes")
            };
            format!("{} {}", element, unit_symbol(unit.as_ref())).trim_end().to_owned() + ", " + &shape
        }
        (_, ItemsOwned::ShrinkWrap(t) | ItemsOwned::WireWeaver { item: Some(t), .. }) => match &t.wire {
            Some(w) => format!("{}, wire {w}", last_name(&t.path)),
            None => last_name(&t.path).to_owned(),
        },
        _ => super::words::item_type_name(def),
    }
}

/// Where a track's picture is drawn: its lane laid out over all of its time, with a few times under it.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    /// From the track's first item to its end.
    pub window: Window,
    /// The axis its lane is laid out over: [Self::window], no idle time folded.
    pub axis: TimeAxis,
    /// The times under it, from the start; the first is 0 and the last the track's length.
    pub ticks: Vec<PictureTick>,
}

/// A time under a [Picture].
#[derive(Debug, Clone, PartialEq)]
pub struct PictureTick {
    /// Its point along the axis.
    pub along: f64,
    /// Its text.
    pub text: String,
}

impl Picture {
    /// The picture of a track of `def` on `clock` whose runs hold `runs`, `len_px` points wide; None for a track
    /// without an item. A track of one instant shows a second around it.
    pub fn of(def: &TrackDefOwned, clock: &Clock, runs: &[RunFigures], len_px: f64) -> Option<Self> {
        let (a, b) = Totals::of(def, runs).span?;
        // an instant at the end has no length: a little room lets its mark show
        let ticks = (i128::from(b.0) - i128::from(a.0)).max(0);
        let room = i64::try_from(ticks / 200).unwrap_or(i64::MAX);
        let window = if ticks == 0 {
            Window::new(AxisAnchor::new(clock.key(), a), FloatSecs::of(-0.5), FloatSecs::of(1.0))
        } else {
            Window::of_ticks(clock, TickSpan::new(a, Tick(b.0.saturating_add(room)))?)
        }
        .ok()?;
        let axis = TimeAxis::new(clock, window, Viewport::new(len_px)?, NO_SPANS, IdleMode::TrueTime).ok()?;
        let ticks = if ticks == 0 {
            vec![PictureTick { along: len_px / 2.0, text: time_of(clock, a) }]
        } else {
            times_under(length_of(clock, ticks as f64)?, len_px)
        };
        Some(Self { window, axis, ticks })
    }
}

/// The times under a picture of a track as long as `length`.
fn times_under(length: FloatSecs, len_px: f64) -> Vec<PictureTick> {
    let mut out = vec![PictureTick { along: 0.0, text: "0 s".to_owned() }];
    let most = (len_px / PICTURE_TICK_PX).floor().max(1.0);
    let (secs, step) = (length.get(), round_step(length, most).get());
    let inner = (1..=most as usize)
        .map(|k| k as f64 * step)
        .take_while(|t| *t <= secs * (1.0 - END_CLEAR_PX / len_px));
    out.extend(inner.map(|t| PictureTick {
        along: t / secs * len_px,
        text: duration(FloatSecs::of(t)).to_string(),
    }));
    out.push(PictureTick { along: len_px, text: duration(length).to_string() });
    out
}

/// The smallest round step that gives at most `most` ticks within `length`.
fn round_step(length: FloatSecs, most: f64) -> FloatSecs {
    /// Round steps from a minute to a day, in seconds.
    const CLOCK_STEPS: [f64; 13] = [
        60.0, 120.0, 300.0, 600.0, 900.0, 1_800.0, 3_600.0, 7_200.0, 10_800.0, 21_600.0, 43_200.0, 86_400.0, 172_800.0,
    ];
    let least = length.get() / (most + 1.0);
    if least > 30.0
        && let Some(s) = CLOCK_STEPS.into_iter().find(|s| *s > least)
    {
        return FloatSecs::of(s);
    }
    let days = if least > 30.0 { 86_400.0 } else { 1.0 };
    let decade = 10f64.powf((least / days).log10().floor()) * days;
    let step = [1.0, 2.0, 5.0, 10.0].into_iter().map(|m| m * decade).find(|s| *s > least).unwrap_or(decade * 10.0);
    FloatSecs::of(step)
}

/// The mean length of an events track's spans, read a step at a time so that no frame waits for it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeanLength {
    items: u64,
    ticks: f64,
    /// The layer and the item the next step starts at.
    at: (usize, u64),
    done: bool,
}

impl MeanLength {
    /// Reads the next [MEAN_STEP_ITEMS] items at most of `layers`: each layer's reads and the items it shows. An
    /// item with no time on the track's clock does not count. The same layers every step.
    pub fn step(&mut self, layers: &[(LayerReads<'_, '_>, Range<u64>)]) -> Result<(), StoreError> {
        let total: u64 = layers.iter().map(|(_, own)| own.end.saturating_sub(own.start)).sum();
        if total > MEAN_ITEMS_MAX {
            self.done = true;
            return Ok(());
        }
        let mut left = MEAN_STEP_ITEMS;
        while let Some((reads, own)) = layers.get(self.at.0) {
            let from = self.at.1.max(own.start);
            let to = own.end.min(from.saturating_add(left));
            for t in reads.iter_times(from..to)? {
                let (_, Some(t)) = t? else { continue };
                self.ticks += (i128::from(t.end) - i128::from(t.start)) as f64;
                self.items += 1;
            }
            left -= to.saturating_sub(from);
            self.at = if to >= own.end { (self.at.0 + 1, 0) } else { (self.at.0, to) };
            if left == 0 {
                break;
            }
        }
        self.done = self.at.0 >= layers.len();
        Ok(())
    }

    /// Whether every item is read, or there are more than [MEAN_ITEMS_MAX].
    pub fn done(&self) -> bool {
        self.done
    }

    /// The mean on `clock` once every item is read.
    pub fn mean(&self, clock: &Clock) -> Option<FloatSecs> {
        (self.done && self.items > 0).then(|| length_of(clock, self.ticks / self.items as f64)).flatten()
    }
}

/// The mean of a grid's cells.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridMean {
    /// The mean, in the unit of the cells.
    pub value: f64,
    /// Whether every cell is in it: the newest time steps may be in no summary yet, and a block may not read.
    pub whole: bool,
}

/// What [grid_mean] read.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GridMeanRead {
    /// The mean; None where the summaries hold no cell, or the cells are not single numbers.
    pub mean: Option<GridMean>,
    /// The first summary block that does not read.
    pub damage: Option<Damage>,
}

/// The mean of the cells of grid `index` of `chain`, from its summaries alone, the coarsest that hold each time step.
pub fn grid_mean<P: PieceSources>(chain: &ChainReader<P>, index: &GridIndex) -> Result<GridMeanRead, StoreError> {
    let shape = index.shape();
    if shape.lanes != 1 {
        return Ok(GridMeanRead::default());
    }
    let mut damage = None;
    let cells: Vec<Range<u32>> = shape.axes.iter().map(|a| 0..a.extent.0).collect();
    let steps = index.items();
    let mut levels: Vec<u8> = index.summary_levels().map(|(level, _)| level).collect();
    levels.sort_unstable();
    let (mut from, mut sum, mut read) = (steps.start, 0.0, 0.0);
    for level in levels.into_iter().rev() {
        let end = index.whole_end(GridBlocks::Nodes(level));
        let (Some(a), Some(b)) = (index.tick_of(from), end.checked_sub(1).and_then(|i| index.tick_of(i))) else {
            continue;
        };
        if end <= from {
            continue;
        }
        let visit = chain.grid_nodes(index, a..b.saturating_add(1), &cells, level, |n| {
            if n.first_item < from || n.first_item >= end {
                return;
            }
            let Some(c) = n.stats.channels.first() else { return };
            let of_tile = n.cells.iter().map(|r| f64::from(r.end - r.start)).product::<f64>();
            sum += c.sum[0] * n.stats.scale.to_f64();
            read += of_tile * n.items as f64;
        })?;
        if let Some(StoreError::Damaged(d)) = visit.first_unread {
            damage.get_or_insert(d);
        }
        from = end;
    }
    let all = cells.iter().map(|r| f64::from(r.end)).product::<f64>() * (steps.end - steps.start) as f64;
    let mean = (read > 0.0).then(|| GridMean { value: sum / read, whole: read >= all });
    Ok(GridMeanRead { mean, damage })
}
