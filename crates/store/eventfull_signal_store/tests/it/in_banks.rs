//! Banks of digital signals written into a store, and the signals of models written so: [Banked], [BankMaker].

use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex};

use eventfull_core::{RunId, TrackId};
use eventfull_signal::{Alphabet, GapCause, Level, SignalRead};
use eventfull_signal_store::{BankSignal, RunSignals};
use eventfull_signal_testkit::{Maker, Model, Shape, Slot, Value};
use eventfull_store::describe::track_def_id;
use eventfull_store::{
    BankChain, BankOptions, BankWriter, CloseAs, Instants, MemoryBound, RunOptions, Store, StoreError, StoreOptions, StoreWriter,
};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::{Index, Magnitude};
use shrink_wrap::prelude::*;
use ww_tape::bank::{LevelsDefOwned, SignalDefOwned, SignalLevels};
use ww_tape::levels::{GapCause as TapeCause, Planes, Strength};
use ww_tape::{TrackDefOwned, TrackKindOwned};

use crate::written::{Place, record};

/// The number of the track in the run.
pub const BANK: u32 = 1;

/// A bank of signals of `signals`, each its wires and levels, on the run's clock `clock`.
pub fn bank_def(clock: u32, signals: &[(u32, Alphabet)]) -> TrackDefOwned {
    let signal = |(width, alphabet): &(u32, Alphabet)| SignalDefOwned {
        width: UNib32(*width),
        levels: match alphabet {
            Alphabet::Two => SignalLevels::Two,
            Alphabet::Four => SignalLevels::Four,
            Alphabet::Nine => SignalLevels::Nine,
        },
        type_name: String::new(),
        value_names: UNib32(0),
    };
    TrackDefOwned {
        number: ww_tape::TrackNum::new(BANK),
        key: ww_tape::TrackKey(0x2b),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: Vec::new(),
        items: ww_tape::ItemsOwned::RawBytes,
        label: "bank".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Levels(LevelsDefOwned {
            signals: signals.iter().map(signal).collect(),
            scopes: Vec::new(),
            names: Vec::new(),
            value_names: Vec::new(),
            early: 0,
        }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

pub fn clock(key: ClockKey) -> Clock {
    Clock::with_tick_resolution(key, ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "bank".into()).expect("a clock")
}

/// A run with one bank, still written.
pub struct Banked {
    pub bank: Option<BankWriter>,
    pub writer: Option<StoreWriter>,
    pub store: Store,
    pub run: RunId,
    pub track: TrackId,
    /// Goes last
    pub place: Place,
}

impl Banked {
    /// A run whose bank of `signals` begins at tick `start`.
    pub fn begin(place: Place, signals: &[(u32, Alphabet)], start: i64, options: BankOptions) -> Self {
        Self::begin_in((place, RunOptions::deterministic()), ClockKey(1), signals, start, options)
    }

    pub fn begin_in(
        (place, run_options): (Place, RunOptions),
        key: ClockKey,
        signals: &[(u32, Alphabet)],
        start: i64,
        options: BankOptions,
    ) -> Self {
        Self::begin_as((place, run_options), key, |clock| bank_def(clock, signals), start, options)
    }

    /// A run whose bank is as `def` makes it of the clock's number.
    pub fn begin_as(
        (place, run_options): (Place, RunOptions),
        key: ClockKey,
        def: impl FnOnce(u32) -> TrackDefOwned,
        start: i64,
        options: BankOptions,
    ) -> Self {
        let store = match &place {
            Place::File(dir) => Store::open(&dir.path().join("p.wwt"), StoreOptions::deterministic()),
            Place::Memory(bound) => Store::memory(StoreOptions::deterministic(), *bound),
        };
        let store = store.expect("a store");
        let mut writer = store.begin_run(&record(), run_options).expect("a run");
        let clock = writer.add_clock(&clock(key)).expect("a clock");
        let def = def(clock);
        let bank = writer.add_bank_track(&def, Tick(start), options).expect("a bank");
        let (run, track) = (writer.id(), track_def_id(&def));
        Self { bank: Some(bank), writer: Some(writer), store, run, track, place }
    }

    /// A bank in memory.
    pub fn memory(signals: &[(u32, Alphabet)], options: BankOptions) -> Self {
        Self::begin(Place::Memory(MemoryBound::dropping(1 << 30)), signals, 0, options)
    }

    pub fn bank(&mut self) -> &mut BankWriter {
        self.bank.as_mut().expect("still written")
    }

    pub fn close(&mut self) {
        self.bank = None;
        if let Some(mut writer) = self.writer.take() {
            writer.close(CloseAs::Closed).expect("closed");
        }
    }

    fn chunk(&self, i: usize) -> eventfull_store::read::ChunkRef {
        self.store.project().flush().expect("written");
        let run = self.store.read_run(self.run).expect("the run");
        run.bank(self.track).expect("a bank").chunks().get(i).copied().expect("a chunk")
    }

    /// Bytes of chunk `i`.
    pub fn chunk_len(&self, i: usize) -> u64 {
        u64::from(self.chunk(i).len)
    }

    /// Change a byte `from_end` before the end of each of the chunks `which`, in the project file; done twice, it is as it
    /// was.
    pub fn damage(&self, which: &[usize], from_end: u64) {
        let Place::File(dir) = &self.place else {
            panic!("a bank in a file")
        };
        let at: Vec<u64> = which.iter().map(|i| self.chunk(*i)).map(|c| c.offset + u64::from(c.len) - from_end).collect();
        let path = dir.path().join("p.wwt");
        let mut file = std::fs::OpenOptions::new().read(true).write(true).open(path).expect("the project file");
        for at in at {
            let mut byte = [0];
            file.seek(SeekFrom::Start(at)).expect("in the file");
            file.read_exact(&mut byte).expect("a byte");
            file.seek(SeekFrom::Start(at)).expect("in the file");
            file.write_all(&[byte[0] ^ 0xff]).expect("damaged");
        }
    }

    pub fn signal(&self, signal: u32) -> BankSignal {
        let run = RunSignals::open(&self.store, self.run).expect("the run");
        let bank = run.bank(&self.store, self.track).expect("a bank");
        bank.signal(Index::new(signal)).expect("a signal")
    }
}

/// `value` as planes of words.
fn planes(value: &[Level]) -> [Vec<u64>; 4] {
    let mut planes = std::array::from_fn(|_| vec![0; value.len().div_ceil(64)]);
    for (wire, level) in value.iter().enumerate() {
        for (bit, plane) in planes.iter_mut().enumerate() {
            plane[wire / 64] |= u64::from(level.code() >> bit & 1) << (wire % 64);
        }
    }
    planes
}

/// Push `value` of signal `signal` at `tick`.
pub fn push(bank: &mut BankWriter, signal: u32, tick: i64, value: &Value) -> Result<usize, StoreError> {
    let [bits, other, weak, special] = planes(value);
    let levels = Planes {
        value: &bits,
        other: Some(&other),
        strength: Some(Strength { weak: &weak, special: &special }),
    };
    bank.push(signal, &[tick], levels)
}

/// The signal a model is written to; those beside it change on their own.
const SIGNAL: u32 = 2;

/// The models as signals of banks: closed or still written.
#[derive(Default)]
pub struct BankMaker {
    /// A chunk ends after so many ticks; none before the close for 0
    cut: i64,
    chain: BankChain,
    /// A gap is one of the whole bank
    restarts: bool,
    /// The runs of the signals made: a signal reads its files as it goes
    kept: Mutex<Vec<Banked>>,
}

impl BankMaker {
    pub fn cut(cut: i64) -> Self {
        Self { cut, ..Self::default() }
    }

    pub fn own(cut: i64) -> Self {
        Self { cut, chain: BankChain::Own, ..Self::default() }
    }

    pub fn pieces(cut: i64) -> Self {
        Self { cut, chain: BankChain::Pieces, ..Self::default() }
    }

    pub fn restarted(cut: i64) -> Self {
        Self { cut, restarts: true, ..Self::default() }
    }

    fn write(&self, bank: &mut BankWriter, model: &Model) {
        let mut is_known = false;
        for (tick, slot) in model.slots.iter().enumerate() {
            let tick = tick as i64;
            // the one beside it changes at each tick known
            match slot {
                Slot::Gap { .. } if self.restarts && is_known => {
                    is_known = false;
                    bank.advance(Tick(tick)).expect("in order");
                }
                Slot::Gap { cause, .. } => {
                    if is_known {
                        bank.gap(SIGNAL, Tick(tick), tape_cause(self.cause(*cause, false))).expect("a gap");
                    }
                    is_known = false;
                    if !self.restarts {
                        bank.push_word(0, Tick(tick), tick as u64 & 1).expect("a change");
                    }
                }
                Slot::Known(values) => {
                    if self.restarts && !is_known && bank.known_to() < Tick(tick) {
                        let cause = match model.slots.get(tick as usize - 1) {
                            Some(Slot::Gap { cause, .. }) => tape_cause(self.cause(*cause, false)),
                            _ => TapeCause::LOST,
                        };
                        bank.restart(Tick(tick), cause).expect("later");
                    }
                    is_known = true;
                    bank.push_word(0, Tick(tick), tick as u64 & 1).expect("a change");
                    for value in values {
                        push(bank, SIGNAL, tick, value).expect("a change");
                    }
                }
            }
            let is_paused = self.restarts && !is_known;
            if self.cut > 0 && tick % self.cut == self.cut - 1 && !is_paused {
                bank.advance(Tick(tick + 1)).expect("in order");
                bank.seal().expect("a chunk");
            }
        }
        if self.restarts && !is_known {
            // a pause that nothing follows is a gap of each signal
            let cause = model.slots.last().map(|s| match s {
                Slot::Gap { cause, .. } => tape_cause(self.cause(*cause, false)),
                Slot::Known(_) => TapeCause::LOST,
            });
            bank.gap(SIGNAL, bank.known_to(), cause.expect("a slot")).expect("a gap");
        }
        bank.advance(Tick(model.known_to())).expect("in order");
    }
}

fn tape_cause(cause: GapCause) -> TapeCause {
    match cause {
        GapCause::NotRecorded => TapeCause::NOT_RECORDED,
        GapCause::Dropped => TapeCause::DROPPED,
        _ => TapeCause::LOST,
    }
}

impl Maker for BankMaker {
    fn make(&self, model: &Model) -> Arc<dyn SignalRead> {
        let place = match self.chain {
            BankChain::Own => Place::file(),
            BankChain::Shared | BankChain::Pieces => Place::Memory(MemoryBound::dropping(1 << 30)),
        };
        let signals = [
            (1, Alphabet::Two),
            (9, Alphabet::Four),
            (model.info.width.get(), model.info.alphabet),
        ];
        let options = BankOptions {
            instants: Instants::Every,
            chain: self.chain,
            ..BankOptions::default()
        };
        let start = if self.restarts {
            model.slots.iter().position(|s| matches!(s, Slot::Known(_))).unwrap_or(0)
        } else {
            0
        };
        let mut banked = Banked::begin_in((place, RunOptions::deterministic()), model.info.clock, &signals, start as i64, options);
        self.write(banked.bank(), model);
        if model.is_ended {
            banked.close();
        } else {
            // not told before its tick is passed
            let at = model.known_to() + 1;
            banked.bank().push_word(1, Tick(at), 1).expect("a change");
            push(banked.bank(), SIGNAL, at, &vec![Level::One; model.info.width.get() as usize]).expect("a change");
        }
        let signal = banked.signal(SIGNAL);
        self.kept.lock().expect("no test panicked").push(banked);
        Arc::new(signal)
    }

    fn shapes(&self) -> Vec<Shape> {
        let base = Shape {
            width: 1,
            alphabet: Alphabet::Two,
            ticks: 30,
            several: 1,
            step: 1,
            gap_every: 9,
        };
        vec![
            base,
            Shape { width: 5, alphabet: Alphabet::Nine, several: 3, ..base },
            Shape { width: 64, alphabet: Alphabet::Four, step: 3, ..base },
            Shape {
                width: 70,
                alphabet: Alphabet::Nine,
                ticks: 20,
                several: 2,
                ..base
            },
        ]
    }

    fn cause(&self, cause: GapCause, _is_last: bool) -> GapCause {
        match cause {
            GapCause::NotRecorded => GapCause::NotRecorded,
            GapCause::Dropped if !self.restarts => GapCause::Dropped,
            _ => GapCause::Lost,
        }
    }

    fn models_per_shape(&self) -> u64 {
        if self.chain == BankChain::Own { 8 } else { 20 }
    }
}
