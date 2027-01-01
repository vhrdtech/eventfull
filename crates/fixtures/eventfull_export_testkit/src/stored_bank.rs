//! A bank of digital signals in a store, given as recorded blocks.

use std::sync::Arc;

use eventfull_core::{ProducerOwned, RunRecordOwned};
use eventfull_export_host::{BlockSource, Blocks, Recording, SourceError};
use eventfull_export_module::api::{Clock, Ratio, RecordedInput, ShapeOwned, TrackOwned};
use eventfull_export_module::{Items, items};
use eventfull_feed_store::{StoreReader, StoreSource, StoreTrack};
use eventfull_store::describe::track_def_id;
use eventfull_store::{BankOptions, CloseAs, MemoryBound, Pressure, RunOptions, Store, StoreOptions};
use eventfull_time::{Clock as StoreClock, ClockKey, ClockOrigin, Rate, Tick};
use shrink_wrap::prelude::UNib32;
use ww_tape::bank::{LevelsDefOwned, ScopeDefOwned, SignalDefOwned, SignalLevels, SignalNameOwned, WireRange};
use ww_tape::levels::{GapCause, Planes, Strength};
use ww_tape::{ClockNum, ItemNum, ItemsOwned, Magnitude, Segment, TrackDefOwned, TrackKindOwned, TrackNum, TrackRepeat};
use ww_version::{FullVersionOwned, VersionOwned};

/// The ticks a second of the recording's clock.
const TICKS: u64 = 1_000_000_000;

/// What a bank is told while it is recorded.
#[derive(Debug, Clone, Copy)]
pub enum BankOp {
    /// Signal `.0` has from tick `.1` on the levels `.2`: a letter of `01zxLHWU-` for each wire, the highest first.
    Set(u32, i64, &'static str),
    /// Signal `.0` is not recorded from tick `.1` on.
    Lose(u32, i64),
}

/// How the writer of a run leaves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BankEnd {
    /// It closes the run.
    Closed,
    /// It stops the run on purpose, and why.
    Aborted(&'static str),
    /// It goes without closing the run, as one that crashes does.
    Cut,
}

/// A bank to record in a store: its signals, and what they did in each run.
#[derive(Debug, Clone)]
pub struct BankTake {
    /// The signals, scopes and names.
    pub def: LevelsDefOwned,
    /// The runs, one after the other in time: what happened, and the tick up to which all of it is known.
    pub runs: Vec<(Vec<BankOp>, i64)>,
    /// How each run ends.
    pub ends: BankEnd,
    /// Whether a chunk, which is a block of the feed, ends after each thing told.
    pub is_cut_often: bool,
}

/// A signal of `width` wires of all nine levels, with the type `type_name`.
pub fn bank_signal(width: u32, type_name: &str) -> SignalDefOwned {
    SignalDefOwned {
        width: UNib32(width),
        levels: SignalLevels::Nine,
        type_name: type_name.to_owned(),
        value_names: UNib32(0),
    }
}

/// A scope in the scope `parent` (its place plus 1, or 0 for none).
pub fn bank_scope(parent: u32, name: &str, kind: &str) -> ScopeDefOwned {
    ScopeDefOwned {
        parent: UNib32(parent),
        name: name.to_owned(),
        kind: kind.to_owned(),
    }
}

/// A name of signal `signal` in the scope `scope` (its place plus 1, or 0 for none), its wires numbered `range`.
pub fn bank_name(signal: u32, scope: u32, name: &str, range: Option<(i32, i32)>) -> SignalNameOwned {
    SignalNameOwned {
        signal: UNib32(signal),
        scope: UNib32(scope),
        name: name.to_owned(),
        range: range.map(|(left, right)| WireRange { left, right }),
    }
}

/// The planes of the levels `letters`, by number: value, other, weak, special.
fn planes(letters: &str) -> [Vec<u64>; 4] {
    let words = letters.len().div_ceil(64).max(1);
    let mut planes: [Vec<u64>; 4] = core::array::from_fn(|_| vec![0; words]);
    for (wire, letter) in letters.chars().rev().enumerate() {
        let code: [u64; 4] = match letter {
            '0' => [0, 0, 0, 0],
            '1' => [1, 0, 0, 0],
            'z' => [0, 1, 0, 0],
            'x' => [1, 1, 0, 0],
            'L' => [0, 0, 1, 0],
            'H' => [1, 0, 1, 0],
            'W' => [1, 1, 1, 0],
            'U' => [1, 1, 0, 1],
            '-' => [1, 1, 1, 1],
            other => panic!("no level: {other}"),
        };
        for (plane, bit) in planes.iter_mut().zip(code) {
            if let Some(word) = plane.get_mut(wire / 64) {
                *word |= bit << (wire % 64);
            }
        }
    }
    planes
}

impl BankTake {
    /// Recorded in a memory store; for [BankEnd::Cut] in a project file of a temporary folder, which is then opened again,
    /// as after a crash.
    ///
    /// # Panics
    ///
    /// When the store does not take it.
    pub fn record(&self) -> StoredBank {
        let folder = (self.ends == BankEnd::Cut).then(|| Arc::new(tempfile::tempdir().expect("a temporary folder")));
        let path = folder.as_ref().map(|folder| folder.path().join("p.wwt"));
        let open = || {
            let options = StoreOptions::deterministic();
            let store = match &path {
                Some(path) => Store::open(path, options),
                None => Store::memory(options, MemoryBound::default()),
            };
            Arc::new(store.expect("a store"))
        };
        let mut store = open();
        let def = self.definition();
        let tracks: Vec<StoreTrack> = self.runs.iter().enumerate().map(|(n, run)| self.write_run(&store, n, run, &def)).collect();
        if folder.is_some() {
            // the file is free for the next writer once nothing holds the store
            drop(store);
            store = open();
        }
        let end = self.runs.last().map_or(0, |(_, known_to)| *known_to);
        let input = RecordedInput { first_item: 0, end_item: u64::MAX, shift: 0 };
        let track = TrackOwned {
            name: "Core".to_owned(),
            source: "Bench FPGA".to_owned(),
            clock: Clock {
                ticks_per_second: Ratio { num: TICKS, den: 1 },
                start: 0,
                wall_zero: Some(1_763_200_000_000_000_000),
            },
            facts: Vec::new(),
            shape: ShapeOwned::SignalBlocks {
                signals: u32::try_from(self.def.signals.len()).expect("a small bank"),
                picked: Vec::new(),
                end,
                inputs: tracks.iter().map(|_| input).collect(),
            },
        };
        StoredBank { track, store, tracks, _folder: folder }
    }

    fn definition(&self) -> TrackDefOwned {
        TrackDefOwned {
            number: TrackNum::new(1),
            key: ww_tape::track_key(0xe4b7, &[Segment::Name("signals")]),
            clock: ClockNum::new(1),
            dimensions: vec![],
            items: ItemsOwned::RawBytes,
            label: "signals".into(),
            repeat: TrackRepeat::Stream,
            kind: TrackKindOwned::Levels(self.def.clone()),
            owner: [0; 32],
            relations: vec![],
            defined_twice: false,
        }
    }

    fn write_run(&self, store: &Arc<Store>, n: usize, (ops, known_to): &(Vec<BankOp>, i64), def: &TrackDefOwned) -> StoreTrack {
        let record = RunRecordOwned {
            producer: ProducerOwned {
                id: format!("testkit-{n}"),
                version: FullVersionOwned::new("eventfull_export_testkit".into(), VersionOwned::new(0, 1, 0)),
                git_sha: String::new(),
            },
            settings: None,
            inputs: vec![],
            covers: None,
            application: None,
            aliases: vec![],
            covers_parts: vec![],
        };
        let mut writer = store.begin_run(&record, RunOptions::deterministic()).expect("a run begins");
        let clock = StoreClock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into());
        writer.add_clock(&clock.expect("a clock")).expect("the first clock");
        // a run begins with what it is first told, so that runs follow one another
        let start = ops.first().map_or(0, |op| match *op {
            BankOp::Set(_, tick, _) | BankOp::Lose(_, tick) => tick,
        });
        let mut bank = writer.add_bank_track(def, Tick(start), BankOptions::default()).expect("a bank");
        for op in ops {
            match *op {
                BankOp::Set(signal, tick, letters) => {
                    let [value, other, weak, special] = planes(letters);
                    let has = |plane: &[u64]| plane.iter().any(|word| *word != 0);
                    let levels = Planes {
                        value: &value,
                        other: has(&other).then_some(&other[..]),
                        strength: (has(&weak) || has(&special)).then_some(Strength { weak: &weak, special: &special }),
                    };
                    bank.push(signal, &[tick], levels).expect("a change");
                    if self.is_cut_often {
                        bank.advance(Tick(tick)).expect("up to the change");
                        bank.seal().expect("a chunk");
                    }
                }
                BankOp::Lose(signal, tick) => bank.gap(signal, Tick(tick), GapCause::LOST).expect("a gap"),
            }
        }
        bank.advance(Tick(*known_to)).expect("up to the end");
        bank.seal().expect("a chunk");
        drop(bank);
        let track = StoreTrack {
            number: TrackNum::new(1),
            run: writer.id(),
            id: track_def_id(def),
            first_item: ItemNum::ZERO,
            known_to: None,
        };
        match self.ends {
            BankEnd::Closed => {
                writer.close(CloseAs::Closed).expect("the run closes");
            }
            BankEnd::Aborted(why) => {
                writer.close(CloseAs::Aborted { why }).expect("the run aborts");
            }
            BankEnd::Cut => drop(writer),
        }
        track
    }
}

/// A bank of digital signals in a store: what an app gives a module that takes recorded blocks.
#[derive(Clone)]
pub struct StoredBank {
    /// What it is. A test changes it: the signals picked, the end.
    pub track: TrackOwned,
    /// Where it is.
    pub store: Arc<Store>,
    /// The track of each run.
    pub tracks: Vec<StoreTrack>,
    /// Where the project file lies, removed once the last clone is gone; after `store`, which holds the file open.
    _folder: Option<Arc<tempfile::TempDir>>,
}

impl BlockSource for StoredBank {
    fn track(&self) -> &TrackOwned {
        &self.track
    }

    fn blocks(&mut self, input: usize) -> Result<Recording, SourceError> {
        let track = *self.tracks.get(input).ok_or("no such input")?;
        let mut source = StoreSource::new(Arc::clone(&self.store), vec![track], Pressure::Everything);
        let input = source.inputs()?.pop().ok_or("the store names no input")?;
        Ok(Recording { input, source: Blocks::new(source) })
    }

    fn items(&mut self, input: usize) -> Result<Items, SourceError> {
        let track = *self.tracks.get(input).ok_or("no such input")?;
        Ok(items(StoreReader::new(&self.store, &[track], Pressure::Everything)?))
    }
}
