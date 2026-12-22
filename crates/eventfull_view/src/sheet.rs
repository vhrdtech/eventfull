//! A sheet: a title, a line under it and groups of named rows, what a lane's info window shows of its track (TL-143).
//!
//! [track_sheet] writes a track's sheet from its definition, its clock, its run's record and what each run of it
//! holds ([RunFigures]): the kind and the item type, the clock and the units, the items and their span, the size of
//! its chunks, where its items come from, the runs and who wrote them. A host adds its own rows ([Sheet::group]).

use eventfull_core::{RunId, RunRecordOwned};
use eventfull_store::{TrackBytes, TrackFacts};
use eventfull_time::{Clock, Tick};
use ww_tape::{Ends, ItemsOwned, TrackDefOwned, TrackKindOwned, TypeRefOwned};

use crate::card::{Mark, Row, Size, size_fill_permille};
use crate::digits::group_digits;
use crate::time_text::clock_time;

/// The heading of a track's sheet over where its items come from ([TrackFacts::origin]).
pub const ORIGIN_GROUP: &str = "Origin";

/// Where a track's items come from in one line, its producer's rows in order (`serial: 0042 · firmware: 0.5.0`); none
/// when it gave none.
pub fn origin_line(facts: &TrackFacts) -> Option<String> {
    let rows: Vec<String> = facts.origin.iter().map(|(name, value)| format!("{name}: {value}")).collect();
    (!rows.is_empty()).then(|| rows.join(" · "))
}

/// A titled block of grouped rows, name and value.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Sheet {
    /// What it is about: a track's name.
    pub title: String,
    /// One line under the title: a track's kind and item type.
    pub line: String,
    /// Its groups, in order.
    pub groups: Vec<SheetGroup>,
}

/// A group of a [Sheet]'s rows under a heading.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SheetGroup {
    /// Its heading.
    pub name: String,
    /// Its rows, in order.
    pub rows: Vec<SheetRow>,
}

/// A row of a [SheetGroup]: name and value, the value's unit and its mark.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SheetRow {
    /// Its name.
    pub name: String,
    /// Its value.
    pub value: String,
    /// The value's unit; empty for none.
    pub unit: String,
    /// What it shows beside its value.
    pub mark: Mark,
}

impl Sheet {
    /// The group named `name`, added at the end when the sheet has none of that name.
    ///
    /// # Panics
    ///
    /// Never: the group is found or added.
    pub fn group(&mut self, name: &str) -> &mut SheetGroup {
        let at = self.groups.iter().position(|g| g.name == name).unwrap_or_else(|| {
            self.groups.push(SheetGroup { name: name.to_owned(), rows: Vec::new() });
            self.groups.len() - 1
        });
        self.groups.get_mut(at).expect("the group found or just added")
    }

    /// The value of row `name` of group `group`; None when it has none.
    pub fn value(&self, group: &str, name: &str) -> Option<&str> {
        let g = self.groups.iter().find(|g| g.name == group)?;
        g.rows.iter().find(|r| r.name == name).map(|r| r.value.as_str())
    }

    /// Its rows as a card draws them, each group's first under the group's heading.
    pub fn rows(&self) -> impl Iterator<Item = Row<'_>> + '_ {
        self.groups.iter().flat_map(|g| {
            g.rows.iter().enumerate().map(move |(at, r)| Row {
                heading: (at == 0).then_some(g.name.as_str()),
                name: &r.name,
                value: &r.value,
                unit: &r.unit,
                mark: r.mark,
            })
        })
    }
}

impl SheetGroup {
    /// Adds the row `name` with `value`.
    pub fn row(&mut self, name: &str, value: impl Into<String>) -> &mut Self {
        self.rows.push(SheetRow {
            name: name.to_owned(),
            value: value.into(),
            ..SheetRow::default()
        });
        self
    }

    /// Adds the row `name` with `value` in `unit`, `mark` beside it.
    pub fn measure(&mut self, name: &str, (value, unit): (impl Into<String>, &str), mark: Mark) -> &mut Self {
        self.rows.push(SheetRow {
            name: name.to_owned(),
            value: value.into(),
            unit: unit.to_owned(),
            mark,
        });
        self
    }
}

/// What one run holds of a track, as its lane reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunFigures {
    /// The run.
    pub run: RunId,
    /// Whether it is being written.
    pub live: bool,
    /// Items or samples it shows of the track.
    pub items: u64,
    /// The first item's start or sample's tick shown; None when it shows none.
    pub first: Option<Tick>,
    /// The last one's.
    pub last: Option<Tick>,
    /// Its chunks of the track; None where the reads do not say.
    pub chunks: Option<u64>,
    /// What the track takes of the run: in memory, by what holds it, and in the run's file (TL-169).
    pub bytes: TrackBytes,
    /// What the whole run takes, every track of it; None where the run is not read.
    pub run_bytes: Option<TrackBytes>,
}

/// What [track_sheet] writes a track's sheet from.
#[derive(Debug, Clone, Copy)]
pub struct TrackSheetInput<'a> {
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
}

/// What a track carries in a few words, from its definition: `packets`, `keys`, `events`, `series`, `bytes`.
pub fn kind_name(def: &TrackDefOwned) -> &'static str {
    let core = |path: &str| matches!(&def.items, ItemsOwned::ShrinkWrap(t) if is_core(t) && t.path == path);
    match &def.kind {
        TrackKindOwned::Events(_) if core(eventfull_core::PACKET_PATH) => "packets",
        TrackKindOwned::Events(_) if core(eventfull_core::KEY_PATH) => "keys",
        TrackKindOwned::Events(_) => "events",
        // a series with axes beside time: a spectrogram, an image stream
        TrackKindOwned::Series(g) if !g.axes.is_empty() => "grid",
        TrackKindOwned::Series(_) => "series",
        TrackKindOwned::Bytes => "bytes",
        // a kind of a later version of the contract
        TrackKindOwned::Unknown(_) => "track",
    }
}

/// The type of a track's items in a few words: `eventfull_core Packet`, `i16 in samples 1.0.0 at [3]`, `raw bytes`.
pub fn item_type_name(def: &TrackDefOwned) -> String {
    match &def.items {
        ItemsOwned::WireWeaver { api, path, item, .. } => {
            let at: Vec<String> = path.iter().map(|p| p.0.to_string()).collect();
            let v = &api.version;
            let stream = format!("{} {}.{}.{} at [{}]", api.crate_id, v.major.0, v.minor.0, v.patch.0, at.join(", "));
            match item {
                Some(t) => format!("{} in {stream}", type_name(t)),
                None => format!("the stream of {stream}"),
            }
        }
        ItemsOwned::ShrinkWrap(t) => type_name(t),
        ItemsOwned::RawBytes => "raw bytes".to_owned(),
        ItemsOwned::Numbers { element, unit } => match unit {
            Some(u) => format!("{element} as {}", type_name(u)),
            None => element.to_string(),
        },
        ItemsOwned::Foreign(f) => format!("foreign {f:?}"),
        // a kind of a later version of the contract
        ItemsOwned::Unknown(_) => "unknown".to_owned(),
    }
}

/// What a track's data is, for its lane's head: a series' rate, channels and element, `48 kS/s · 2 ch · i16`; a grid's
/// rate and cells, `100 S/s · 128 frequency`; the type of an events track's items, `Packet`. The rate is left out
/// without the track's `clock`.
pub fn facts_line(def: &TrackDefOwned, clock: Option<&Clock>) -> String {
    let mut facts = Vec::new();
    if let TrackKindOwned::Series(g) = &def.kind {
        let ratio = |(n, d): (u64, u64)| n as f64 / d as f64;
        facts.extend(clock.map(|c| rate(ratio(c.ticks_per_second().parts()) / ratio(g.period.parts()))));
        facts.extend(g.axes.iter().map(|a| format!("{} {}", group_digits(u64::from(a.extent.0)), a.name)));
        if g.axes.is_empty() {
            facts.push(format!("{} ch", g.channels.0));
        }
    }
    let last = |path: &str| path.rsplit("::").next().unwrap_or(path).to_owned();
    match &def.items {
        ItemsOwned::Numbers { element, .. } => facts.push(element.to_string()),
        ItemsOwned::ShrinkWrap(t) => facts.push(last(&t.path)),
        ItemsOwned::WireWeaver { item: Some(t), .. } => facts.push(last(&t.path)),
        ItemsOwned::RawBytes => facts.push("raw bytes".to_owned()),
        _ => {}
    }
    facts.join(" · ")
}

/// `hz` samples per second with an SI prefix, to four digits: `48 kS/s`.
fn rate(hz: f64) -> String {
    let (k, prefix) = [(1e9, "G"), (1e6, "M"), (1e3, "k"), (1.0, "")]
        .into_iter()
        .find(|(k, _)| hz >= *k)
        .unwrap_or((1.0, ""));
    let v = hz / k;
    let digits = if v < 10.0 {
        3
    } else if v < 100.0 {
        2
    } else {
        1
    };
    let text = format!("{v:.digits$}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    format!("{text} {prefix}S/s")
}

/// The sheet of a track: its kind and item type, its clock and units, its items, their span and size, its runs and
/// who wrote the run it is shown from.
pub fn track_sheet(input: &TrackSheetInput<'_>) -> Sheet {
    let TrackSheetInput { facts, def, clock, record, runs } = *input;
    let mut sheet = Sheet {
        title: facts.display.clone(),
        line: format!("{} · {}", kind_name(def), item_type_name(def)),
        groups: Vec::new(),
    };
    let track = sheet.group("Track");
    track
        .row("label", facts.label.clone())
        .row("kind", kind_text(def))
        .row("items", item_type_name(def));
    for (name, value) in &facts.dimensions {
        track.row(name, value.clone());
    }
    track.row("id", format!("{:016x}", facts.id.0)).row("number", def.number.get().to_string());
    if !facts.relations.is_empty() {
        track.row("relations", facts.relations.len().to_string());
    }
    if !facts.origin.is_empty() {
        let origin = sheet.group(ORIGIN_GROUP);
        for (name, value) in &facts.origin {
            origin.row(name, value.clone());
        }
    }
    let c = sheet.group("Clock");
    let rate = match clock.ticks_per_second().parts() {
        (n, 1) => group_digits(n),
        (n, d) => format!("{}/{}", group_digits(n), group_digits(d)),
    };
    c.row("clock", clock.label().to_owned()).row("rate", format!("{rate} ticks/s"));
    if let TrackKindOwned::Series(g) = &def.kind {
        c.row("period", format!("{} ticks", g.period));
        c.row("scale", format!("{}", g.scale));
        if let ItemsOwned::Numbers { unit: Some(u), .. } = &def.items {
            c.row("unit", type_name(u));
        }
    }
    content(&mut sheet, clock, runs, def);
    if let Some(r) = record {
        let p = &r.producer;
        let w = sheet.group("Written by");
        let v = &p.version.version;
        w.row("producer", format!("{} {}.{}.{}", p.id, v.major.0, v.minor.0, v.patch.0));
        if !p.git_sha.is_empty() {
            w.row("commit", p.git_sha.clone());
        }
        if !r.inputs.is_empty() {
            w.row("inputs", format!("{} runs read", r.inputs.len()));
        }
    }
    sheet
}

/// The groups of what the track holds: in all, and per run.
fn content(sheet: &mut Sheet, clock: &Clock, runs: &[RunFigures], def: &TrackDefOwned) {
    let unit = match &def.kind {
        TrackKindOwned::Series(g) if !g.axes.is_empty() => "time steps",
        TrackKindOwned::Series(_) => "samples",
        _ => "items",
    };
    let items: u64 = runs.iter().map(|r| r.items).sum();
    let first = runs.iter().filter_map(|r| r.first).min();
    let last = runs.iter().filter_map(|r| r.last).max();
    let bytes = runs.iter().map(|r| r.bytes).fold(TrackBytes::default(), TrackBytes::plus);
    let chunks = runs.iter().map(|r| r.chunks).sum::<Option<u64>>();
    let g = sheet.group("Content");
    g.row(unit, group_digits(items));
    if let (Some(a), Some(b)) = (first, last) {
        g.row("from", tick(clock, a)).row("to", tick(clock, b));
    }
    let bar = |b: u64| Mark::Bar { fill_permille: size_fill_permille(b) };
    let size = |b: u64| (Size(b).value().to_string(), Size(b).unit());
    g.measure("in memory", size(bytes.ram()), bar(bytes.ram()))
        .measure(&format!("{unit} in memory"), size(bytes.data_ram), Mark::None)
        .measure("summaries in memory", size(bytes.summaries_ram), Mark::None);
    match bytes.disk {
        Some(b) => g.measure("on disk", size(b), bar(b)),
        None => g.row("on disk", "none, kept in memory"),
    };
    if let Some(c) = chunks {
        g.row("chunks", group_digits(c));
    }
    let r = sheet.group("Runs");
    for f in runs {
        let state = if f.live { "being written" } else { "closed" };
        let span = match (f.first, f.last) {
            (Some(a), Some(b)) => format!(", {} to {}", tick(clock, a), tick(clock, b)),
            _ => String::new(),
        };
        let total = f.run_bytes.map_or_else(String::new, |b| match b.disk {
            Some(d) => format!("; the run: {} in memory, {} on disk", Size(b.ram()), Size(d)),
            None => format!("; the run: {} in memory", Size(b.ram())),
        });
        r.row(&run_name(f.run), format!("{state}, {} {unit}{span}{total}", group_digits(f.items)));
    }
}

/// How an events or series track keeps its items.
fn kind_text(def: &TrackDefOwned) -> String {
    match &def.kind {
        TrackKindOwned::Events(e) => {
            let ends = match e.ends {
                Ends::Instants => "instants",
                Ends::Spans => "spans",
                Ends::Unknown(_) => "items",
            };
            let flags = if e.flags { ", with flags" } else { "" };
            format!("{} of {ends}{flags}", kind_name(def))
        }
        TrackKindOwned::Series(g) if !g.axes.is_empty() => {
            let cells: Vec<String> = g.axes.iter().map(|a| format!("{} {}", group_digits(u64::from(a.extent.0)), a.name)).collect();
            format!("grid of {} cells a time step", cells.join(" × "))
        }
        TrackKindOwned::Series(g) if g.channels.0 == 1 => "series of 1 channel".to_owned(),
        TrackKindOwned::Series(g) => format!("series of {} channels", g.channels.0),
        TrackKindOwned::Bytes => "values written in parts".to_owned(),
        TrackKindOwned::Unknown(_) => "a kind this build does not know".to_owned(),
    }
}

/// Whether `t` is a type of `eventfull_core`, any version.
fn is_core(t: &TypeRefOwned) -> bool {
    t.krate.crate_id == eventfull_core::crate_version().crate_id
}

/// A type as `crate path`.
fn type_name(t: &TypeRefOwned) -> String {
    format!("{} {}", t.krate.crate_id, t.path)
}

/// A run's short name: the first bytes of its record's id in hex, and its nonce where it has one.
fn run_name(run: RunId) -> String {
    let hex: String = run
        .record
        .iter()
        .take(4)
        .flat_map(|b| [b >> 4, b & 0xf])
        .filter_map(|n| char::from_digit(u32::from(n), 16))
        .collect();
    if run.nonce == 0 {
        format!("run {hex}")
    } else {
        format!("run {hex}.{}", run.nonce)
    }
}

/// Tick `t` as `clock` writes it, else its number.
fn tick(clock: &Clock, t: Tick) -> String {
    clock_time(clock, t, None).to_string()
}
