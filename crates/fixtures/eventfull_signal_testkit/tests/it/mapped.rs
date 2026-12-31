//! Signals joined through clock maps.

use std::sync::Arc;

use eventfull_signal::{Alphabet, GapCause, Repeats, SignalRead, joined_mapped};
use eventfull_signal_testkit::{Event, Model, Random, Shape, check_signal, map_model, memory, steps_of, value};
use eventfull_time::{ClockKey, ClockMap, MapSegment, Ratio64, Tick, Ticks};

const ONTO: ClockKey = ClockKey(9);

/// A two-way map of one to three segments, some of them touching, that lands on ticks from 0 on.
fn random_map(random: &mut Random) -> ClockMap {
    let slopes = [(1, 1), (1, 1), (3, 1), (1, 3), (5, 2), (2, 5)];
    let mut segments = Vec::new();
    let (mut a, mut b) = (random.below(6) as i64, random.below(6) as i64);
    let count = 1 + random.below(3);
    for i in 0..count {
        let (num, den) = slopes[random.below(slopes.len())];
        let len = 4 + random.below(12) as i64;
        let is_last = i + 1 == count && random.one_in(2);
        let slope = Ratio64::new(num, den).expect("positive");
        segments.push(MapSegment::new(Tick(a), (!is_last).then_some(Tick(a + len)), Tick(b), slope, 0).expect("a segment"));
        let end = b + (len * num as i64 + den as i64 - 1).div_euclid(den as i64);
        a += len + if random.one_in(2) { 0 } else { 1 + random.below(4) as i64 };
        b = end + random.below(5) as i64;
    }
    ClockMap::new(ClockKey(1), ONTO, segments).expect("a rising map")
}

/// Signals of `seeds` on another clock against their models: in parts that run beside each other.
fn check_mapped(seeds: std::ops::Range<u64>) {
    let shape = Shape {
        width: 2,
        alphabet: Alphabet::Four,
        ticks: 30,
        several: 2,
        step: 1,
        gap_every: 8,
    };
    for seed in seeds {
        let mut random = Random::new(seed);
        let mut model = shape.model(&mut random);
        model.info.early = Ticks(random.below(4) as i64);
        let map = random_map(&mut random);
        let part: Arc<dyn SignalRead> = Arc::new(memory(&model));
        let mapped = joined_mapped(&[(part, map.clone())], ONTO).expect("a two-way map");
        let expected = map_model(&model, &map);
        println!("seed {seed}: {map:?}\n{:?}\n{:?}", model.slots, expected.slots);
        check_signal(&*mapped, &expected);
    }
}

#[test]
fn signals_on_other_clocks_read_as_the_model_1() {
    check_mapped(0..130);
}

#[test]
fn signals_on_other_clocks_read_as_the_model_2() {
    check_mapped(130..260);
}

#[test]
fn signals_on_other_clocks_read_as_the_model_3() {
    check_mapped(260..400);
}

#[test]
fn a_hole_of_the_map_and_a_gap_of_the_signal_name_their_causes() {
    let mut model = Model::new(1, Alphabet::Two);
    model.start(0, value("0")).lose(3, GapCause::Lost).start(5, value("1")).end(20);
    let part = |a0, a1, b0| MapSegment::new(Tick(a0), Some(Tick(a1)), Tick(b0), Ratio64::new(1, 1).expect("one"), 0).expect("a segment");
    let map = ClockMap::new(ClockKey(1), ONTO, vec![part(1, 10, 11), part(12, 20, 22)]).expect("a rising map");
    let signal = joined_mapped(&[(Arc::new(memory(&model)), map)], ONTO).expect("a two-way map");
    let gap = |start, end, cause, level| Event::Gap { start, end, cause, then: Some(value(level)) };
    let steps = steps_of(&*signal, 0, 30, Repeats::Last);
    let expected = [
        Event::Start { at: 0, level: None },
        gap(0, 11, GapCause::NotMapped, "0"),
        gap(13, 15, GapCause::Lost, "1"),
        gap(20, 22, GapCause::NotMapped, "1"),
        Event::End(30),
    ];
    assert_eq!(steps, expected);
}

#[test]
fn signals_of_two_clocks_join() {
    let shape = Shape {
        width: 1,
        alphabet: Alphabet::Two,
        ticks: 25,
        several: 1,
        step: 1,
        gap_every: 9,
    };
    for seed in 0..100 {
        let mut random = Random::new(seed);
        let models = [shape.model(&mut random), shape.model(&mut random)];
        let maps = [random_map(&mut random), random_map(&mut random)];
        let parts: Vec<(Arc<dyn SignalRead>, ClockMap)> = models
            .iter()
            .zip(&maps)
            .map(|(m, map)| (Arc::new(memory(m)) as Arc<dyn SignalRead>, map.clone()))
            .collect();
        let mapped: Vec<Model> = models.iter().zip(&maps).map(|(m, map)| map_model(m, map)).collect();
        println!("seed {seed}: {maps:?}\n{models:?}\n{mapped:?}");
        check_signal(&*joined_mapped(&parts, ONTO).expect("two-way maps"), &Model::join(&mapped));
    }
}
