//! The value change dump as formats of [eventfull_export_module] (CORE-232): [Vcd] for tracks of levels, [VcdSignals]
//! for banks of digital signals, with their scopes, buses, `x` and `z`.
//!
//! The file is the four-state dump of IEEE 1800-2017 section 21.7.2. A level is `0` or `1`; a level that is not
//! recorded is `x`, never the last level carried on. A track of levels has no empty values. Every signal is a
//! `$var wire 1`, `$dumpvars` holds the levels at the first time of the file, and the last time of the file is the
//! end of the span. No two signals of a file have one name. An identifier code is one printable character for each of
//! the first 94 signals and more of them from there on.
//!
//! Time 0 of the file is tick 0 of the track's clock, or the first tick when that is negative, which a comment then
//! says. The timescale is the coarsest of 1, 10 or 100 of s to fs that holds every tick exactly; where there is
//! none, one at least a thousand times finer than a tick, with times rounded to it.

mod banks;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write as _};
use std::io::Write as _;

use eventfull_export_module::api::{
    BlockOwned, COLUMNS_MAX, Clock, DataOwned, FactOwned, FilePlanOwned, FormatInfoOwned, Level, Place, Preview, RequestOwned, ShapeKind,
    ShapeOwned, Takes, TrackOwned, VerdictOwned,
};
use eventfull_export_module::settings::{DecimalSign, Group as _, OriginSettings, TimeForm, ValueSettings};
use eventfull_export_module::text::Wording;
use eventfull_export_module::{Cell, End, Files, Format, OutFile, Result, Writer, bad_block, failed, losses, unfit};

/// The signals of one dump: as many as a track of levels has.
pub const LEVEL_SIGNALS_MAX: usize = COLUMNS_MAX;

/// The printable characters of an identifier code, `!` to `~`.
const CODE_CHARS: usize = 94;

/// The scope of a track that has no source.
const SCOPE_UNNAMED: &str = "levels";

/// Femtoseconds in a second.
const FS_PER_SECOND: u128 = 1_000_000_000_000_000;

/// The largest power of ten of a timescale in femtoseconds: 100 s.
const SCALE_EXPONENT_MAX: u32 = 17;

pub use banks::VcdSignals;

/// Value change dumps.
#[derive(Debug, Clone, Copy, Default)]
pub struct Vcd;

/// The time unit of a file and the length of a tick in it.
#[derive(Debug, Clone, Copy)]
struct Timescale {
    /// The unit is `10^exponent` femtoseconds.
    exponent: u32,
    /// A tick is `num / den` units.
    num: u128,
    den: u128,
}

impl Timescale {
    fn of(clock: &Clock) -> Self {
        let tick = u128::from(clock.ticks_per_second.den) * FS_PER_SECOND;
        let per_second = u128::from(clock.ticks_per_second.num);
        // Units per tick as a fraction, for a unit of `10^exponent` fs.
        let fraction = |exponent: u32| per_second.checked_mul(10_u128.pow(exponent)).map(|den| (tick, den));
        let exact = (0..=SCALE_EXPONENT_MAX).rev().find(|e| fraction(*e).is_some_and(|(num, den)| num % den == 0));
        let fine = || {
            (0..=SCALE_EXPONENT_MAX)
                .rev()
                .find(|e| fraction(*e).and_then(|(_, den)| den.checked_mul(1000)).is_some_and(|den| den <= tick))
        };
        let exponent = exact.or_else(fine).unwrap_or(0);
        let (num, den) = fraction(exponent).unwrap_or((tick, per_second));
        Self { exponent, num, den }
    }

    /// Whether every tick is a whole number of units.
    fn is_exact(self) -> bool {
        self.num.is_multiple_of(self.den)
    }

    /// The unit, such as `10 ns`.
    fn label(self) -> String {
        const UNITS: [&str; 6] = ["fs", "ps", "ns", "us", "ms", "s"];
        let count = 10_u32.pow(self.exponent % 3);
        let unit = UNITS.get((self.exponent / 3) as usize).copied().unwrap_or("s");
        format!("{count} {unit}")
    }

    /// The time of `tick` in units from `origin`, which is not after it; halves round up.
    fn time(self, tick: i64, origin: i64) -> Result<u128> {
        let ticks = u128::try_from(i128::from(tick) - i128::from(origin))
            .map_err(|e| failed(format!("A time before the start of the dump: {e}.")))?;
        let (whole, rest) = (self.num / self.den, self.num % self.den);
        let part = ticks.checked_mul(rest).map(|p| (p + self.den / 2) / self.den);
        ticks
            .checked_mul(whole)
            .zip(part)
            .and_then(|(whole, part)| whole.checked_add(part))
            .ok_or_else(|| failed("A time is too long for the dump's timescale."))
    }
}

/// The track of `request`, its signals, and its end.
fn track_of(request: &RequestOwned) -> Result<(&TrackOwned, &[String], i64)> {
    let Some(track) = request.tracks.first() else {
        return Err(unfit(Place::Export, "A dump needs a track of levels."));
    };
    let ShapeOwned::Levels { signals, end, .. } = &track.shape else {
        return Err(unfit(Place::Track(0), "A dump holds levels of signals only: export this as CSV."));
    };
    Ok((track, signals, *end))
}

/// `name` as a reference of a dump: a word of printable ASCII without brackets.
fn word(name: &str) -> String {
    let word: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && !matches!(c, '[' | ']' | '$') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if word.is_empty() { "_".to_owned() } else { word }
}

/// The name of the scope for `source`.
fn scope(source: &str) -> String {
    if source.is_empty() {
        SCOPE_UNNAMED.to_owned()
    } else {
        word(source)
    }
}

/// The references of `signals`: each a [word] that no signal before it has.
fn references(signals: &[String]) -> Vec<String> {
    let mut all: Vec<String> = Vec::with_capacity(signals.len());
    let mut taken = BTreeSet::new();
    // the number to try next for a word that came more than once, so equal names are not searched from 2 again
    let mut next: BTreeMap<String, usize> = BTreeMap::new();
    for name in signals {
        let plain = word(name);
        let mut new = plain.clone();
        if taken.contains(&new) {
            let mut n = next.get(&plain).copied().unwrap_or(2);
            while taken.contains(&new) {
                new = format!("{plain}_{n}");
                n += 1;
            }
            next.insert(plain, n);
        }
        taken.insert(new.clone());
        all.push(new);
    }
    all
}

/// `text` as the body of a command: one line that does not end it early.
fn body(text: &str) -> String {
    let mut body = text.replace(['\r', '\n'], " ");
    while body.contains("$end") {
        body = body.replace("$end", "end");
    }
    body
}

/// The identifier code of a signal, by its place in the shape: its digits in base 94, the lowest first, where each place
/// after the first counts from 1.
#[derive(Debug, Clone, Copy)]
struct Code(usize);

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut rest = self.0;
        loop {
            // below CODE_CHARS, so it fits a byte and stays printable
            f.write_char(char::from(b'!' + (rest % CODE_CHARS) as u8))?;
            if rest < CODE_CHARS {
                return Ok(());
            }
            rest = rest / CODE_CHARS - 1;
        }
    }
}

/// The character of a level.
fn value(level: Level) -> char {
    match level {
        Level::Low => '0',
        Level::High => '1',
        _ => 'x',
    }
}

/// Adds the command `name` with `text`.
fn command(out: &mut String, name: &str, text: &str) {
    let text = body(text);
    let _written = writeln!(out, "${name} {text} $end");
}

/// Adds a comment for `fact`.
fn comment_fact(out: &mut String, fact: &FactOwned, words: &Wording) {
    let value = words.text(Cell::from(&fact.value)).unwrap_or_else(|| "n/a".to_owned());
    let unit = words.fact_unit(fact);
    let gap = if unit.is_empty() { "" } else { " " };
    command(out, "comment", &format!("{}: {value}{gap}{unit}", fact.name));
}

/// Adds the comments of the facts of `request` and of `track`.
fn comment_facts(out: &mut String, request: &RequestOwned, track: &TrackOwned) {
    let export = Wording::of_export();
    for fact in &request.facts {
        comment_fact(out, fact, &export);
    }
    let values = ValueSettings { time: TimeForm::Absolute, ..ValueSettings::default() };
    let words = Wording::new(track.clock, values, DecimalSign::Point);
    for fact in &track.facts {
        comment_fact(out, fact, &words);
    }
}

/// Adds the date of tick 0, when the clock knows it.
fn date(out: &mut String, clock: &Clock) {
    let written = clock.wall_zero.and_then(|wall| Wording::of_export().text(Cell::Time(wall)));
    if let Some(written) = written {
        command(out, "date", &written);
    }
}

/// Adds everything before the first time of the file.
fn header(out: &mut String, request: &RequestOwned, scale: Timescale, facts: bool, origin: i64) -> Result<()> {
    let (track, signals, _) = track_of(request)?;
    date(out, &track.clock);
    command(out, "version", &request.program);
    if facts {
        comment_facts(out, request, track);
    }
    if origin < 0 {
        command(out, "comment", &format!("Time 0 is tick {origin}."));
    }
    let source = scope(&track.source);
    if !track.source.is_empty() && source != track.source {
        command(out, "comment", &format!("{source} is {}", track.source));
    }
    let references = references(signals);
    for (written, name) in references.iter().zip(signals) {
        if written != name {
            command(out, "comment", &format!("{written} is {name}"));
        }
    }
    command(out, "timescale", &scale.label());
    command(out, "scope", &format!("module {source}"));
    for (at, written) in references.iter().enumerate() {
        command(out, "var", &format!("wire 1 {} {written}", Code(at)));
    }
    out.push_str("$upscope $end\n$enddefinitions $end\n");
    Ok(())
}

impl Format for Vcd {
    fn info(&self) -> FormatInfoOwned {
        FormatInfoOwned {
            id: "vcd".to_owned(),
            label: "VCD".to_owned(),
            about: "Levels as a value change dump, for GTKWave, Surfer and PulseView.".to_owned(),
            extensions: vec!["vcd".to_owned()],
            media_type: "text/x-vcd".to_owned(),
            takes: vec![Takes { shape: ShapeKind::Levels, tracks_max: 1 }],
            preview: Preview::Text,
            settings: vec![OriginSettings::ID.to_owned()],
        }
    }

    fn check(&self, request: &RequestOwned) -> Result<VerdictOwned> {
        let (track, signals, _) = track_of(request)?;
        let mut found = Vec::new();
        let source_changed = !track.source.is_empty() && word(&track.source) != track.source;
        if source_changed || references(signals) != signals {
            found.push(losses::names_changed(Place::Track(0)));
        }
        let scale = Timescale::of(&track.clock);
        if !scale.is_exact() {
            found.push(losses::time_steps(Place::Track(0), &scale.label()));
        }
        Ok(VerdictOwned {
            losses: found,
            files: vec![FilePlanOwned { suffix: String::new(), extension: "vcd".to_owned() }],
            about: Vec::new(),
        })
    }

    fn begin(&self, request: RequestOwned, files: Files) -> Result<Box<dyn Writer>> {
        let settings = eventfull_export_module::settings::read::<OriginSettings>(&request)?;
        let (track, signals, end) = track_of(&request)?;
        let scale = Timescale::of(&track.clock);
        let levels = vec![Level::NotRecorded; signals.len()];
        let start = track.clock.start.min(end);
        Ok(Box::new(Dump {
            file: files.file(0),
            facts: settings.facts,
            scale,
            end,
            start,
            levels,
            first: None,
            opened: None,
            text: String::new(),
            request,
        }))
    }
}

/// Where the times of an opened file count from, and the last one written.
#[derive(Debug, Clone, Copy)]
struct Opened {
    origin: i64,
    last: u128,
}

/// One dump being written.
struct Dump {
    file: OutFile,
    request: RequestOwned,
    facts: bool,
    scale: Timescale,
    end: i64,
    /// The time of a dump without a change.
    start: i64,
    /// The levels of `$dumpvars`, while its tick is read.
    levels: Vec<Level>,
    /// The tick of `$dumpvars`, known from the first change.
    first: Option<i64>,
    opened: Option<Opened>,
    /// The text not yet in the file.
    text: String,
}

impl Dump {
    /// Writes the header and `$dumpvars`, once.
    fn open(&mut self) -> Result<Opened> {
        if let Some(opened) = self.opened {
            return Ok(opened);
        }
        let first = self.first.unwrap_or(self.start);
        let origin = first.min(0);
        header(&mut self.text, &self.request, self.scale, self.facts, origin)?;
        let last = self.scale.time(first, origin)?;
        let _written = writeln!(self.text, "#{last}\n$dumpvars");
        for (at, level) in self.levels.iter().enumerate() {
            let _written = writeln!(self.text, "{}{}", value(*level), Code(at));
        }
        self.text.push_str("$end\n");
        let opened = Opened { origin, last };
        self.opened = Some(opened);
        Ok(opened)
    }

    /// Moves the file's time on to `tick`.
    fn advance(&mut self, tick: i64) -> Result<()> {
        let mut opened = self.open()?;
        let time = self.scale.time(tick, opened.origin)?;
        if time > opened.last {
            let _written = writeln!(self.text, "#{time}");
            opened.last = time;
            self.opened = Some(opened);
        }
        Ok(())
    }

    fn change(&mut self, tick: i64, signal: u16, level: Level) -> Result<()> {
        let at = usize::from(signal);
        let first = *self.first.get_or_insert(tick);
        let Some(held) = self.levels.get_mut(at) else {
            return Err(bad_block("A change of a signal the track does not have."));
        };
        if self.opened.is_none() && tick == first {
            *held = level;
            return Ok(());
        }
        self.advance(tick)?;
        let _written = writeln!(self.text, "{}{}", value(level), Code(at));
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        self.file.write_all(self.text.as_bytes()).map_err(failed)?;
        self.text.clear();
        Ok(())
    }
}

impl Writer for Dump {
    fn block(&mut self, block: BlockOwned) -> Result<()> {
        let DataOwned::Levels(changes) = block.data else {
            return Err(bad_block("A dump takes blocks of levels."));
        };
        for ((tick, signal), level) in changes.ticks.iter().zip(&changes.signals).zip(&changes.levels) {
            self.change(*tick, *signal, *level)?;
        }
        self.flush()
    }

    fn end(&mut self) -> Result<End> {
        self.advance(self.end)?;
        self.flush()?;
        // every loss of a dump is known from the request
        Ok(End::Done { losses: Vec::new() })
    }
}
