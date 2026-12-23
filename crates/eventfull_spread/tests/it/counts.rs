//! Whole tracks of each kind equal a naive count.

use eventfull_samples::bundled::{Id, Msg};
use eventfull_samples::frames::{self, Frame};
use eventfull_spread::{Error, Lanes, SPREADS_MAX, What};
use eventfull_store::CloseAs;
use eventfull_time::Tick;
use exact_units::Magnitude;
use shrink_wrap::prelude::*;
use ww_tape::{Element, ElementDesc};

use crate::tracks::{CELLS, assert_counts, axes, begin, begin_named, counted, memory, numbers, series};

pub(crate) fn fields() -> What {
    What::Fields(vec!["level".into(), "id.Standard".into()])
}

/// The levels and the standard IDs of `frames`, and how many frames do not decode.
pub(crate) fn naive(frames: &[Frame]) -> (Vec<f64>, Vec<f64>, u64) {
    let (mut levels, mut ids, mut unread) = (Vec::new(), Vec::new(), 0);
    for (.., payload) in frames {
        let Ok(msg) = Msg::from_ww_bytes_owned(payload) else {
            unread += 1;
            continue;
        };
        levels.push(f64::from(msg.level));
        if let Id::Standard(id) = msg.id {
            ids.push(f64::from(id));
        }
    }
    (levels, ids, unread)
}

#[test]
fn fields_of_events() {
    let store = memory();
    let (mut w, mut e, input) = frames::begin(&store).expect("begun");
    // more than a piece, later ones the same frames again
    let span = 100_000_000;
    let frames: Vec<Frame> = (0..100)
        .flat_map(|k| input.frames.iter().map(move |(s, end, f, p)| (s + k * span, end + k * span, *f, p.clone())))
        .collect();
    frames::push(&mut e, &frames).expect("pushed");
    drop(e);
    w.close(CloseAs::Closed).expect("closed");
    let c = counted(&store, (input.id, input.track), fields());
    let (levels, ids, unread) = naive(&frames);
    assert!(unread > 0 && ids.len() < levels.len(), "the sample holds what the count sets apart");
    let [level, id] = c.spreads() else { panic!("two fields") };
    assert_counts(level, &levels);
    assert_counts(id, &ids);
    assert_eq!((level.unread(), id.unread()), (unread, unread));
    assert_eq!((level.absent(), id.absent()), (0, (levels.len() - ids.len()) as u64));
    assert_eq!((c.progress().passed, c.progress().held), (frames.len() as u64, frames.len() as u64));
}

#[test]
fn samples_of_each_channel_through_a_change_of_scale() {
    let store = memory();
    let mut w = begin(&store);
    let (mut s, track) = series(&mut w, Element::I16, 2);
    // more than a piece of each scale, with stretches of one number long enough for a summary
    let sample = |i: i32| {
        if (i / 9_000) % 3 == 1 {
            77
        } else {
            i16::try_from((i * 7919) % 20_011 - 10_000).expect("in range")
        }
    };
    let stored: Vec<i16> = (0..200_000).flat_map(|i| [sample(i), 5 - sample(i + 3)]).collect();
    let (before, after) = stored.split_at(2 * 150_001);
    s.push_samples(before).expect("pushed");
    s.rescale(Magnitude::pow10(1)).expect("another scale");
    s.push_samples(after).expect("pushed");
    drop(s);
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");

    let c = counted(&store, (run, track), What::Numbers(Lanes::All));
    assert_eq!(c.worth(), Magnitude::ONE, "the definition's scale");
    let channel = |lane: usize| -> Vec<f64> {
        let of = |part: &[i16], worth: f64| part.chunks(2).map(|s| f64::from(s[lane]) * worth).collect::<Vec<_>>();
        [of(before, 1.0), of(after, 10.0)].concat()
    };
    assert_eq!(c.spreads().len(), 2);
    assert_counts(&c.spreads()[0], &channel(0));
    assert_counts(&c.spreads()[1], &channel(1));
    let second = counted(&store, (run, track), What::Numbers(Lanes::These(1..2)));
    assert_eq!(second.spreads().len(), 1);
    assert_counts(&second.spreads()[0], &channel(1));
}

#[test]
fn floats_with_nan_and_infinity_among_equal_ones() {
    let store = memory();
    let mut w = begin(&store);
    let (mut s, track) = series(&mut w, Element::F32, 1);
    // one number but for a few that are none: a summary's least and greatest leave NaN out
    let mut values = vec![0.25f32; 40_000];
    (values[5], values[20_000], values[33_333]) = (f32::NAN, f32::INFINITY, f32::NEG_INFINITY);
    values[39_999] = -0.0;
    s.push_samples(&values).expect("pushed");
    drop(s);
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    let c = counted(&store, (run, track), What::Numbers(Lanes::All));
    assert_counts(&c.spreads()[0], &values.iter().map(|v| f64::from(*v) + 0.0).collect::<Vec<_>>());
}

#[test]
fn an_element_counts_from_its_zero() {
    let store = memory();
    let mut w = begin(&store);
    let element = ElementDesc {
        zero: Some(exact_units::Ratio64::int(128).expect("positive")),
        ..ElementDesc::of(Element::U8)
    };
    let def = numbers(element, 1, Vec::new());
    let mut s = w.add_series_track(&def, Tick(0), None, eventfull_store::SeriesChain::Shared).expect("series");
    let values: Vec<u8> = [vec![130; 5_000], (0..=255).collect()].concat();
    s.push_samples(&values).expect("pushed");
    drop(s);
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    let c = counted(&store, (run, eventfull_store::describe::track_def_id(&def)), What::Numbers(Lanes::All));
    assert_counts(&c.spreads()[0], &values.iter().map(|v| f64::from(*v) - 128.0).collect::<Vec<_>>());
}

/// The values of `steps` time steps of a grid of [CELLS], two channels a cell.
fn grid_values(steps: usize) -> Vec<f32> {
    let of_step = (CELLS[0] * CELLS[1]) as usize * 2;
    (0..steps * of_step)
        .map(|i| {
            if i % 101 == 7 {
                f32::NAN
            } else {
                ((i * 7919) % 4099) as f32 * 0.5 - 300.0
            }
        })
        .collect()
}

#[test]
fn cells_of_a_grid_in_tiles() {
    let store = memory();
    let mut w = begin(&store);
    let def = numbers(ElementDesc::of(Element::F32), 2, axes());
    let mut g = w.add_grid_track::<f32>(&def, Tick(0), None).expect("grid");
    let values = grid_values(20_000);
    let (sealed, open) = values.split_at(values.len() / 60 / 4 * 3 * 60);
    g.push(sealed).expect("pushed");
    g.seal().expect("sealed");
    g.push(open).expect("pushed");
    let (run, track) = (w.id(), eventfull_store::describe::track_def_id(&def));
    let channel = |lane: usize| values.iter().skip(lane).step_by(2).map(|v| f64::from(*v)).collect::<Vec<_>>();
    // with open steps, then closed
    let live = counted(&store, (run, track), What::Numbers(Lanes::All));
    drop(g);
    w.close(CloseAs::Closed).expect("closed");
    let closed = counted(&store, (run, track), What::Numbers(Lanes::All));
    for c in [live, closed] {
        assert_eq!(c.progress().held, 20_000, "time steps");
        assert_counts(&c.spreads()[0], &channel(0));
        assert_counts(&c.spreads()[1], &channel(1));
        assert_eq!((c.spreads()[0].unread(), c.dropped()), (0, 0));
    }
}

#[test]
fn a_track_without_items() {
    let store = memory();
    let (mut w, e, input) = frames::begin(&store).expect("begun");
    drop(e);
    w.close(CloseAs::Closed).expect("closed");
    let mut w = begin(&store);
    let (s, samples) = series(&mut w, Element::F32, 1);
    drop(s);
    let samples = (w.id(), samples);
    w.close(CloseAs::Closed).expect("closed");
    let mut w = begin_named(&store, "grid");
    let def = numbers(ElementDesc::of(Element::F32), 1, axes());
    drop(w.add_grid_track::<f32>(&def, Tick(0), None).expect("grid"));
    let cells = (w.id(), eventfull_store::describe::track_def_id(&def));
    w.close(CloseAs::Closed).expect("closed");
    let all = || What::Numbers(Lanes::All);
    for (at, what) in [((input.id, input.track), fields()), (samples, all()), (cells, all())] {
        let c = counted(&store, at, what);
        assert!(!c.spreads().is_empty());
        for s in c.spreads() {
            assert_counts(s, &[]);
        }
        assert_eq!((c.progress().held, c.progress().share()), (0, 1.0));
    }
}

#[test]
fn a_track_not_counted_as_asked_is_refused() {
    let store = memory();
    let (mut w, e, input) = frames::begin(&store).expect("begun");
    drop(e);
    w.close(CloseAs::Closed).expect("closed");
    let mut w = begin(&store);
    let (s, samples) = series(&mut w, Element::F32, 3);
    drop(s);
    let samples = (w.id(), samples);
    w.close(CloseAs::Closed).expect("closed");
    let refused = |(run, track), what| {
        let held = store.read_run(run).expect("read");
        let why = eventfull_spread::Counter::new(held.chain_of(track), track, what, &ww_self::signature::no_resolve);
        why.expect_err("refused")
    };
    let frames = (input.id, input.track);
    let paths = |n: usize| What::Fields(vec!["level".into(); n]);
    assert!(matches!(refused(frames, What::Numbers(Lanes::All)), Error::Input(_)));
    assert!(matches!(refused(samples, paths(1)), Error::Input(_)));
    assert!(matches!(refused(frames, What::Fields(vec!["volume".into()])), Error::Field { path, .. } if path == "volume"));
    assert!(matches!(refused(samples, What::Numbers(Lanes::These(1..1))), Error::Nothing));
    assert!(matches!(refused(frames, paths(SPREADS_MAX + 1)), Error::TooMany { asked } if asked == SPREADS_MAX + 1));
    assert!(matches!(refused(samples, What::Numbers(Lanes::These(2..4))), Error::Lanes { held: 3 }));
}
