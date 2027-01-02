//! A small design's simulation as a bank of digital signals (CORE-284): what signal lanes draw (TL-394).
//!
//! A core reads words from a flash over a serial bus, [CYCLE] ns a clock cycle. Every level is there: the flash's data line
//! is not driven between words (Z), the data bus is unknown while it turns around (X), a line with a weak pull (H), one
//! nothing ever drives (U). Line `irq` is unknown once for half a cycle, at [LONE_X], and `enable` is not known over [LOST].
//!
//! [begin] leaves the run open for a live design; [write()] closes it after [CYCLES] cycles.

use eventfull_core::{RunId, TrackId};
use eventfull_store::{BankOptions, BankWriter, CloseAs, RunOptions, Store, StoreWriter};
use eventfull_time::{Clock, ClockMap, Tick};
use shrink_wrap::prelude::UNib32;
use ww_tape::bank::{
    LevelsDefOwned, ScopeDefOwned, SignalDefOwned, SignalLevels, SignalNameOwned, ValueNameOwned, ValueNamesOwned, WireRange,
};
use ww_tape::levels::{GapCause, Planes, Strength};
use ww_tape::{TrackDefOwned, TrackKindOwned};

use crate::{SampleError, ns_clock, record};

/// Nanoseconds of a clock cycle.
pub const CYCLE: i64 = 1_000_000;
/// The cycles [write()] writes: 2 s.
pub const CYCLES: i64 = 2_000;
/// The tick from which `irq` is unknown for half a cycle.
pub const LONE_X: i64 = 1_300 * CYCLE;
/// The ticks over which `enable` is not known.
pub const LOST: (i64, i64) = (900 * CYCLE, 1_000 * CYCLE);
/// The bank's label.
pub const LABEL: &str = "flash_read";

/// The signals' numbers in the bank.
pub mod signal {
    /// The clock.
    pub const CLK: u32 = 0;
    /// The reset, low while the design starts.
    pub const RST_N: u32 = 1;
    /// The core's state, 2 wires, its values named.
    pub const STATE: u32 = 2;
    /// The address, 16 wires.
    pub const ADDR: u32 = 3;
    /// The data bus, 8 wires: Z while nothing drives it, X while it turns around.
    pub const DATA: u32 = 4;
    /// The flash's select line, low while it is read.
    pub const CS_N: u32 = 5;
    /// The serial clock.
    pub const SCK: u32 = 6;
    /// Data to the flash.
    pub const MOSI: u32 = 7;
    /// Data from the flash, Z while it is not selected.
    pub const MISO: u32 = 8;
    /// A line pulled up weakly: 0 or H.
    pub const SDA: u32 = 9;
    /// An interrupt, unknown once at [super::LONE_X].
    pub const IRQ: u32 = 10;
    /// A line not known over [super::LOST].
    pub const ENABLE: u32 = 11;
    /// A line nothing drives: U.
    pub const SPARE: u32 = 12;
}

/// Each signal's wires, levels and name, and the scope it stands in: a place in [SCOPES] plus 1.
const SIGNALS: [(u32, SignalLevels, &str, u32); 13] = [
    (1, SignalLevels::Two, "clk", 1),
    (1, SignalLevels::Four, "rst_n", 1),
    (2, SignalLevels::Four, "state", 2),
    (16, SignalLevels::Four, "addr", 2),
    (8, SignalLevels::Four, "data", 2),
    (1, SignalLevels::Two, "cs_n", 3),
    (1, SignalLevels::Two, "sck", 3),
    (1, SignalLevels::Four, "mosi", 3),
    (1, SignalLevels::Four, "miso", 3),
    (1, SignalLevels::Nine, "sda", 1),
    (1, SignalLevels::Four, "irq", 1),
    (1, SignalLevels::Four, "enable", 1),
    (1, SignalLevels::Nine, "spare", 1),
];
/// Each scope's name and the one around it, a place plus 1.
const SCOPES: [(&str, u32); 3] = [("top", 0), ("core", 1), ("flash", 1)];
/// The names of the core's states.
const STATES: [(&str, &str); 4] = [("00", "IDLE"), ("01", "READ"), ("10", "TURN"), ("11", "DONE")];
/// Cycles from one word read to the next.
const WORD: i64 = 64;
/// The cycles the reset lasts.
const RESET: i64 = 20;

/// The bank's definition on clock `clock` of its run.
pub fn def(clock: u32) -> TrackDefOwned {
    let signals = SIGNALS.iter().zip(0..).map(|((width, levels, ..), number)| SignalDefOwned {
        width: UNib32(*width),
        levels: *levels,
        type_name: String::new(),
        value_names: UNib32(u32::from(number == signal::STATE)),
    });
    let name = |signal: u32, scope: u32, name: &str, width: u32| SignalNameOwned {
        signal: UNib32(signal),
        scope: UNib32(scope),
        name: name.to_owned(),
        range: (width > 1).then(|| WireRange { left: i32::try_from(width).unwrap_or(i32::MAX) - 1, right: 0 }),
    };
    let mut names: Vec<_> = SIGNALS.iter().zip(0..).map(|((w, _, n, s), i)| name(i, *s, n, *w)).collect();
    // the clock has a second name inside the core
    names.push(name(signal::CLK, 2, "clk_i", 1));
    TrackDefOwned {
        number: ww_tape::TrackNum::new(1),
        key: ww_tape::track_key(0x10_61c, &[ww_tape::Segment::Name(LABEL)]),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: Vec::new(),
        items: ww_tape::ItemsOwned::RawBytes,
        label: LABEL.into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Levels(LevelsDefOwned {
            signals: signals.collect(),
            scopes: SCOPES
                .iter()
                .map(|(name, parent)| ScopeDefOwned {
                    parent: UNib32(*parent),
                    name: (*name).to_owned(),
                    kind: "module".into(),
                })
                .collect(),
            names,
            value_names: vec![ValueNamesOwned {
                names: STATES
                    .iter()
                    .map(|(l, n)| ValueNameOwned { levels: (*l).to_owned(), name: (*n).to_owned() })
                    .collect(),
            }],
            early: 0,
        }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// The word read at address `address`.
fn word(address: i64) -> i64 {
    (address.wrapping_mul(0x9e37_79b9) >> 11) & 0xff
}

/// The levels of `value`'s lowest `width` bits, the highest first.
fn bits(value: i64, width: u32) -> String {
    (0..width).rev().map(|i| if value >> i & 1 == 1 { '1' } else { '0' }).collect()
}

/// The data bus at cycle `at` of the read of `address`: it turns around through X, and nobody drives it else.
fn data(address: i64, at: i64, in_reset: bool) -> String {
    match at {
        40..44 if !in_reset => "X".repeat(8),
        44..56 if !in_reset => bits(word(address), 8),
        _ => "Z".repeat(8),
    }
}

/// What signal `number` is in half `half` of cycle `cycle`: a letter of `01ZXLHWU-` a wire, the highest first. None
/// where it is not known.
pub fn level(number: u32, cycle: i64, half: i64) -> Option<String> {
    let in_reset = cycle < RESET;
    let (read, at) = ((cycle - RESET).div_euclid(WORD), (cycle - RESET).rem_euclid(WORD));
    let is_read = !in_reset && (8..40).contains(&at);
    let address = 0x1000 + 4 * read;
    // a wire's letter as it is, a value as bits
    let wire = |on: bool| if on { "1" } else { "0" }.to_owned();
    Some(match number {
        signal::CLK => wire(half == 0),
        signal::RST_N if cycle < 2 => "X".to_owned(),
        signal::STATE if cycle < 4 => "XX".to_owned(),
        signal::STATE => match at {
            8..40 if is_read => "01",
            40..44 if !in_reset => "10",
            44..56 if !in_reset => "11",
            _ => "00",
        }
        .to_owned(),
        signal::ADDR if in_reset => "X".repeat(16),
        signal::ADDR => bits(address, 16),
        signal::DATA => data(address, at, in_reset),
        signal::CS_N => wire(!is_read),
        signal::SCK => wire(is_read && half == 1),
        signal::MOSI => wire(is_read && at < 24 && address >> (23 - at) & 1 == 1),
        signal::MISO if !is_read => "Z".to_owned(),
        signal::MISO if at < 24 => "X".to_owned(),
        signal::MISO => wire(word(address) >> ((39 - at) / 2) & 1 == 1),
        signal::SDA => if cycle % 200 < 40 && cycle % 7 < 3 { "0" } else { "H" }.to_owned(),
        signal::IRQ if cycle * CYCLE == LONE_X && half == 0 => "X".to_owned(),
        signal::IRQ => wire(cycle % 400 > 390),
        signal::ENABLE if (LOST.0..LOST.1).contains(&(cycle * CYCLE)) => return None,
        signal::RST_N | signal::ENABLE => wire(!in_reset),
        _ => "U".to_owned(),
    })
}

/// A design still running: its signals in an open run.
pub struct LiveLogic {
    bank: BankWriter,
    writer: StoreWriter,
    /// The bank's track.
    pub track: TrackId,
    /// The run.
    pub run: RunId,
    /// The next cycle to write
    next: i64,
}

impl LiveLogic {
    /// Goes on for `cycles` clock cycles: the signals are told up to there.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn go_on(&mut self, cycles: i64) -> Result<(), SampleError> {
        for cycle in self.next..self.next + cycles {
            for half in 0..2 {
                let at = Tick(cycle * CYCLE + half * CYCLE / 2);
                for number in 0..SIGNALS.len() as u32 {
                    match level(number, cycle, half) {
                        Some(letters) => push(&mut self.bank, number, at, &letters)?,
                        None => self.bank.gap(number, at, GapCause::LOST)?,
                    }
                }
            }
        }
        self.next += cycles;
        self.bank.advance(Tick(self.next * CYCLE))?;
        Ok(())
    }

    /// Goes on at clock cycle `cycle`: the signals are not known before it. Only before the first [Self::go_on].
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn skip_to(&mut self, cycle: i64) -> Result<(), SampleError> {
        self.bank.restart(Tick(cycle * CYCLE), GapCause::NOT_RECORDED)?;
        self.next = cycle;
        Ok(())
    }

    /// Writes what is held so far as a chunk.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn seal(&mut self) -> Result<(), SampleError> {
        Ok(self.bank.seal()?)
    }

    /// The tick it is told up to.
    pub fn end(&self) -> Tick {
        Tick(self.next * CYCLE)
    }

    /// Closes the run.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn close(mut self) -> Result<(), SampleError> {
        drop(self.bank);
        self.writer.close(CloseAs::Closed)?;
        Ok(())
    }
}

/// Pushes the levels `letters` of a signal, the highest wire first.
fn push(bank: &mut BankWriter, number: u32, at: Tick, letters: &str) -> Result<(), SampleError> {
    let [mut value, mut other, mut weak, mut special] = [0_u64; 4];
    for (wire, letter) in letters.chars().rev().enumerate() {
        let bit = 1_u64 << wire;
        let (v, o, w, s) = match letter {
            '0' => (0, 0, 0, 0),
            '1' => (1, 0, 0, 0),
            'Z' => (0, 1, 0, 0),
            'H' => (1, 0, 1, 0),
            'U' => (1, 1, 0, 1),
            _ => (1, 1, 0, 0),
        };
        value |= bit * v;
        other |= bit * o;
        weak |= bit * w;
        special |= bit * s;
    }
    let levels = Planes {
        value: &[value],
        other: Some(&[other]),
        strength: Some(Strength { weak: &[weak], special: &[special] }),
    };
    bank.push(number, &[at.0], levels)?;
    Ok(())
}

/// Begins the design's run in `store` and makes it current; nothing is told yet.
///
/// # Errors
///
/// The store refused.
pub fn begin(store: &Store) -> Result<LiveLogic, SampleError> {
    begin_on(store, &ns_clock()?, LABEL)
}

/// [begin] in the run `name`, its signals on `clock`.
///
/// # Errors
///
/// The store refused.
pub fn begin_on(store: &Store, clock: &Clock, name: &str) -> Result<LiveLogic, SampleError> {
    let mut r = record();
    r.producer.git_sha = name.into();
    let mut writer = store.begin_run(&r, RunOptions::deterministic())?;
    let clock = writer.add_clock(clock)?;
    let bank = writer.add_bank_track(&def(clock), Tick(0), BankOptions::default())?;
    let (track, run) = (bank.id(), writer.id());
    store.set_current(run)?;
    Ok(LiveLogic { bank, writer, track, run, next: 0 })
}

/// Writes the design's closed run of [CYCLES] cycles into `store`: its run and the bank's track.
///
/// # Errors
///
/// The store refused.
pub fn write(store: &Store) -> Result<(RunId, TrackId), SampleError> {
    let mut live = begin(store)?;
    live.go_on(CYCLES)?;
    let of = (live.run, live.track);
    live.close()?;
    Ok(of)
}

/// The definition of the bank `label` on clock `clock` of its run: `scopes` scopes, `block_0` and on, of `signals` wires
/// each, `s0` and on.
fn blocks_def(label: &str, clock: u32, (scopes, signals): (u32, u32)) -> TrackDefOwned {
    let wire = SignalDefOwned {
        width: UNib32(1),
        levels: SignalLevels::Two,
        type_name: String::new(),
        value_names: UNib32(0),
    };
    let count = scopes * signals;
    TrackDefOwned {
        key: ww_tape::track_key(0x10_61c, &[ww_tape::Segment::Name(label)]),
        label: label.into(),
        kind: TrackKindOwned::Levels(LevelsDefOwned {
            signals: vec![wire; count as usize],
            scopes: (0..scopes)
                .map(|i| ScopeDefOwned {
                    parent: UNib32(0),
                    name: format!("block_{i}"),
                    kind: String::new(),
                })
                .collect(),
            names: (0..count)
                .map(|i| SignalNameOwned {
                    signal: UNib32(i),
                    scope: UNib32(i / signals + 1),
                    name: format!("s{}", i % signals),
                    range: None,
                })
                .collect(),
            value_names: Vec::new(),
            early: 0,
        }),
        ..def(clock)
    }
}

/// Writes a closed run with the bank `label` of `scopes` scopes, `block_0` and on, of `signals` wires each, `s0` and on,
/// into `store`: the bank's track. Every wire is 0 and goes to 1 at its number in milliseconds.
///
/// # Errors
///
/// The store refused.
pub fn write_blocks(store: &Store, label: &str, (scopes, signals): (u32, u32)) -> Result<TrackId, SampleError> {
    let mut r = record();
    r.producer.git_sha = label.into();
    let mut writer = store.begin_run(&r, RunOptions::deterministic())?;
    let clock = writer.add_clock(&ns_clock()?)?;
    let mut bank = writer.add_bank_track(&blocks_def(label, clock, (scopes, signals)), Tick(0), BankOptions::default())?;
    let count = scopes * signals;
    for i in 0..count {
        bank.push_word(i, Tick(0), 0)?;
        bank.push_word(i, Tick(i64::from(i + 1) * 1_000_000), 1)?;
    }
    bank.advance(Tick(i64::from(count + 2) * 1_000_000))?;
    let track = bank.id();
    drop(bank);
    let run = writer.id();
    writer.close(CloseAs::Closed)?;
    store.set_current(run)?;
    Ok(track)
}

/// Writes a closed run with a bank of one scope, `block_0`, on `clock`, which `map` joins to the reference clock (TL-394),
/// and makes it current: its run and the bank's track.
///
/// Signal `s0` and on for each list of `edges`: 0 from tick 0 on, and
/// the other level at each tick of its list; all are told up to tick `end`. Two runs have the same bank.
///
/// # Errors
///
/// The store refused.
pub fn write_mapped(
    store: &Store,
    (clock, map): (&Clock, &ClockMap),
    edges: &[&[i64]],
    end: Tick,
) -> Result<(RunId, TrackId), SampleError> {
    let mut r = record();
    r.producer.git_sha = clock.label().into();
    let mut writer = store.begin_run(&r, RunOptions::deterministic())?;
    let number = writer.add_clock(clock)?;
    writer.add_clock(&ns_clock()?)?;
    writer.add_map(map)?;
    let def = blocks_def("mapped", number, (1, edges.len() as u32));
    let mut bank = writer.add_bank_track(&def, Tick(0), BankOptions::default())?;
    for (edges, number) in edges.iter().zip(0..) {
        bank.push_word(number, Tick(0), 0)?;
        for (edge, level) in edges.iter().zip([1, 0].into_iter().cycle()) {
            bank.push_word(number, Tick(*edge), level)?;
        }
    }
    bank.advance(end)?;
    let (track, run) = (bank.id(), writer.id());
    drop(bank);
    writer.close(CloseAs::Closed)?;
    store.set_current(run)?;
    Ok((run, track))
}
