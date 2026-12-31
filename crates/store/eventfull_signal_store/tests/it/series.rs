//! What only a series has: chunks, samples between ticks, damage, a memory bound, a writer that goes on.

use std::ops::ControlFlow;

use eventfull_core::TrackId;
use eventfull_signal::{At, Edge, GapCause, Level, LevelsBuf, Repeats, SignalInfo, SignalRead};
use eventfull_signal_store::{OpenError, RunSignals};
use eventfull_signal_testkit::{Event, Random, steps_of};
use eventfull_store::{BitsPart, MEMORY_BYTES_MIN, MemoryBound, RunOptions};
use eventfull_time::{ClockKey, Tick, TickSpan, Ticks};
use exact_units::Ratio64;
use ww_tape::Element;

use crate::written::{IN_SAMPLES, Place, Written};

const CLOCK: ClockKey = ClockKey(7);

fn memory() -> Place {
    Place::Memory(MemoryBound::dropping(1 << 30))
}

fn ratio(num: u64, den: u64) -> Ratio64 {
    Ratio64::new(num, den).expect("a period")
}

fn small_chunks() -> RunOptions {
    RunOptions { chunk_bytes: 256, ..RunOptions::deterministic() }
}

fn levels(sample: &[bool]) -> Vec<Level> {
    sample.iter().map(|bit| Level::ALL[usize::from(*bit)]).collect()
}

/// Samples of `lanes` channels, one of which turns once in `every` samples.
fn random_samples(random: &mut Random, count: usize, lanes: usize, every: usize) -> Vec<Vec<bool>> {
    let mut sample = vec![false; lanes];
    (0..count)
        .map(|_| {
            if random.one_in(every) {
                let lane = random.below(lanes);
                sample[lane] = !sample[lane];
            }
            sample.clone()
        })
        .collect()
}

/// The changes between `samples`, the first at tick 0, `period` apart, each at its tick rounded down.
fn changes_of(samples: &[Vec<bool>], (num, den): (i64, i64)) -> Vec<Event> {
    let changed = |i: &usize| samples[*i] != samples[i - 1];
    let change = |i: usize| Event::Change { tick: i as i64 * num / den, level: levels(&samples[i]) };
    (1..samples.len()).filter(changed).map(change).collect()
}

#[test]
fn a_change_lies_at_its_sample_over_chunk_ends_and_between_ticks() {
    for (lanes, every, period) in [
        (1, 3, (1, 1)),
        (3, 50, (62_500, 3)),
        (8, 2, (5, 2)),
        (17, 9, (7, 1)),
        (70, 40, (10, 3)),
    ] {
        let samples = random_samples(&mut Random::new(lanes as u64), 5_000, lanes, every);
        let place = if lanes == 3 { Place::file() } else { memory() };
        let shape = (lanes as u32, ratio(period.0, period.1));
        let mut w = Written::begin_as(place, (CLOCK, Element::Bool), shape, 0, small_chunks());
        w.series().push_samples(&samples.concat()).expect("samples");
        let period = (period.0 as i64, period.1 as i64);
        let last = 4_999 * period.0 / period.1;
        let mut expected = changes_of(&samples, period);
        // the last samples are in no chunk yet
        let signal = w.signal();
        assert_eq!(signal.info().early, Ticks((period.0 + period.1 - 1) / period.1));
        assert_eq!(signal.known_to(), Tick(last + 1));
        expected.insert(0, Event::Start { at: 1, level: Some(levels(&samples[0])) });
        expected.push(Event::Held(last + 1));
        assert_eq!(steps_of(&signal, 1, last + 9, Repeats::All), expected, "{lanes} lanes, still written");
        w.close();
        expected.pop();
        expected.push(Event::End(last + 1));
        assert_eq!(steps_of(&w.signal(), 1, last + 9, Repeats::All), expected, "{lanes} lanes, closed");
    }
}

#[test]
fn a_quiet_series_costs_a_look_per_chunk() {
    let mut w = Written::begin(memory(), CLOCK, (1, ratio(1, 1)), 0);
    let quiet = vec![false; 1 << 20];
    for _ in 0..8 {
        w.series().push_samples(&quiet).expect("samples");
    }
    w.series().push_samples(&[true]).expect("a sample");
    w.close();
    let end = 8 << 20;
    let run = w.store.read_run(w.run).expect("the run");
    let chain = run.chain_of(w.track);
    let chunks = chain.chunks(w.track).expect("chunks").len();
    let mut parts = 0;
    let count = &mut |part: BitsPart<'_>| {
        assert!(matches!(part, BitsPart::Held { .. }), "every sample is there");
        parts += 1;
        ControlFlow::Continue(())
    };
    chain.visit_bits(w.track, 0..end + 1, count).expect("it reads");
    assert_eq!(parts, chunks, "a chunk is one part");
    let steps = steps_of(&w.signal(), 1, end as i64 + 1, Repeats::Last);
    let change = Event::Change { tick: end as i64, level: vec![Level::ALL[1]] };
    assert_eq!(steps[1..], [change, Event::End(end as i64 + 1)]);
}

/// Five chunks of ten samples, each sample another level than the one before.
fn five_chunks() -> Written {
    let mut w = five_open_chunks();
    w.close();
    w
}

fn five_open_chunks() -> Written {
    let mut w = Written::begin(Place::file(), CLOCK, (1, ratio(2, 1)), 0);
    for _ in 0..5 {
        for i in 0..10 {
            w.series().push_samples(&[i % 2 == 1]).expect("a sample");
        }
        w.series().seal().expect("a chunk ends");
    }
    w
}

fn gaps(events: &[Event]) -> Vec<(i64, i64, GapCause)> {
    let of = |e: &Event| match e {
        Event::Gap { start, end, cause, .. } => Some((*start, *end, *cause)),
        _ => None,
    };
    events.iter().filter_map(of).collect()
}

#[test]
fn a_damaged_chunk_is_a_gap_wherever_its_byte_is() {
    // in the samples, in the chunk's head
    for from_end in [IN_SAMPLES, 30] {
        let w = five_chunks();
        w.damage(&[20], from_end);
        let steps = steps_of(&w.signal(), 0, 100, Repeats::Last);
        // samples 20 to 29; the level of sample 19 holds up to its own tick only
        assert_eq!(
            gaps(&steps),
            [(0, 0, GapCause::NotStarted), (39, 60, GapCause::Damaged)],
            "{from_end} bytes from the end"
        );
        let changes = steps.iter().filter(|s| matches!(s, Event::Change { .. })).count();
        assert_eq!(changes, 19 + 19, "no change is told between samples 19 and 30");
    }
}

#[test]
fn what_follows_a_damaged_chunk_no_index_lists_is_not_told() {
    let mut w = five_open_chunks();
    w.damage(&[20], IN_SAMPLES);
    // the scan of what is written ends at the chunk
    let steps = steps_of(&w.signal(), 1, 200, Repeats::Last);
    assert_eq!((gaps(&steps), steps.last()), (vec![], Some(&Event::Held(39))));
    // samples no chunk holds yet lie behind it
    w.series().push_samples(&[true, false]).expect("samples");
    let steps = steps_of(&w.signal(), 1, 200, Repeats::Last);
    assert_eq!(gaps(&steps), [(39, 100, GapCause::Lost)]);
    assert_eq!(
        steps[steps.len() - 2..],
        [Event::Change { tick: 102, level: vec![Level::ALL[0]] }, Event::Held(103)]
    );
}

#[test]
fn a_damaged_first_and_last_chunk_leave_what_lies_between() {
    let w = five_chunks();
    w.damage(&[0, 40], IN_SAMPLES);
    let signal = w.signal();
    assert_eq!(signal.known_to(), Tick(99), "samples were recorded there");
    let steps = steps_of(&signal, -5, 100, Repeats::Last);
    assert_eq!(gaps(&steps), [(-5, 20, GapCause::NotStarted), (79, 99, GapCause::Damaged)]);
    assert_eq!(
        gaps(&steps_of(&signal, 3, 25, Repeats::Last)),
        [(3, 20, GapCause::Damaged)],
        "of a read that begins in it"
    );
    assert_eq!(
        signal.next_change(Tick(-3)).expect("it reads"),
        Edge::Gap(TickSpan::new(Tick(i64::MIN), Tick(20)).expect("a gap"))
    );
}

#[test]
fn samples_a_memory_bound_dropped_are_a_gap_that_says_so() {
    let bound = MemoryBound::dropping(MEMORY_BYTES_MIN);
    let mut w = Written::begin_as(Place::Memory(bound), (CLOCK, Element::Bool), (1, ratio(1, 1)), 100, small_chunks());
    let samples: Vec<bool> = (0..1 << 16).map(|i| i % 1_000 < 500).collect();
    for pushed in 0.. {
        assert!(pushed < 20_000, "nothing was dropped");
        w.series().push_samples(&samples).expect("samples");
        if !w.store.evicted(w.run, w.track).is_empty() {
            break;
        }
    }
    let signal = w.signal();
    let dropped = w.store.evicted(w.run, w.track)[0].span;
    assert_eq!(dropped.start(), Tick(100));
    let first = dropped.end().0;
    assert_eq!(gaps(&steps_of(&signal, 150, first + 10, Repeats::Last)), [(150, first, GapCause::Dropped)]);
    assert_eq!(
        gaps(&steps_of(&signal, 0, first + 10, Repeats::Last)),
        [(0, first, GapCause::NotStarted)],
        "the first cause of two"
    );
    let mut level = LevelsBuf::default();
    assert_eq!(signal.value_at(Tick(first), &mut level).expect("it reads"), At::Level { since: None });
}

#[test]
fn a_run_followed_gives_what_one_read_gives() {
    let mut random = Random::new(5);
    let samples = random_samples(&mut random, 6_000, 4, 5);
    for is_shared in [false, true] {
        let mut w = Written::begin_as(memory(), (CLOCK, Element::Bool), (4, ratio(3, 1)), 0, small_chunks());
        let mut run = RunSignals::open(&w.store, w.run).expect("the run");
        let empty = run.series(&w.store, w.track).expect("a signal");
        assert_eq!((empty.known_to(), empty.is_ended()), (Tick(i64::MIN), false), "nothing yet");
        drop(empty);
        let (mut position, mut told, mut at) = (1, Vec::new(), 0);
        let mut kept = Vec::new();
        while at < samples.len() {
            let to = (at + 1 + random.below(900)).min(samples.len());
            w.series().push_samples(&samples[at..to].concat()).expect("samples");
            at = to;
            run.refresh(&w.store).expect("it reads on");
            let signal = run.series(&w.store, w.track).expect("a signal");
            let mut steps = steps_of(&signal, position, 100_000, Repeats::Last);
            assert!(matches!(steps.pop(), Some(Event::Held(to)) if to == signal.known_to().0), "more may come");
            position = signal.known_to().0;
            told.extend(steps.into_iter().skip(1));
            if is_shared {
                kept.push(signal);
            }
        }
        assert_eq!(told, changes_of(&samples, (3, 1)), "signals kept: {is_shared}");
        assert!(kept.is_sorted_by_key(|s| s.known_to()), "a signal stays as it was");
        w.close();
        run.refresh(&w.store).expect("it reads on");
        assert!(run.series(&w.store, w.track).expect("a signal").is_ended());
    }
}

#[test]
fn a_track_of_other_numbers_is_no_signal() {
    let mut w = Written::begin_as(memory(), (CLOCK, Element::U8), (1, ratio(1, 1)), 0, RunOptions::deterministic());
    w.series().push_samples(&[1u8, 0]).expect("samples");
    let run = RunSignals::open(&w.store, w.run).expect("the run");
    assert!(matches!(run.series(&w.store, w.track), Err(OpenError::NotBits)));
    assert!(matches!(run.series(&w.store, TrackId(9)), Err(OpenError::NoTrack)));
    let bits = Written::begin(memory(), CLOCK, (3, ratio(1, 1)), 0).signal();
    let SignalInfo { width, clock, .. } = *bits.info();
    assert_eq!((width.get(), clock), (3, CLOCK));
}
