//! What is counted beside the spreads: along time, around the largest sample, along a grid's axes.

use eventfull_core::{RunId, TrackId};
use eventfull_samples::frames::{self, Frame};
use eventfull_spread::{AROUND, COLUMNS_MAX, Cells, Counter, Detail, Items, Lanes, PLACES_MAX, ROWS_MAX, Samples, What};
use eventfull_store::{CloseAs, Store};
use eventfull_time::Tick;
use shrink_wrap::UNib32;
use ww_tape::{Element, ElementDesc};

use crate::counts::{fields, naive};
use crate::tracks::{CELLS, assert_counts, axes, begin, counted, memory, numbers, series};

/// Ticks from a sample to the next.
const PERIOD: i64 = 1_000;

fn items(c: &Counter) -> Items {
    let Detail::Items(items) = c.detail() else {
        panic!("an events track")
    };
    *items
}

fn samples(c: &Counter) -> Samples {
    let Detail::Samples(samples) = c.detail() else { panic!("a series") };
    samples
}

fn cells(c: &Counter) -> Cells {
    let Detail::Cells(cells) = c.detail() else { panic!("a grid") };
    cells
}

/// A closed run of `store` with one series of `values`.
fn series_of(store: &Store, values: &[i16], channels: u32) -> (RunId, TrackId) {
    let mut w = begin(store);
    let (mut s, track) = series(&mut w, Element::I16, channels);
    s.push_samples(values).expect("pushed");
    drop(s);
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    (run, track)
}

#[test]
fn items_by_their_times() {
    let store = memory();
    let (mut w, mut e, input) = frames::begin(&store).expect("begun");
    frames::push(&mut e, &input.frames).expect("pushed");
    drop(e);
    w.close(CloseAs::Closed).expect("closed");
    let c = counted(&store, (input.id, input.track), fields());
    let items = items(&c);
    let frames: &[Frame] = &input.frames;
    let lengths: Vec<f64> = frames.iter().map(|(start, end, ..)| (end - start) as f64).collect();
    assert_counts(items.lengths(), &lengths);
    let quiet = frames.windows(2).enumerate().map(|(i, pair)| {
        let last = frames[..=i].iter().map(|f| f.1).max().expect("some");
        (pair[1].0 - last).max(0) as f64
    });
    assert_counts(items.quiet(), &quiet.collect::<Vec<_>>());
    assert_eq!(items.end(), frames.iter().map(|f| f.1).max());

    let (starts, levels) = (items.starts(), items.fields());
    assert!(starts.len() <= COLUMNS_MAX && levels.rows() == 2);
    assert_eq!(starts.ticks(0), levels.ticks(0), "one time axis");
    for (i, (column, fields)) in starts.iter().zip(levels.iter()).enumerate() {
        let ticks = starts.ticks(i);
        let inside: Vec<Frame> = frames.iter().filter(|f| ticks.contains(&f.0)).cloned().collect();
        assert_eq!(column[0].count(), inside.len() as u64);
        assert_eq!(column[0].end(), inside.iter().map(|f| f.1).max());
        let (levels, ids, _) = naive(&inside);
        assert_eq!((fields[0].count(), fields[1].count()), (levels.len() as u64, ids.len() as u64));
        assert_eq!(fields[0].most(), levels.iter().copied().reduce(f64::max));
        assert_eq!(fields[1].least(), ids.iter().copied().reduce(f64::min));
    }
}

#[test]
fn the_times_of_items_count_without_a_field() {
    let store = memory();
    let (mut w, mut e, input) = frames::begin(&store).expect("begun");
    frames::push(&mut e, &input.frames).expect("pushed");
    drop(e);
    w.close(CloseAs::Closed).expect("closed");
    let c = counted(&store, (input.id, input.track), What::Fields(Vec::new()));
    assert!(c.spreads().is_empty());
    assert_eq!(items(&c).lengths().count(), input.frames.len() as u64);
}

#[test]
fn samples_along_time_with_the_largest_and_those_at_the_limit() {
    let store = memory();
    // noise, a stretch of one number long enough for summaries, and both ends of the element
    let mut values: Vec<i16> = (0..60_000).map(|i| ((i * 7919) % 2_001 - 1_000) as i16).collect();
    values[20_000..45_000].fill(3);
    (values[50_123], values[50_124], values[59_998]) = (i16::MIN, i16::MAX, i16::MIN);
    let c = counted(&store, series_of(&store, &values, 1), What::Numbers(Lanes::All));
    let samples = samples(&c);
    let columns = samples.columns();
    assert!(columns.len() <= COLUMNS_MAX && columns.len() > COLUMNS_MAX / 2);
    for (i, column) in columns.iter().enumerate() {
        let ticks = columns.ticks(i);
        let inside: Vec<f64> = (0i64..)
            .zip(&values)
            .filter(|(i, _)| ticks.contains(&(i * PERIOD)))
            .map(|(_, v)| f64::from(*v))
            .collect();
        let n = inside.len() as f64;
        assert_eq!(column[0].count(), inside.len() as u64, "{ticks:?}");
        assert_eq!(column[0].least(), inside.iter().copied().reduce(f64::min));
        assert_eq!(column[0].most(), inside.iter().copied().reduce(f64::max));
        assert_eq!(column[0].mean(), Some(inside.iter().sum::<f64>() / n));
        assert_eq!(column[0].rms(), Some((inside.iter().map(|v| v * v).sum::<f64>() / n).sqrt()));
    }
    assert_eq!(samples.limits(), Some((f64::from(i16::MIN), f64::from(i16::MAX))));
    assert_eq!(samples.at_limit(0), 3);
    let largest = samples.largest(0).expect("a finite sample");
    assert_eq!((largest.item(), largest.value(), largest.tick()), (50_123, f64::from(i16::MIN), 50_123 * PERIOD));
    let around: Vec<(i64, f64)> = (50_123i64 - 200..50_123 + 201)
        .zip(&values[50_123 - 200..])
        .map(|(i, v)| (i * PERIOD, f64::from(*v)))
        .collect();
    assert_eq!(around.len(), AROUND);
    assert_eq!(largest.around(), around);
}

#[test]
fn a_constant_series_has_its_first_sample_as_the_largest() {
    let store = memory();
    let values = [-4i16, 0].repeat(30_000);
    let c = counted(&store, series_of(&store, &values, 2), What::Numbers(Lanes::All));
    let samples = samples(&c);
    let all = samples.all(0);
    assert_eq!((all.count(), all.least(), all.most(), all.rms()), (30_000, Some(-4.0), Some(-4.0), Some(4.0)));
    let largest = samples.largest(0).expect("finite");
    assert_eq!((largest.item(), largest.around().len()), (0, AROUND / 2 + 1), "none before the first");
    assert_eq!(samples.largest(1).map(|l| (l.item(), l.value())), Some((0, 0.0)));
    assert_eq!((samples.at_limit(0), samples.at_limit(1)), (0, 0));
}

#[test]
fn samples_that_come_later_join_those_around_the_largest() {
    let store = memory();
    let mut w = begin(&store);
    let (mut s, track) = series(&mut w, Element::I16, 1);
    s.push_samples(&[1i16, 2, 90]).expect("pushed");
    let run = w.id();
    let held = store.read_run(run).expect("read");
    let mut c = Counter::new(held.chain_of(track), track, What::Numbers(Lanes::All), &ww_self::signature::no_resolve).expect("counted");
    c.read_piece(held.chain_of(track), eventfull_spread::Open::Leave).expect("a piece");
    assert_eq!(samples(&c).largest(0).expect("one").around().len(), 3);
    s.push_samples(&[5i16; 1_000]).expect("pushed");
    drop(s);
    w.close(CloseAs::Closed).expect("closed");
    let held = store.read_run(run).expect("read");
    while !c.read_piece(held.chain_of(track), eventfull_spread::Open::Count).expect("a piece").is_whole() {}
    let samples = samples(&c);
    let largest = samples.largest(0).expect("one");
    assert_eq!((largest.item(), largest.around().len()), (2, 2 + 1 + AROUND / 2));
}

/// The grid of `extents` over `steps` steps, a cell's value from the step and the cell's place along each axis.
fn grid(store: &Store, extents: &[u32], steps: u32, value: impl Fn(u32, &[u32]) -> f32) -> (RunId, TrackId) {
    let mut w = begin(store);
    let mut of = axes();
    of.truncate(extents.len());
    for (axis, extent) in of.iter_mut().zip(extents) {
        axis.extent = UNib32(*extent);
        axis.tile_extent = UNib32((*extent).min(4_096).div_ceil(2));
    }
    let def = numbers(ElementDesc::of(Element::F32), 1, of);
    let mut g = w.add_grid_track::<f32>(&def, Tick(0), None).expect("grid");
    let of_step: u32 = extents.iter().product();
    let mut values = Vec::new();
    for step in 0..steps {
        for cell in 0..of_step {
            let mut rest = cell;
            let mut at: Vec<u32> = extents.iter().rev().map(|e| (rest % e, rest /= e).0).collect();
            at.reverse();
            values.push(value(step, &at));
        }
    }
    g.push(&values).expect("pushed");
    let (run, track) = (w.id(), eventfull_store::describe::track_def_id(&def));
    drop(g);
    w.close(CloseAs::Closed).expect("closed");
    (run, track)
}

#[test]
fn a_grid_of_two_axes_along_each() {
    let store = memory();
    let value = |step: u32, at: &[u32]| {
        if step == 3 && at == [1, 2] {
            f32::NAN
        } else {
            (step % 7) as f32 + 10.0 * at[0] as f32 - 100.0 * at[1] as f32
        }
    };
    const STEPS: u32 = 3_000;
    let c = counted(&store, grid(&store, &CELLS, STEPS, value), What::Numbers(Lanes::All));
    let cells = cells(&c);
    assert_eq!(cells.axes().iter().map(|a| a.cells()).collect::<Vec<_>>(), CELLS);
    for (n, axis) in cells.axes().iter().enumerate() {
        assert_eq!((axis.cells_per_place(), axis.cells_per_row()), (1, 1));
        let every = |of: u32, steps: core::ops::Range<u32>| {
            let all = steps.flat_map(|s| (0..CELLS[0]).flat_map(move |a| (0..CELLS[1]).map(move |b| (s, [a, b]))));
            let numbers = all.filter(|(_, at)| at[n] == of).map(|(s, at)| f64::from(value(s, &at)));
            numbers.filter(|x| x.is_finite()).collect::<Vec<_>>()
        };
        for (place, stat) in (0..).zip(axis.places()) {
            let inside = every(place, 0..STEPS);
            assert_eq!(stat.count(), inside.len() as u64);
            assert_eq!(stat.most(), inside.iter().copied().reduce(f64::max));
            assert_eq!(stat.mean(), Some(inside.iter().sum::<f64>() / inside.len() as f64));
        }
        let picture = axis.picture();
        assert_eq!(picture.rows(), CELLS[n] as usize);
        for (i, column) in picture.iter().enumerate().step_by(97) {
            let ticks = picture.ticks(i);
            let step = |t: i64| u32::try_from((t.max(0) + PERIOD - 1) / PERIOD).expect("fits").min(STEPS);
            let inside = every(1, step(ticks.start)..step(ticks.end));
            assert_eq!(column[1].mean(), Some(inside.iter().sum::<f64>() / inside.len() as f64), "{ticks:?}");
        }
    }
}

#[test]
fn a_long_axis_shares_its_places() {
    let store = memory();
    const CELLS: u32 = 20_000;
    let c = counted(&store, grid(&store, &[CELLS], 2, |step, at| (at[0] + step) as f32), What::Numbers(Lanes::All));
    let cells = cells(&c);
    let [axis] = cells.axes() else { panic!("one axis") };
    assert!(axis.places().len() <= PLACES_MAX && axis.picture().rows() <= ROWS_MAX);
    assert_eq!((axis.cells(), axis.cells_per_place(), axis.cells_per_row()), (CELLS, 3, 157));
    let last = axis.places().last().expect("places");
    assert_eq!((last.count(), last.most()), (2 * u64::from(CELLS % 3), Some(20_000.0)));
    assert_eq!(axis.places()[1].mean(), Some(4.5), "cells 3, 4 and 5 of two steps");
}

#[test]
fn a_grid_without_steps_has_places_without_a_number() {
    let store = memory();
    let c = counted(&store, grid(&store, &CELLS, 0, |_, _| 0.0), What::Numbers(Lanes::All));
    for axis in cells(&c).axes() {
        assert!(axis.picture().is_empty());
        assert!(axis.places().iter().all(|p| p.count() == 0 && p.mean().is_none() && p.most().is_none()));
    }
}
