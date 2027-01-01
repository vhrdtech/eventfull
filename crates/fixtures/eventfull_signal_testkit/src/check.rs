//! Every answer of a signal compared with its model's: [check_signal].

use eventfull_signal::{
    At, Changes, Column, ColumnsBuf, Edge, GapCause, LevelSet, Levels, LevelsBuf, Repeats, SignalCursor, SignalRead, Step, column_bounds,
};
use eventfull_time::{Tick, TickSpan};
use exact_units::Index;

use crate::makers::levels_of;
use crate::model::{Event, Model, Value};

/// Up to where a test reads to pass every end.
const BEYOND: i64 = 5;

/// The levels of `width` wires in `levels`.
fn value_of(levels: Levels<'_>, width: u32) -> Value {
    (0..width).map(|w| levels.level(Index::new(w)).expect("a level's code")).collect()
}

/// The ticks from `from` up to `to`.
pub(crate) fn span(from: i64, to: i64) -> TickSpan {
    TickSpan::new(Tick(from), Tick(to)).expect("in order")
}

/// A batch keeps what every batch promises.
fn check_batch(changes: &Changes<'_>, signal: &dyn SignalRead, repeats: Repeats, after: Option<i64>) {
    let info = signal.info();
    assert!(!changes.is_empty(), "a batch has changes");
    assert!(after < changes.ticks.first().copied(), "no tick is split over two batches");
    let is_ordered = changes.ticks.windows(2).all(|t| t[0] < t[1] || (repeats == Repeats::All && t[0] == t[1]));
    assert!(is_ordered, "changes in order, one a tick unless all are asked: {:?}", changes.ticks);
    assert_eq!(changes.value.len(), changes.len() * info.words(), "a value per change");
    for (_, levels) in changes.iter() {
        assert!(levels.are_valid(info.width.get(), info.alphabet), "levels of the signal's alphabet");
    }
}

/// The steps `cursor` still gives, one change at a time, up to its last.
fn rest_of(cursor: &mut dyn SignalCursor, signal: &dyn SignalRead, repeats: Repeats) -> Vec<Event> {
    let width = signal.info().width.get();
    let mut out = Vec::new();
    let mut last = None;
    loop {
        let event = match cursor.next().expect("it reads") {
            Step::Start { at, level } => Event::Start { at: at.0, level: level.map(|l| value_of(l, width)) },
            Step::Changes(changes) => {
                check_batch(&changes, signal, repeats, last);
                last = changes.ticks.last().copied();
                out.extend(changes.iter().map(|(tick, l)| Event::Change { tick, level: value_of(l, width) }));
                assert_eq!(cursor.position().0, last.expect("a change") + 1, "all before the position was given");
                continue;
            }
            Step::Gap { span, cause, then } => Event::Gap {
                start: span.start().0,
                end: span.end().0,
                cause,
                then: then.map(|l| value_of(l, width)),
            },
            Step::Held(at) => Event::Held(at.0),
            Step::End(at) => Event::End(at.0),
        };
        let is_last = matches!(event, Event::Held(_) | Event::End(_));
        out.push(event);
        if is_last {
            return out;
        }
    }
}

/// Everything a read of `signal` over `[from, to)` gives, one change at a time.
///
/// # Panics
///
/// Where a read fails or a batch breaks what every batch promises.
pub fn steps_of(signal: &dyn SignalRead, from: i64, to: i64, repeats: Repeats) -> Vec<Event> {
    let mut cursor = signal.changes(span(from, to), repeats).expect("it reads");
    assert_eq!(cursor.position().0, from, "a read begins at its range's start");
    let steps = rest_of(&mut *cursor, signal, repeats);
    let again = rest_of(&mut *cursor, signal, repeats);
    assert_eq!(again.as_slice(), &steps[steps.len() - 1..], "the last step comes again");
    steps
}

/// `later` as it goes on behind `before`: without its start, and a gap that touches the one before as one with it.
fn go_on(mut before: Vec<Event>, later: Vec<Event>) -> Vec<Event> {
    let mut later = later.into_iter();
    let Some(Event::Start { level: known, .. }) = later.next() else {
        panic!("a start first")
    };
    let mut later = later.peekable();
    if let Some(Event::Gap { start, end, then, .. }) = later.peek().cloned()
        && let Some(Event::Gap { end: told, then: stated, .. }) = before.last_mut()
        && *told == start
    {
        assert_eq!(known, None, "a read behind a gap knows no level before it");
        assert!(stated.is_none() || (start == end && *stated == then), "a gap told whole is only named again");
        (*told, *stated) = (end, then);
        later.next();
    }
    before.extend(later);
    before
}

/// `events` without their causes where a gap of `model` may name any of its own.
fn causes_as_told(model: &Model, mut events: Vec<Event>) -> Vec<Event> {
    for event in &mut events {
        if let Event::Gap { cause, .. } = event
            && model.is_any_cause
        {
            *cause = GapCause::NotMapped;
        }
    }
    events
}

/// Reads stopped at every step and gone on with from the cursor's position give what one read gives.
fn check_positions(signal: &dyn SignalRead, to: i64, repeats: Repeats) {
    let whole = steps_of(signal, -1, to, repeats);
    for steps in 1.. {
        let mut cursor = signal.changes(span(-1, to), repeats).expect("it reads");
        let mut told = Vec::new();
        let mut is_over = false;
        for _ in 0..steps {
            let width = signal.info().width.get();
            match cursor.next().expect("it reads") {
                Step::Start { at, level } => told.push(Event::Start { at: at.0, level: level.map(|l| value_of(l, width)) }),
                Step::Changes(c) => told.extend(c.iter().map(|(tick, l)| Event::Change { tick, level: value_of(l, width) })),
                Step::Gap { span, cause, then } => told.push(Event::Gap {
                    start: span.start().0,
                    end: span.end().0,
                    cause,
                    then: then.map(|l| value_of(l, width)),
                }),
                Step::Held(_) | Step::End(_) => is_over = true,
            }
        }
        if is_over {
            return;
        }
        let from = cursor.position().0;
        assert_eq!(go_on(told, steps_of(signal, from, to, repeats)), whole, "gone on from {from}");
    }
}

/// Names a column in a message, written only when it is shown.
struct InColumn<'a>(usize, &'a [Tick]);

impl core::fmt::Display for InColumn<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "column {} of {:?}", self.0, self.1)
    }
}

/// The columns of `signal` over `bounds` against its model's.
fn check_columns(signal: &dyn SignalRead, model: &Model, bounds: &[Tick]) {
    let mut out = ColumnsBuf::default();
    signal.columns(bounds, &mut out).expect("it reads");
    assert_eq!(out.columns().len(), bounds.len().saturating_sub(1), "a column between two bounds");
    for (i, column) in out.columns().iter().enumerate() {
        let (from, to) = (bounds[i].0, bounds[i + 1].0.min(model.known_to()));
        let context = InColumn(i, bounds);
        if from >= model.known_to() {
            assert_eq!(*column, Column::default(), "{context}: not known yet");
            assert!(out.first(i).is_none(), "{context}: no first level");
            assert!(out.last(i).is_none(), "{context}: no last level");
            continue;
        }
        let is_gap = (from - 1..to).any(|t| !model.is_known(t));
        assert_eq!(column.gap, is_gap, "{context}: gap");
        check_levels(model, column, (from, to.max(from)), (out.first(i), out.last(i)), &context);
    }
}

/// What the column over `[from, to)` tells of its levels, and those at its two `ends`, against the model's.
fn check_levels(
    model: &Model,
    column: &Column,
    (from, to): (i64, i64),
    ends: (Option<Levels<'_>>, Option<Levels<'_>>),
    context: &InColumn<'_>,
) {
    let is_gap = column.gap;
    let changes = |repeats| -> Vec<Value> {
        let events = model.read(from, to, repeats).into_iter();
        events
            .filter_map(|e| if let Event::Change { level, .. } = e { Some(level) } else { None })
            .collect()
    };
    let before = model.level_before(from);
    let levels_in = |changes: &[Value]| before.iter().chain(changes).flatten().fold(LevelSet::EMPTY, |seen, level| seen.with(*level));
    // a reader may count what was within one tick, or leave it out
    let (changes, each) = (changes(Repeats::Last), changes(Repeats::All));
    let (seen, seen_of_each) = (levels_in(&changes), levels_in(&each));
    assert!(column.changed || changes.is_empty(), "{context}: a change left out");
    assert_eq!(column.seen.union(seen), column.seen, "{context}: a level left out");
    if !is_gap {
        assert!(!column.changed || !each.is_empty(), "{context}: changed");
        assert_eq!(column.seen.union(seen_of_each), seen_of_each, "{context}: a level it never had");
    }
    let may_leave_out = is_gap || column.changed;
    for (told, level) in [(ends.0, before), (ends.1, model.level_before(to))] {
        match told {
            Some(told) if !is_gap => assert_eq!(told, levels_of(&level.expect("known")).levels(), "{context}: ends"),
            Some(_) => {}
            None => assert!(may_leave_out, "{context}: the level is known"),
        }
    }
}

/// Compare every answer of `signal` with that of `model`: the steps over every range, the level and the nearest
/// changes at every tick, columns of several widths, reads stopped and gone on with.
///
/// # Panics
///
/// Where an answer differs.
pub fn check_signal(signal: &dyn SignalRead, model: &Model) {
    assert_eq!(*signal.info(), model.info, "what the signal is");
    assert_eq!(signal.known_to(), Tick(model.known_to()), "known up to here");
    assert_eq!(signal.is_ended(), model.is_ended, "whether it ended");
    let end = model.known_to() + BEYOND;
    for repeats in [Repeats::Last, Repeats::All] {
        for from in -2..end {
            for to in from..end {
                let (told, expected) = (steps_of(signal, from, to, repeats), model.read(from, to, repeats));
                assert_eq!(
                    causes_as_told(model, told),
                    causes_as_told(model, expected),
                    "[{from}, {to}) {repeats:?} of {:?}",
                    model.slots
                );
            }
        }
        check_positions(signal, end, repeats);
    }
    check_ticks(signal, model);
    for count in [1, 3, 7, end as u32, 3 * end as u32] {
        check_columns(signal, model, &column_bounds(span(-2, end), count));
        check_columns(signal, model, &column_bounds(span(3, model.known_to().max(4) - 1), count));
    }
}

/// The level and the nearest changes at every tick against the model's.
fn check_ticks(signal: &dyn SignalRead, model: &Model) {
    let mut level = LevelsBuf::default();
    for at in -2..model.known_to() + BEYOND {
        let (is, value) = if at < 0 {
            (model.value_at(at), None)
        } else {
            (model.value_at(at), model.value_at(at).1)
        };
        let found = signal.value_at(Tick(at), &mut level).expect("it reads");
        assert_eq!(found, is.0, "at {at} of {:?}", model.slots);
        if matches!(found, At::Level { .. }) {
            assert_eq!(level, levels_of(&value.expect("known")), "the level at {at} of {:?}", model.slots);
        }
        let next = signal.next_change(Tick(at)).expect("it reads");
        assert_eq!(next, model.next_change(at), "after {at} of {:?}", model.slots);
        let previous = signal.prev_change(Tick(at)).expect("it reads");
        assert_eq!(previous, model.prev_change(at), "before {at} of {:?}", model.slots);
    }
    let none = signal.prev_change(Tick(i64::MIN)).expect("it reads");
    assert_eq!(none, Edge::None { looked_to: Tick(i64::MIN) }, "nothing lies before the first tick");
}

/// Compare a signal followed as it grows with one read whole: `views` are of one model cut at ascending places, the
/// last the whole.
///
/// # Panics
///
/// Where what was read as it grew differs from the whole.
pub fn check_growing(views: &[std::sync::Arc<dyn SignalRead>], model: &Model, repeats: Repeats) {
    let end = model.known_to() + BEYOND;
    let mut told: Vec<Event> = Vec::new();
    let mut position = -1;
    for view in views {
        let mut cursor = view.changes(span(position, end), repeats).expect("it reads");
        let steps = rest_of(&mut *cursor, &**view, repeats);
        position = cursor.position().0;
        told = if told.is_empty() {
            steps
        } else {
            assert!(matches!(told.pop(), Some(Event::Held(_))), "a view before the last holds");
            go_on(told, steps)
        };
    }
    assert_eq!(told, model.read(-1, end, repeats), "followed: {:?}", model.slots);
}
