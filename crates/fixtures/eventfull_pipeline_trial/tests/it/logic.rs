//! Banks of digital signals in and out of a pipeline: the same steps as a read of the recording itself gives (FEED-11).

use std::collections::BTreeMap;

use eventfull_feed_api::HowOwned;
use eventfull_feed_store::StoreTrack;
use eventfull_pipeline::NoSettings;
use eventfull_pipeline_api::RequestOwned;
use eventfull_pipeline_host::{Linked, offered};
use eventfull_pipeline_testkit::{Held, HeldLevel, Outcome, Recording, Tape, check_pipeline, held, job, linked};
use eventfull_pipeline_trial::{Logged, PICKED, module, steps};
use eventfull_signal_store::RunSignals;
use eventfull_store::{BankOptions, BankWriter, Pressure, Store};
use eventfull_time::{Tick, TickSpan};
use exact_units::Index;
use shrink_wrap::prelude::UNib32;
use ww_tape::bank::{LevelsDefOwned, SignalDefOwned, SignalLevels};
use ww_tape::levels::{GapCause, Planes};
use ww_tape::{ClockNum, ItemsOwned, Segment, TrackDefOwned, TrackKindOwned, TrackNum, TrackRepeat, track_key};

use crate::PROGRAM;
use crate::live::{Live, Time, memory, run_of, settle};

/// All signals of the bank.
pub(crate) const ALL: [u32; 5] = [0, 1, 2, 3, 4];
/// The wires of each signal.
const WIDTHS: [u32; 5] = [1, 1, 8, 33, 64];

fn bank() -> LevelsDefOwned {
    let signal = |width: &u32| SignalDefOwned {
        width: UNib32(*width),
        levels: SignalLevels::Two,
        type_name: String::new(),
        value_names: UNib32(0),
    };
    LevelsDefOwned {
        signals: WIDTHS.iter().map(signal).collect(),
        scopes: vec![],
        names: vec![],
        value_names: vec![],
        early: 0,
    }
}

/// Numbers that look random and are the same for a seed.
struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % n
    }

    fn small(&mut self, n: i64) -> i64 {
        self.below(n.unsigned_abs()).cast_signed()
    }
}

/// Writes one more stretch of a bank: changes, signals that are lost, a pause, or nothing but time. Chunks end anywhere.
/// Says whether anything is known of it, so not after a pause.
fn write(bank: &mut BankWriter, random: &mut Random) -> bool {
    let from = bank.known_to().0;
    if random.below(5) == 0 {
        bank.seal().expect("a chunk");
    }
    if from > 0 && random.below(12) == 0 {
        bank.restart(Tick(from + 1 + random.small(40)), GapCause::NOT_RECORDED).expect("later");
        return false;
    }
    let to = from + 1 + random.small(60);
    for (signal, width) in (0..).zip(WIDTHS) {
        let mut ticks: Vec<i64> = (0..random.below(5)).map(|_| from + random.small(to - from)).collect();
        ticks.sort_unstable();
        for tick in &ticks {
            let level = random.below(u64::MAX) >> (64 - width);
            bank.push(signal, &[*tick], Planes::of_value(&[level])).expect("in order");
        }
        if random.below(15) == 0 {
            let at = ticks.last().copied().unwrap_or(from);
            bank.gap(signal, Tick(at), GapCause::LOST).expect("in order");
        }
    }
    bank.advance(Tick(to)).expect("in order");
    true
}

pub(crate) fn recorded(seed: u64) -> Recording {
    let mut random = Random(seed);
    let signals = bank();
    let write_all = |bank: &mut BankWriter| {
        for _ in 0..60 {
            write(bank, &mut random);
        }
    };
    Tape::new().bank("bank", signals, write_all).closed()
}

/// What `signals` of the recording do, read in this process by the store's own reader.
pub(crate) fn in_process(recording: &Recording, signals: &[u32]) -> Vec<(i64, Logged)> {
    let (store, tracks) = recording.stored();
    read(store, tracks.first().expect("a bank"), signals)
}

/// The same of the bank `track` in `store`, up to where it is known.
fn read(store: &Store, track: &StoreTrack, signals: &[u32]) -> Vec<(i64, Logged)> {
    let bank = RunSignals::open(store, track.run).expect("the run").bank(store, track.id).expect("a bank");
    let mut all = Vec::new();
    for signal in signals {
        let read = bank.signal(Index::new(*signal)).expect("a signal");
        let known_to = eventfull_pipeline::signal::SignalRead::known_to(&read);
        let span = TickSpan::new(Tick(0), known_to).expect("it goes on");
        let mut is_known = false;
        steps::<eventfull_pipeline::signal::ReadError>(&read, span, &mut is_known, |at, did| {
            all.push((at.0, Logged::of(*signal, did)));
            Ok(())
        })
        .expect("the store reads");
    }
    all.sort_by_key(|(at, logged)| (*at, logged.signal));
    all
}

pub(crate) fn logged(outcome: &Outcome) -> Vec<(i64, Logged)> {
    outcome.track("Steps").read::<Logged>().into_iter().map(|((at, _), logged)| (at, logged)).collect()
}

/// What the bank that came out does, as the steps of its signals.
pub(crate) fn copied(track: &Held) -> Vec<(i64, Logged)> {
    let mut all = Vec::new();
    for (signal, levels) in &track.signals {
        let mut was_known = false;
        for HeldLevel { tick, level } in levels {
            let is_known = level.is_some();
            let level = level.as_ref().map_or(0, |level| level.levels().value.first().copied().unwrap_or_default());
            let what = if is_known { 1 + u8::from(was_known) } else { 0 };
            if is_known || was_known {
                all.push((*tick, Logged { signal: *signal, what, level }));
            }
            was_known = is_known;
        }
    }
    all.sort_by_key(|(at, logged)| (*at, logged.signal));
    all
}

/// The last of what is said of each signal at each tick, where a gap of no ticks is none.
pub(crate) fn settled(all: &[(i64, Logged)]) -> BTreeMap<(i64, u32), (bool, u64)> {
    let mut is = BTreeMap::<u32, (bool, u64)>::new();
    let mut settled = BTreeMap::new();
    for (at, logged) in all {
        settled.insert((*at, logged.signal), (logged.what != 0, logged.level));
    }
    settled.retain(|(_, signal), now| is.insert(*signal, *now) != Some(*now));
    settled
}

/// `check_pipeline` runs it in the app, in turns of several sizes and as a program, and with stretches missing.
#[test]
fn a_decoder_gives_the_steps_that_a_read_of_the_recording_gives() {
    for seed in 1..=4 {
        let recording = recorded(seed);
        let given = check_pipeline(&module(), "logic", &NoSettings {}, (&recording, &[1]), &[true; 2], Some(PROGRAM));
        assert_eq!(given.how, HowOwned::Finished);
        let expected = in_process(&recording, &ALL);
        assert!(expected.len() > 100, "the bank does something");
        assert_eq!(logged(&given), expected, "seed {seed}");
        assert_eq!(settled(&copied(given.track("Copy"))), settled(&expected), "the bank that comes out, seed {seed}");
        // where something is missing nothing is known: the last level does not go on
        let gappy = recording.with_gaps(seed);
        let request = job("logic", &NoSettings {}, (&gappy, &[1]), &[true; 2]);
        let given = linked(&module(), &request, &gappy).expect("it runs");
        let lacks = in_process(&gappy, &ALL);
        let lost = |all: &[(i64, Logged)]| all.iter().filter(|(_, logged)| logged.what == 0).count();
        assert!(lost(&lacks) > lost(&expected), "more is missing");
        assert_eq!(logged(&given), lacks, "seed {seed}, with gaps");
    }
}

/// While the bank is written: at each pause of its writer all is out that is known.
#[test]
fn a_decoder_follows_a_bank_that_is_still_written() {
    for seed in 11..=14 {
        let mut random = Random(seed);
        let (mut live, into) = (Live::new(memory()), memory());
        let def = TrackDefOwned {
            number: TrackNum::new(1),
            key: track_key(0xfeed, &[Segment::Name("bank")]),
            clock: ClockNum::new(1),
            dimensions: vec![],
            items: ItemsOwned::RawBytes,
            label: "bank".into(),
            repeat: TrackRepeat::Stream,
            kind: TrackKindOwned::Levels(bank()),
            owner: [0; 32],
            relations: vec![],
            defined_twice: false,
        };
        let mut writer = live.writer.add_bank_track(&def, Tick(0), BankOptions::default()).expect("a bank");
        live.add(&def);
        let track = *live.tracks.first().expect("the bank");
        let runs = live.runs(Pressure::Everything, &into);
        let request = RequestOwned {
            pipeline: "logic".into(),
            settings: vec![],
            tracks: offered(&runs, &[1]).expect("the track fits"),
            on: vec![true; 2],
            wait_max: None,
        };
        let mut job = Linked::begin(&module(), &request, runs, Time::default().now()).expect("it begins");
        let run = run_of(&job);
        for step in 0..60 {
            let is_known = write(&mut writer, &mut random);
            assert_eq!(settle(&mut job), None, "the bank goes on");
            let given = Outcome { how: HowOwned::Finished, tracks: held(&into, run) };
            if is_known {
                assert_eq!(logged(&given), read(&live.store, &track, &ALL), "seed {seed}, step {step}");
            }
        }
        drop(writer);
        live.close();
        assert_eq!(settle(&mut job), Some(HowOwned::Finished));
        let given = Outcome { how: HowOwned::Finished, tracks: held(&into, run) };
        let expected = read(&live.store, &track, &ALL);
        assert_eq!(logged(&given), expected, "seed {seed}");
        assert_eq!(settled(&copied(given.track("Copy"))), settled(&expected), "seed {seed}");
    }
}

#[test]
fn a_decoder_gets_only_the_signals_it_picked() {
    let recording = recorded(5);
    let given = check_pipeline(&module(), "logic-some", &NoSettings {}, (&recording, &[1]), &[true; 2], Some(PROGRAM));
    let expected = in_process(&recording, &PICKED);
    assert_eq!(logged(&given), expected);
    assert_eq!(settled(&copied(given.track("Copy"))), settled(&expected), "of the others nothing is known");
}

#[test]
fn a_bank_that_comes_out_can_be_off() {
    let recording = recorded(6);
    let given = check_pipeline(&module(), "logic", &NoSettings {}, (&recording, &[1]), &[true, false], Some(PROGRAM));
    assert_eq!(logged(&given), in_process(&recording, &ALL), "the steps come all the same");
    assert!(given.tracks.iter().all(|track| track.signals.is_empty()), "no bank comes out");
}
