//! A bank of digital signals as a value change dump: the scopes of the bank, a signal of several wires as a vector, and
//! the levels `x` and `z`.
//!
//! The recording comes block by block, and no more than one block is held. A level the dump has no letter for is written
//! as the nearest it has: `L` as `0`, `H` as `1`, and `W`, `U` and `-` as `x`. A signal that is not recorded is `x`.
//! Every such change is named in the losses.

use core::future::poll_fn;
use std::fmt::Write as _;
use std::io::Write as _;

use eventfull_export_module::api::{
    FilePlanOwned, FormatInfoOwned, LossKind, LossOwned, Place, Preview, RecordedInput, RequestOwned, ShapeKind, ShapeOwned, Takes,
    TrackOwned, VerdictOwned,
};
use eventfull_export_module::feed::{BankLevels, LevelsBatch, News, ReadItems as _, planes_of};
use eventfull_export_module::settings::{Group as _, OriginSettings};
use eventfull_export_module::{BlockFormat, BlockJob, BlockWriting, OutFile, Result, bad_block, failed, losses, unfit};
use eventfull_feed_api::HowOwned;
use ww_tape::bank::{LevelsDefOwned, ScopeDefOwned};
use ww_tape::levels::{LevelBuf, Planes};
use ww_tape::{DescribeOwned, TrackKindOwned};

use crate::{Code, Timescale, command, comment_facts, date, references, scope};

/// The most bytes given to the file at once.
const PART_BYTES_MAX: usize = 256 << 10;

/// The kinds of scope the dump has.
const SCOPE_KINDS: [&str; 5] = ["module", "task", "function", "begin", "fork"];

/// Value change dumps of banks of digital signals.
#[derive(Debug, Clone, Copy, Default)]
pub struct VcdSignals;

/// The track of `request` and its shape: the signals picked, the end and the parts of runs.
fn bank_of(request: &RequestOwned) -> Result<(&TrackOwned, &[u32], i64, &[RecordedInput])> {
    let Some(track) = request.tracks.first() else {
        return Err(unfit(Place::Export, "A dump needs a bank of digital signals."));
    };
    let ShapeOwned::SignalBlocks { picked, end, inputs, .. } = &track.shape else {
        return Err(unfit(Place::Track(0), "This format writes banks of digital signals only."));
    };
    Ok((track, picked, *end, inputs))
}

impl BlockFormat for VcdSignals {
    fn info(&self) -> FormatInfoOwned {
        FormatInfoOwned {
            id: "vcd-signals".to_owned(),
            label: "VCD of a signal bank".to_owned(),
            about: "Digital signals with buses, scopes, X and Z as a value change dump, for GTKWave and Surfer.".to_owned(),
            extensions: vec!["vcd".to_owned()],
            media_type: "text/x-vcd".to_owned(),
            takes: vec![Takes { shape: ShapeKind::SignalBlocks, tracks_max: 1 }],
            preview: Preview::None,
            settings: vec![OriginSettings::ID.to_owned()],
        }
    }

    fn check(&self, request: &RequestOwned) -> Result<VerdictOwned> {
        let (track, ..) = bank_of(request)?;
        let scale = Timescale::of(&track.clock);
        let mut found = Vec::new();
        if !scale.is_exact() {
            found.push(losses::time_steps(Place::Track(0), &scale.label()));
        }
        Ok(VerdictOwned {
            losses: found,
            files: vec![FilePlanOwned { suffix: String::new(), extension: "vcd".to_owned() }],
            about: Vec::new(),
        })
    }

    fn write(&self, job: BlockJob) -> BlockWriting {
        Box::pin(write(job))
    }
}

async fn write(mut job: BlockJob) -> Result<Vec<LossOwned>> {
    let settings = eventfull_export_module::settings::read::<OriginSettings>(job.request())?;
    let request = job.request().clone();
    let (.., inputs) = bank_of(&request)?;
    let mut file = job.file(0);
    let mut dump = BankDump::new(&request, settings.facts)?;
    for input in inputs {
        let Some(mut items) = job.next_input().await? else { break };
        while let Some(news) = poll_fn(|cx| items.poll_next(cx))
            .await
            .map_err(|e| failed(format!("the recording does not read: {e}")))?
        {
            dump.take(news, input.shift)?;
            put(&mut job, &mut file, &mut dump.text).await?;
        }
    }
    dump.finish()?;
    put(&mut job, &mut file, &mut dump.text).await?;
    Ok(dump.losses())
}

/// Moves `text` into `file`, in parts that wait for the host.
async fn put(job: &mut BlockJob, file: &mut OutFile, text: &mut String) -> Result<()> {
    for part in text.as_bytes().chunks(PART_BYTES_MAX) {
        job.room().await;
        file.write_all(part).map_err(failed)?;
    }
    text.clear();
    Ok(())
}

/// The signals of the file, once the definition of the bank came.
struct Layout {
    /// The definition, which every run must share.
    def: LevelsDefOwned,
    /// The place in the file of each signal of the bank; none for one not picked.
    places: Vec<Option<usize>>,
    /// The number in the bank and the wires of each signal of the file.
    signals: Vec<(u32, usize)>,
}

impl Layout {
    /// The place in the file of signal `number` of the bank; none for one not picked.
    fn place(&self, number: u32) -> Option<usize> {
        self.places.get(usize::try_from(number).ok()?).copied().flatten()
    }
}

/// A change or a gap of a block: its tick, the run, and the change; the count of the run's changes stands for its gap.
type Event = (i64, usize, usize);

/// What the file says a signal is.
#[derive(Clone, Default)]
struct Held {
    /// A letter for each wire, the highest first.
    letters: String,
    /// Nothing says what it is: all its letters are `x`.
    is_unknown: bool,
}

/// What the dump could not keep.
#[derive(Default)]
struct Lost {
    unrecorded: bool,
    strength: bool,
}

/// Where the times of an opened file count from, the last one written, and up to which tick the levels are known.
#[derive(Clone, Copy)]
struct Opened {
    origin: i64,
    last: u128,
    known_to: i64,
}

/// A dump of a bank being written.
struct BankDump<'a> {
    request: &'a RequestOwned,
    track: &'a TrackOwned,
    picked: &'a [u32],
    facts: bool,
    scale: Timescale,
    end: i64,
    layout: Option<Layout>,
    held: Vec<Held>,
    opened: Option<Opened>,
    lost: Lost,
    /// The runs that ended early.
    early: Vec<LossOwned>,
    /// What the header did not keep: losses known once the definition came.
    told: Vec<LossOwned>,
    /// The text not yet in the file.
    text: String,
}

/// A loss of the whole track.
fn loss(kind: LossKind, text: &str) -> LossOwned {
    LossOwned { place: Place::Track(0), kind, text: text.to_owned() }
}

/// The letters of `level`, a signal of `wires`, into `letters`. Says whether a level had a strength.
fn letters(level: Planes<'_>, wires: usize, letters: &mut String) -> bool {
    let bit = |plane: &[u64], wire: usize| plane.get(wire / 64).is_some_and(|word| word >> (wire % 64) & 1 == 1);
    letters.clear();
    let mut had_strength = false;
    for wire in (0..wires).rev() {
        let value = bit(level.value, wire);
        let other = level.other.is_some_and(|other| bit(other, wire));
        had_strength |= level.strength.is_some_and(|s| bit(s.weak, wire) || bit(s.special, wire));
        letters.push(match (other, value) {
            (false, false) => '0',
            (false, true) => '1',
            (true, false) => 'z',
            (true, true) => 'x',
        });
    }
    had_strength
}

/// The line that says signal `at` is `held`.
fn value_line(text: &mut String, at: usize, held: &Held) {
    let _written = if held.letters.len() == 1 {
        writeln!(text, "{}{}", held.letters, Code(at))
    } else {
        writeln!(text, "b{} {}", held.letters, Code(at))
    };
}

impl Held {
    /// A signal of `wires` of which nothing is known.
    fn unknown(wires: usize) -> Self {
        Self { letters: "x".repeat(wires), is_unknown: true }
    }

    /// What signal `number` of `levels` is; none where it is not known.
    fn of(levels: &BankLevels, (number, wires): (u32, usize), lost: &mut Lost) -> Self {
        let mut room = LevelBuf::default();
        let Some(level) = levels.level(number, &mut room) else {
            return Self::unknown(wires);
        };
        let mut held = Self::default();
        lost.strength |= letters(planes_of(level), wires, &mut held.letters);
        held
    }
}

impl<'a> BankDump<'a> {
    fn new(request: &'a RequestOwned, facts: bool) -> Result<Self> {
        let (track, picked, end, _) = bank_of(request)?;
        Ok(Self {
            request,
            track,
            picked,
            facts,
            scale: Timescale::of(&track.clock),
            end,
            layout: None,
            held: Vec::new(),
            opened: None,
            lost: Lost::default(),
            early: Vec::new(),
            told: Vec::new(),
            text: String::new(),
        })
    }

    /// Writes what `news` of a run whose ticks move by `shift` says.
    fn take(&mut self, news: News, shift: i64) -> Result<()> {
        let moved = |tick: i64| tick.checked_add(shift).ok_or_else(|| bad_block("A time that no clock has."));
        match news {
            News::Define(of) => match *of {
                DescribeOwned::Track(def) => match def.kind {
                    TrackKindOwned::Levels(levels) => self.define(levels),
                    _ => Err(bad_block("A track of another kind than a bank of digital signals.")),
                },
                _ => Ok(()),
            },
            News::Levels(batch) => {
                let (from, to) = (moved(batch.from.0)?, moved(batch.to.0)?);
                self.batch(&batch, (from, to), shift)
            }
            News::Mark(mark) => {
                let until = moved(mark.until.0)?;
                if let Some(opened) = &mut self.opened {
                    opened.known_to = opened.known_to.max(until);
                }
                Ok(())
            }
            News::Gap(_) | News::Restart(_) => self.lose(),
            News::End(end) => match end.how {
                HowOwned::Finished => Ok(()),
                // a run aborted or cut by a crash: what came is written, and what follows it is a gap
                HowOwned::Failed(why) => {
                    self.ended_early(&why);
                    Ok(())
                }
                _ => Err(failed("the recording was stopped before its end")),
            },
            News::Late(_) => Ok(()),
            News::Events(_) | News::Samples(_) => Err(bad_block("Other data where digital signals were to come.")),
        }
    }

    /// Notes that a run ended early, and `why`.
    fn ended_early(&mut self, why: &str) {
        let why: String = why.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        let text = format!("A recording ended early, and what it does not hold is written as x: {why}");
        self.early.push(loss(LossKind::Cut, &text));
    }

    /// Takes the signals of the bank.
    fn define(&mut self, def: LevelsDefOwned) -> Result<()> {
        if let Some(layout) = &self.layout {
            return if layout.def == def {
                Ok(())
            } else {
                Err(failed("The signals of the bank differ between two runs: export them one at a time."))
            };
        }
        let picked: Vec<u32> = if self.picked.is_empty() {
            (0..).take(def.signals.len()).collect()
        } else {
            self.picked.to_vec()
        };
        let mut places = vec![None; def.signals.len()];
        let mut signals = Vec::with_capacity(picked.len());
        for (at, number) in picked.into_iter().enumerate() {
            let index = usize::try_from(number).unwrap_or(usize::MAX);
            let (Some(signal), Some(place)) = (def.signals.get(index), places.get_mut(index)) else {
                return Err(bad_block("A signal is picked that the bank does not have."));
            };
            let wires = usize::try_from(signal.width.0).unwrap_or(0);
            if wires == 0 || wires > usize::from(u16::MAX) {
                return Err(bad_block("A signal of no wires, or of too many."));
            }
            *place = Some(at);
            signals.push((number, wires));
        }
        self.held = signals.iter().map(|(_, wires)| Held::unknown(*wires)).collect();
        self.layout = Some(Layout { def, places, signals });
        Ok(())
    }

    /// Writes `batch`, which stands at the ticks `from` up to `to` of the file's clock.
    fn batch(&mut self, batch: &LevelsBatch, (from, to): (i64, i64), shift: i64) -> Result<()> {
        // a block over no time says nothing yet
        if from > self.end || to <= from {
            return Ok(());
        }
        let mut events = self.events(batch, shift)?;
        match self.opened {
            None => {
                events = self.first_levels(batch, from, events);
                self.open(from)?;
            }
            Some(opened) if from < opened.known_to => return Err(bad_block("Times that go back.")),
            Some(opened) => {
                if from > opened.known_to {
                    self.lose()?;
                }
                self.restate(&batch.start, from)?;
            }
        }
        let end = self.end;
        for event in events.into_iter().take_while(|(tick, ..)| *tick <= end) {
            self.event(batch, event)?;
        }
        if let Some(opened) = &mut self.opened {
            opened.known_to = to;
        }
        Ok(())
    }

    /// What happens in `batch` to the signals of the file, by time.
    fn events(&self, batch: &LevelsBatch, shift: i64) -> Result<Vec<Event>> {
        let Some(layout) = &self.layout else {
            return Err(bad_block("Digital signals before their definition."));
        };
        let mut events = Vec::new();
        for (n, run) in batch.runs.iter().enumerate() {
            if layout.place(run.signal).is_none() {
                continue;
            }
            for (k, tick) in run.changes.ticks().iter().enumerate() {
                events.push((tick.saturating_add(shift), n, k));
            }
            if let Some((at, _)) = run.gap {
                events.push((at.0.saturating_add(shift), n, run.changes.len()));
            }
        }
        // stable: those of one signal at one tick stay in their order
        events.sort_by_key(|(tick, ..)| *tick);
        Ok(events)
    }

    /// Takes what `$dumpvars` says at tick `from`: the levels where `batch` begins, changed by the first change of each
    /// signal there. Gives the events that are left.
    fn first_levels(&mut self, batch: &LevelsBatch, from: i64, events: Vec<Event>) -> Vec<Event> {
        let Some(layout) = &self.layout else { return events };
        for (held, signal) in self.held.iter_mut().zip(&layout.signals) {
            *held = Held::of(&batch.start, *signal, &mut self.lost);
        }
        let mut stated = vec![false; self.held.len()];
        let mut later = Vec::with_capacity(events.len());
        for (tick, n, k) in events {
            let run = batch.runs.get(n);
            let at = run.and_then(|run| layout.place(run.signal));
            let level = run.and_then(|run| run.changes.level(k));
            if tick == from
                && let (Some(at), Some(level)) = (at, level)
                && let (Some(said), Some(held)) = (stated.get_mut(at), self.held.get_mut(at))
                && !*said
            {
                *said = true;
                let wires = held.letters.len();
                self.lost.strength |= letters(planes_of(level), wires, &mut held.letters);
                held.is_unknown = false;
                continue;
            }
            later.push((tick, n, k));
        }
        later
    }

    /// Writes one event of `batch`.
    fn event(&mut self, batch: &LevelsBatch, (tick, n, k): Event) -> Result<()> {
        let Some(run) = batch.runs.get(n) else { return Ok(()) };
        let Some(at) = self.layout.as_ref().and_then(|layout| layout.place(run.signal)) else {
            return Ok(());
        };
        let Some(held) = self.held.get_mut(at) else { return Ok(()) };
        let wires = held.letters.len();
        let new = match run.changes.level(k) {
            Some(level) => {
                let mut new = Held::default();
                self.lost.strength |= letters(planes_of(level), wires, &mut new.letters);
                new
            }
            None => {
                self.lost.unrecorded = true;
                Held::unknown(wires)
            }
        };
        // what reads the same is not written again, so that the file does not depend on where the blocks end
        let was = core::mem::replace(held, new);
        if held.letters == was.letters {
            return Ok(());
        }
        self.advance(tick)?;
        if let Some(held) = self.held.get(at) {
            value_line(&mut self.text, at, held);
        }
        Ok(())
    }

    /// Writes the signals that are others at tick `from`, where a block begins, than the file says.
    fn restate(&mut self, start: &BankLevels, from: i64) -> Result<()> {
        let count = self.held.len();
        for at in 0..count {
            let Some(&signal) = self.layout.as_ref().and_then(|layout| layout.signals.get(at)) else {
                break;
            };
            let new = Held::of(start, signal, &mut self.lost);
            let Some(held) = self.held.get_mut(at) else { break };
            self.lost.unrecorded |= new.is_unknown;
            if new.letters == held.letters {
                held.is_unknown = new.is_unknown;
                continue;
            }
            *held = new;
            self.advance(from)?;
            if let Some(held) = self.held.get(at) {
                value_line(&mut self.text, at, held);
            }
        }
        Ok(())
    }

    /// Nothing is known of any signal from where the levels are known to.
    fn lose(&mut self) -> Result<()> {
        let Some(opened) = self.opened else { return Ok(()) };
        if opened.known_to >= self.end {
            return Ok(());
        }
        self.lost.unrecorded = true;
        let count = self.held.len();
        for at in 0..count {
            let Some(held) = self.held.get_mut(at) else { break };
            if held.is_unknown {
                continue;
            }
            let wires = held.letters.len();
            let was = core::mem::replace(held, Held::unknown(wires));
            // a level recorded as X reads the same
            if was.letters == held.letters {
                continue;
            }
            self.advance(opened.known_to)?;
            if let Some(held) = self.held.get(at) {
                value_line(&mut self.text, at, held);
            }
        }
        Ok(())
    }

    /// Writes the header and `$dumpvars` at tick `first`.
    fn open(&mut self, first: i64) -> Result<()> {
        let origin = first.min(0);
        self.header(origin)?;
        let last = self.scale.time(first, origin)?;
        let _written = writeln!(self.text, "#{last}\n$dumpvars");
        for (at, held) in self.held.iter().enumerate() {
            self.lost.unrecorded |= held.is_unknown;
            value_line(&mut self.text, at, held);
        }
        self.text.push_str("$end\n");
        self.opened = Some(Opened { origin, last, known_to: first });
        Ok(())
    }

    /// Moves the file's time on to `tick`.
    fn advance(&mut self, tick: i64) -> Result<()> {
        let Some(mut opened) = self.opened else { return Ok(()) };
        let time = self.scale.time(tick, opened.origin)?;
        if time > opened.last {
            let _written = writeln!(self.text, "#{time}");
            opened.last = time;
            self.opened = Some(opened);
        }
        Ok(())
    }

    /// Writes the end of the span.
    fn finish(&mut self) -> Result<()> {
        if self.layout.is_none() {
            return Err(failed("The recording holds no definition of its signals."));
        }
        match self.opened {
            None => self.open(self.track.clock.start.min(self.end))?,
            Some(opened) if opened.known_to < self.end => self.lose()?,
            Some(_) => {}
        }
        self.advance(self.end)
    }

    /// Everything the dump did not keep.
    fn losses(&mut self) -> Vec<LossOwned> {
        let mut all = core::mem::take(&mut self.told);
        if self.lost.unrecorded {
            all.push(loss(LossKind::NotHeld, "Time that was not recorded is written as x, like a level recorded as X."));
        }
        if self.lost.strength {
            all.push(loss(LossKind::NotHeld, "Weak levels are written as 0 and 1 for L and H, and as x for W, U and -."));
        }
        all.append(&mut self.early);
        all
    }

    /// Adds everything before the first time of the file.
    fn header(&mut self, origin: i64) -> Result<()> {
        let Some(layout) = &self.layout else {
            return Err(bad_block("Digital signals before their definition."));
        };
        date(&mut self.text, &self.track.clock);
        command(&mut self.text, "version", &self.request.program);
        if self.facts {
            comment_facts(&mut self.text, self.request, self.track);
        }
        if origin < 0 {
            command(&mut self.text, "comment", &format!("Time 0 is tick {origin}."));
        }
        let mut tree = Tree::new(layout, &self.track.source);
        tree.write(&mut self.text);
        self.told.append(&mut tree.losses());
        command(&mut self.text, "timescale", &self.scale.label());
        self.text.push_str(&tree.text);
        self.text.push_str("$enddefinitions $end\n");
        Ok(())
    }
}

/// A variable of a scope: the signal's place in the file, its name, and the numbers of its wires.
struct Var<'a> {
    at: usize,
    name: String,
    range: Option<(i32, i32)>,
    wires: usize,
    kind: &'a str,
}

/// What the tree of scopes is still to write.
enum Step {
    Open { scope: usize, name: String },
    Close,
}

/// The scopes of a bank with their variables, as text.
struct Tree<'a> {
    scopes: &'a [ScopeDefOwned],
    /// The variables of each scope; place 0 is that of names without a scope, each other the scope before it plus 1.
    vars: Vec<Vec<Var<'a>>>,
    /// The track's source, and the name of the scope it gives to names that have none.
    source: &'a str,
    unscoped: String,
    is_renamed: bool,
    has_other_kind: bool,
    has_type_names: bool,
    has_value_names: bool,
    text: String,
}

impl<'a> Tree<'a> {
    fn new(layout: &'a Layout, source: &'a str) -> Self {
        let def = &layout.def;
        let mut vars: Vec<Vec<Var>> = (0..=def.scopes.len()).map(|_| Vec::new()).collect();
        let mut is_named = vec![false; layout.signals.len()];
        let mut has_type_names = false;
        let mut has_value_names = false;
        let mut kind_of = |number: u32| {
            let signal = def.signals.get(number as usize);
            let type_name = signal.map_or("", |signal| signal.type_name.as_str());
            has_type_names |= !matches!(type_name, "" | "wire" | "reg");
            has_value_names |= signal.is_some_and(|signal| signal.value_names.0 != 0);
            if type_name == "reg" { "reg" } else { "wire" }
        };
        for name in &def.names {
            let number = name.signal.0;
            let Some(at) = layout.places.get(number as usize).copied().flatten() else {
                continue;
            };
            let Some(&(_, wires)) = layout.signals.get(at) else { continue };
            let scope = usize::try_from(name.scope.0).unwrap_or(0);
            let scope = if scope < vars.len() { scope } else { 0 };
            let range = name.range.map(|range| (range.left, range.right));
            let var = Var { at, name: name.name.clone(), range, wires, kind: kind_of(number) };
            if let (Some(list), Some(named)) = (vars.get_mut(scope), is_named.get_mut(at)) {
                list.push(var);
                *named = true;
            }
        }
        for (at, (&(number, wires), named)) in layout.signals.iter().zip(&is_named).enumerate() {
            if !named && let Some(list) = vars.first_mut() {
                list.push(Var {
                    at,
                    name: format!("s{number}"),
                    range: None,
                    wires,
                    kind: kind_of(number),
                });
            }
        }
        Self {
            scopes: &def.scopes,
            vars,
            source,
            unscoped: scope(source),
            is_renamed: false,
            has_other_kind: false,
            has_type_names,
            has_value_names,
            text: String::new(),
        }
    }

    /// The scope around scope `at`: one before it, or none.
    fn parent(&self, at: usize) -> Option<usize> {
        let parent = usize::try_from(self.scopes.get(at)?.parent.0).ok()?;
        parent.checked_sub(1).filter(|parent| *parent < at)
    }

    /// Writes the scopes that hold a variable, and into `comments` every name that had to change.
    fn write(&mut self, comments: &mut String) {
        let count = self.scopes.len();
        let mut used: Vec<bool> = (0..count).map(|at| self.vars.get(at + 1).is_some_and(|vars| !vars.is_empty())).collect();
        for at in (0..count).rev() {
            if used.get(at) == Some(&true)
                && let Some(parent) = self.parent(at)
                && let Some(parent) = used.get_mut(parent)
            {
                *parent = true;
            }
        }
        // the scopes in each scope, by the places of `vars`
        let mut inner: Vec<Vec<usize>> = (0..=count).map(|_| Vec::new()).collect();
        for at in (0..count).filter(|at| used.get(*at) == Some(&true)) {
            let place = self.parent(at).map_or(0, |parent| parent + 1);
            if let Some(list) = inner.get_mut(place) {
                list.push(at);
            }
        }
        let has_unscoped = self.vars.first().is_some_and(|vars| !vars.is_empty());
        let mut names: Vec<String> = Vec::new();
        if has_unscoped {
            names.push(self.unscoped.clone());
        }
        let tops = inner.first().map_or_else(Vec::new, Clone::clone);
        names.extend(tops.iter().filter_map(|at| self.scopes.get(*at)).map(|scope| scope.name.clone()));
        let mut written = self.unique(comments, &names).into_iter();
        if has_unscoped && let Some(name) = written.next() {
            if !self.source.is_empty() && name != self.source {
                self.is_renamed = true;
                command(comments, "comment", &format!("{name} is {}", self.source));
            }
            command(&mut self.text, "scope", &format!("module {name}"));
            self.write_vars(comments, 0);
            self.text.push_str("$upscope $end\n");
        }
        let mut steps: Vec<Step> = tops.into_iter().zip(written).map(|(scope, name)| Step::Open { scope, name }).collect();
        steps.reverse();
        while let Some(step) = steps.pop() {
            let Step::Open { scope, name } = step else {
                self.text.push_str("$upscope $end\n");
                continue;
            };
            let said = self.scopes.get(scope).map_or("", |scope| scope.kind.as_str());
            let kind = SCOPE_KINDS.into_iter().find(|kind| *kind == said);
            self.has_other_kind |= kind.is_none() && !said.is_empty();
            command(&mut self.text, "scope", &format!("{} {name}", kind.unwrap_or("module")));
            self.write_vars(comments, scope + 1);
            steps.push(Step::Close);
            let children = inner.get(scope + 1).map_or_else(Vec::new, Clone::clone);
            let names: Vec<String> = children.iter().filter_map(|at| self.scopes.get(*at)).map(|scope| scope.name.clone()).collect();
            let names = self.unique(comments, &names);
            steps.extend(children.into_iter().zip(names).rev().map(|(scope, name)| Step::Open { scope, name }));
        }
    }

    /// `names` as the dump has them, each other than those before; a comment says what a changed one was.
    fn unique(&mut self, comments: &mut String, names: &[String]) -> Vec<String> {
        let written = references(names);
        for (new, name) in written.iter().zip(names) {
            if new != name {
                self.is_renamed = true;
                command(comments, "comment", &format!("{new} is {name}"));
            }
        }
        written
    }

    fn write_vars(&mut self, comments: &mut String, place: usize) {
        let vars = self.vars.get_mut(place).map(core::mem::take).unwrap_or_default();
        let names: Vec<String> = vars.iter().map(|var| var.name.clone()).collect();
        let names = self.unique(comments, &names);
        for (var, name) in vars.iter().zip(names) {
            let range = match var.range {
                Some((left, right)) if var.wires > 1 => format!(" [{left}:{right}]"),
                Some((left, right)) if left == right => format!(" [{left}]"),
                _ => String::new(),
            };
            let text = format!("{} {} {} {name}{range}", var.kind, var.wires, Code(var.at));
            command(&mut self.text, "var", &text);
        }
    }

    fn losses(&self) -> Vec<LossOwned> {
        let mut all = Vec::new();
        if self.is_renamed {
            all.push(losses::names_changed(Place::Track(0)));
        }
        for (has, what) in [
            (self.has_other_kind, "some kinds of scopes"),
            (self.has_type_names, "the types of signals"),
            (self.has_value_names, "the names of values"),
        ] {
            if has {
                all.push(losses::not_held(Place::Track(0), what));
            }
        }
        all
    }
}
