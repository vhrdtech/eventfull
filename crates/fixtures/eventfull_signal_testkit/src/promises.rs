//! The promises of `SignalRead`, each a check over the signals of a [Maker]: [signal_promises!](crate::signal_promises)
//! makes tests of them.

use std::sync::Arc;

use eventfull_signal::{Alphabet, At, ColumnsBuf, Edge, GapCause, JoinError, LevelsBuf, Repeats, SignalRead, column_bounds, joined, pick};
use eventfull_time::{ClockKey, Tick};
use exact_units::Index;

use crate::check::{check_growing, check_signal, span, steps_of};
use crate::makers::{Maker, memory};
use crate::model::{Event, Model, value};
use crate::random::Random;

fn change(tick: i64, level: &str) -> Event {
    Event::Change { tick, level: value(level) }
}

fn start(at: i64, level: Option<&str>) -> Event {
    Event::Start { at, level: level.map(value) }
}

fn gap(start: i64, end: i64, cause: GapCause, then: Option<&str>) -> Event {
    Event::Gap { start, end, cause, then: then.map(value) }
}

/// `Repeats::Last` merges only changes of one and the same tick; one that ends at the old level is no change.
///
/// # Panics
///
/// Where the promise is broken.
pub fn last_merges_one_tick_only(maker: &dyn Maker) {
    let mut model = Model::new(2, Alphabet::Two);
    model.start(0, value("00")).change(5, value("01")).change(5, value("00"));
    model
        .change(6, value("01"))
        .change(7, value("00"))
        .change(7, value("01"))
        .change(8, value("11"))
        .end(9);
    let signal = maker.make(&model);
    let last = vec![
        start(0, None),
        gap(0, 0, GapCause::NotStarted, Some("00")),
        change(6, "01"),
        change(8, "11"),
        Event::End(9),
    ];
    assert_eq!(steps_of(&*signal, 0, 9, Repeats::Last), last);
    let all = steps_of(&*signal, 1, 9, Repeats::All);
    let each = [change(5, "01"), change(5, "00"), change(6, "01"), change(7, "00"), change(7, "01")];
    assert_eq!(all[1..6], each);
}

/// The level before a tick is that of the change before it, or of the start or the gap before it.
///
/// # Panics
///
/// Where the promise is broken.
pub fn level_before_a_tick_is_delivered(maker: &dyn Maker) {
    let mut model = Model::new(2, Alphabet::Two);
    model.start(0, value("00")).change(5, value("01")).change(6, value("11")).hold_to(9);
    let signal = maker.make(&model);
    // a change at the first tick of a range is told, and the level before it too
    assert_eq!(steps_of(&*signal, 5, 6, Repeats::Last), [start(5, Some("00")), change(5, "01"), Event::End(6)]);
    assert_eq!(steps_of(&*signal, 6, 20, Repeats::Last), [start(6, Some("01")), change(6, "11"), Event::Held(9)]);
    assert_eq!(steps_of(&*signal, 9, 20, Repeats::Last), [start(9, Some("11")), Event::Held(9)]);
}

/// After a start or a gap without a level, the reader can tell that there is none.
///
/// # Panics
///
/// Where the promise is broken.
pub fn start_and_gap_say_no_level_before(maker: &dyn Maker) {
    let mut model = Model::new(2, Alphabet::Two);
    model.start(3, value("10")).lose(8, GapCause::Lost).hold_to(12);
    model.is_ended = true;
    let model = maker.as_held(model);
    let not_started = gap(1, 3, GapCause::NotStarted, Some("10"));
    let lost = maker.cause(GapCause::Lost, true);
    let open = gap(8, 12, lost, None);
    let signal = make_held(maker, &model);
    let end = steps_of(&*signal, 1, 20, Repeats::Last).pop().expect("a last step");
    assert_eq!(steps_of(&*signal, 1, 20, Repeats::Last), [start(1, None), not_started, open, end.clone()]);
    assert_eq!(steps_of(&*signal, 9, 20, Repeats::Last), [start(9, None), gap(9, 12, lost, None), end]);
    assert_eq!(steps_of(&*signal, 8, 8, Repeats::Last), [start(8, Some("10")), Event::End(8)]);
}

/// The signal of `model`, whose last gap no sample ends.
fn make_held(maker: &dyn Maker, model: &Model) -> Arc<dyn SignalRead> {
    let signal = maker.make(model);
    assert_eq!(signal.known_to(), Tick(model.known_to()), "a gap at the end is known as one");
    signal
}

/// A level after a gap is never told as a change.
///
/// # Panics
///
/// Where the promise is broken.
pub fn level_after_gap_is_no_edge(maker: &dyn Maker) {
    let mut model = Model::new(2, Alphabet::Two);
    model.start(0, value("00")).lose(5, GapCause::Lost);
    model.start(9, value("11")).change(12, value("01")).end(15);
    let signal = maker.make(&maker.as_held(model));
    let hidden = gap(5, 9, maker.cause(GapCause::Lost, false), Some("11"));
    assert_eq!(
        steps_of(&*signal, 1, 15, Repeats::Last),
        [start(1, Some("00")), hidden, change(12, "01"), Event::End(15)]
    );
    let whole = Edge::Gap(span(5, 9));
    assert_eq!(signal.next_change(Tick(1)).expect("it reads"), whole, "a gap is met before what lies behind it");
    assert_eq!(signal.next_change(Tick(9)).expect("it reads"), Edge::Change(Tick(12)));
    assert_eq!(signal.prev_change(Tick(12)).expect("it reads"), whole);
    let mut level = LevelsBuf::default();
    assert_eq!(signal.value_at(Tick(10), &mut level).expect("it reads"), At::Level { since: None });
    let mut columns = ColumnsBuf::default();
    signal.columns(&column_bounds(span(1, 11), 5), &mut columns).expect("it reads");
    assert!(columns.columns().iter().all(|c| c.gap || !c.changed), "no change is drawn");
}

/// A gap in any part is a gap of the joined signal.
///
/// # Panics
///
/// Where the promise is broken.
pub fn joined_gap_is_the_union(maker: &dyn Maker) {
    let mut a = Model::new(2, Alphabet::Two);
    a.start(0, value("00"))
        .lose(5, GapCause::Lost)
        .start(9, value("01"))
        .change(14, value("00"))
        .end(20);
    let mut b = Model::new(2, Alphabet::Two);
    b.start(0, value("00"))
        .change(3, value("10"))
        .lose(7, GapCause::Damaged)
        .start(12, value("11"))
        .end(20);
    let (a, b) = (maker.as_held(a), maker.as_held(b));
    let both = joined(&[maker.make(&a), maker.make(&b)]).expect("one clock");
    let steps = steps_of(&*both, 1, 20, Repeats::Last);
    let union = gap(5, 12, maker.cause(GapCause::Lost, false), Some("1101"));
    assert_eq!(steps, [start(1, Some("0000")), change(3, "1000"), union, change(14, "1100"), Event::End(20)]);
    check_signal(&*both, &Model::join(&[a, b]));
}

/// A joined signal is known up to the least of its parts.
///
/// # Panics
///
/// Where the promise is broken.
pub fn joined_known_to_is_the_least(maker: &dyn Maker) {
    let mut a = Model::new(2, Alphabet::Two);
    a.start(0, value("00")).change(9, value("01")).hold_to(10);
    let mut b = Model::new(2, Alphabet::Two);
    b.start(0, value("00")).change(3, value("10")).hold_to(6);
    let (a, b) = (maker.as_held(a), maker.as_held(b));
    let both = joined(&[maker.make(&a), maker.make(&b)]).expect("one clock");
    assert_eq!(both.known_to(), Tick(6));
    assert_eq!(steps_of(&*both, 1, 20, Repeats::Last), [start(1, Some("0000")), change(3, "1000"), Event::Held(6)]);
    assert_eq!(both.next_change(Tick(4)).expect("it reads"), Edge::None { looked_to: Tick(6) });
    check_signal(&*both, &Model::join(&[a, b]));
}

/// Parts on different clocks are refused, naming both clocks.
///
/// # Panics
///
/// Where the promise is broken.
pub fn joined_refuses_two_clocks(maker: &dyn Maker) {
    let mut a = Model::new(2, Alphabet::Two);
    a.start(0, value("00")).end(5);
    let mut b = a.clone();
    b.info.clock = ClockKey(2);
    let refused = joined(&[maker.make(&a), maker.make(&b)]).map(|_| ());
    assert_eq!(refused, Err(JoinError::Clocks { expected: ClockKey(1), got: ClockKey(2), part: Index::new(1) }));
}

/// A change on a wire not picked is no change.
///
/// # Panics
///
/// Where the promise is broken.
pub fn pick_drops_other_wires(maker: &dyn Maker) {
    let mut model = Model::new(3, Alphabet::Two);
    model
        .start(0, value("000"))
        .change(2, value("010"))
        .change(4, value("110"))
        .change(6, value("011"))
        .end(9);
    let model = maker.as_held(model);
    let of = |wires: &[u32]| {
        let wires: Vec<_> = wires.iter().map(|w| Index::new(*w)).collect();
        pick(maker.make(&model), &wires).expect("wires it has")
    };
    let highest = steps_of(&*of(&[2]), 1, 9, Repeats::Last);
    assert_eq!(highest, [start(1, Some("0")), change(4, "1"), change(6, "0"), Event::End(9)]);
    // the first wire named is the lowest
    let turned = steps_of(&*of(&[2, 0]), 1, 9, Repeats::Last);
    assert_eq!(turned, [start(1, Some("00")), change(4, "01"), change(6, "10"), Event::End(9)]);
    check_signal(&*of(&[1, 1, 0]), &model.pick(&[1, 1, 0]));
}

/// The same signal held by the maker and as changes in memory gives the same steps.
///
/// # Panics
///
/// Where the promise is broken.
pub fn samples_and_changes_read_alike(maker: &dyn Maker) {
    for shape in maker.shapes() {
        for seed in 0..maker.models_per_shape() {
            let model = maker.as_held(shape.model(&mut Random::new(seed)));
            let (held, changes) = (maker.make(&model), memory(&model));
            for repeats in [Repeats::Last, Repeats::All] {
                for from in [-3, 0, shape.ticks / 3] {
                    let to = shape.ticks + 3;
                    assert_eq!(steps_of(&*held, from, to, repeats), steps_of(&changes, from, to, repeats), "seed {seed}");
                }
            }
        }
    }
}

/// Random signals, whole, cut at random places as they grow, and with random wires picked, answer as their model.
///
/// # Panics
///
/// Where the promise is broken.
pub fn random_signals_read_as_the_model(maker: &dyn Maker) {
    for shape in maker.shapes() {
        for seed in 0..maker.models_per_shape() {
            let mut random = Random::new(seed ^ 0xc0fe);
            let model = maker.as_held(shape.model(&mut random));
            let signal = maker.make(&model);
            check_signal(&*signal, &model);

            let mut wires: Vec<usize> = (0..=random.below(shape.width)).map(|_| random.below(shape.width)).collect();
            if !maker.has_whole_gaps() {
                // a part left out takes its gaps along: name a wire of each
                wires.extend((0..shape.width).rev());
            }
            let picked: Vec<_> = wires.iter().map(|w| Index::new(*w as u32)).collect();
            check_signal(&*pick(Arc::clone(&signal), &picked).expect("wires it has"), &model.pick(&wires));

            // a view ends a tick behind a sample
            let place = |random: &mut Random| random.below((model.known_to() / shape.step) as usize) as i64 * shape.step + 1;
            let mut places = [place(&mut random), place(&mut random)];
            places.sort_unstable();
            let mut views: Vec<_> = places.iter().filter(|p| model.is_known(**p - 1)).map(|p| maker.make(&model.cut(*p))).collect();
            views.push(signal);
            for repeats in [Repeats::Last, Repeats::All] {
                check_growing(&views, &model, repeats);
            }
        }
    }
}
