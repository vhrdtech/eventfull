//! The counting thread: its reports, cancel, a live run followed to its close.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use eventfull_samples::frames::{self, Frame};
use eventfull_spread::{Detail, Error, Job, Lanes, Report, State, Target, What};
use eventfull_store::CloseAs;
use ww_self::signature::no_resolve;
use ww_tape::Element;

use crate::counts::{fields, naive};
use crate::tracks::{assert_counts, begin, memory, series};

/// Reports of `job` until one is as `wanted`, each waited for by `woken`.
fn until(job: &Job, woken: &Receiver<()>, wanted: impl Fn(&Report) -> bool) -> Arc<Report> {
    loop {
        let report = job.report();
        if wanted(&report) {
            return report;
        }
        assert!(!report.state.is_end(), "ended otherwise: {:?}", report.state);
        woken.recv().expect("the thread lives until it ends");
    }
}

fn wake(woken: Sender<()>) -> eventfull_spread::Wake {
    // the test may be over before the thread
    Arc::new(move || {
        woken.send(()).ok();
    })
}

#[test]
fn a_cancelled_job_keeps_what_it_counted() {
    let store = Arc::new(memory());
    let mut w = begin(&store);
    let (mut s, track) = series(&mut w, Element::I16, 1);
    let values: Vec<i16> = (0..1_500_000).map(|i| i16::try_from(i % 30_000).expect("in range")).collect();
    s.push_samples(&values).expect("pushed");
    drop(s);
    let target = Target { run: w.id(), track, what: What::Numbers(Lanes::All) };
    w.close(CloseAs::Closed).expect("closed");

    // each report holds the thread until the test lets it go on
    let (woken, reports) = channel();
    let (go, gate) = channel::<()>();
    let gate = Mutex::new(gate);
    let held = Arc::new(move || {
        woken.send(()).expect("the test waits");
        gate.lock().expect("one thread").recv().expect("the test lets go");
    });
    let job = Job::start(store, target, no_resolve, held).expect("started");
    reports.recv().expect("a first report");
    let first = job.report();
    assert!(matches!(first.state, State::Counting), "{:?}", first.state);
    assert!(
        0 < first.progress.passed && first.progress.passed < first.progress.held,
        "midway: {:?}",
        first.progress
    );
    let counted = |r: &Report| {
        let passed = usize::try_from(r.progress.passed).expect("fits");
        assert_counts(&r.spreads[0], &values[..passed].iter().map(|v| f64::from(*v)).collect::<Vec<_>>());
    };
    counted(&first);
    job.cancel();
    go.send(()).expect("the thread waits");
    reports.recv().expect("a last report");
    let last = job.report();
    go.send(()).expect("the thread waits");
    assert!(matches!(last.state, State::Cancelled), "{:?}", last.state);
    assert_eq!(last.progress, first.progress, "nothing more was read");
    counted(&last);
}

#[test]
fn a_live_events_track_is_followed_to_its_close() {
    let store = Arc::new(memory());
    let (mut w, mut e, input) = frames::begin(&store).expect("begun");
    let (first, rest) = input.frames.split_at(120);
    frames::push(&mut e, first).expect("pushed");
    e.seal().expect("sealed");
    let (woken, reports) = channel();
    let target = Target { run: input.id, track: input.track, what: fields() };
    let job = Job::start(Arc::clone(&store), target, no_resolve, wake(woken)).expect("started");
    let following = until(&job, &reports, |r| matches!(r.state, State::Following) && r.progress.passed == 120);
    assert_counts(&following.spreads[0], &naive(first).0);

    frames::push(&mut e, rest).expect("pushed");
    e.seal().expect("sealed");
    until(&job, &reports, |r| matches!(r.state, State::Following) && r.progress.passed == 300);
    drop(e);
    w.close(CloseAs::Closed).expect("closed");
    let done = until(&job, &reports, |r| matches!(r.state, State::Done));
    let (levels, ids, _) = naive(&input.frames);
    assert_counts(&done.spreads[0], &levels);
    assert_counts(&done.spreads[1], &ids);
}

#[test]
fn a_live_track_reports_as_fast_as_its_reports_are_taken() {
    let store = Arc::new(memory());
    let (mut w, mut e, input) = frames::begin(&store).expect("begun");
    let mut parts = input.frames.chunks(50);
    let mut write = || {
        frames::push(&mut e, parts.next().expect("a part")).expect("pushed");
        e.seal().expect("sealed");
    };
    write();
    let (woken, reports) = channel();
    let target = Target { run: input.id, track: input.track, what: fields() };
    let job = Job::start(Arc::clone(&store), target, no_resolve, wake(woken)).expect("started");
    let follows = |passed: u64| move |r: &Report| matches!(r.state, State::Following) && r.progress.passed == passed;
    until(&job, &reports, follows(50));

    // two parts more, and the report of the first of them is not taken before the second is there
    write();
    reports.recv().expect("a report");
    write();
    until(&job, &reports, follows(150));

    write();
    reports.recv().expect("a report");
    write();
    write();
    drop(e);
    w.close(CloseAs::Closed).expect("closed");
    reports.recv().expect("a report");
    let last = job.report();
    assert!(matches!(last.state, State::Done), "nothing between the one not taken and the end: {:?}", last.state);
    assert_eq!(last.progress.passed, 300);
}

#[test]
fn open_samples_of_a_live_series_count_once() {
    let store = Arc::new(memory());
    let mut w = begin(&store);
    let (mut s, track) = series(&mut w, Element::I16, 1);
    let values: Vec<i16> = (0..30_000).collect();
    s.push_samples(&values[..100]).expect("pushed");
    let (woken, reports) = channel();
    let target = Target { run: w.id(), track, what: What::Numbers(Lanes::All) };
    let job = Job::start(Arc::clone(&store), target, no_resolve, wake(woken)).expect("started");
    until(&job, &reports, |r| matches!(r.state, State::Following) && r.progress.passed == 100);
    s.push_samples(&values[100..]).expect("pushed");
    drop(s);
    w.close(CloseAs::Closed).expect("closed");
    let done = until(&job, &reports, |r| matches!(r.state, State::Done));
    assert_counts(&done.spreads[0], &values.iter().map(|v| f64::from(*v)).collect::<Vec<_>>());
}

#[test]
fn a_dropped_job_lets_go_of_the_store() {
    let store = Arc::new(memory());
    let (mut w, e, input) = frames::begin(&store).expect("begun");
    let (woken, reports) = channel();
    let target = Target { run: input.id, track: input.track, what: fields() };
    let job = Job::start(Arc::clone(&store), target, no_resolve, wake(woken)).expect("started");
    until(&job, &reports, |r| matches!(r.state, State::Following));
    drop(job);
    // the sender goes with the thread and all it holds
    while reports.recv().is_ok() {}
    drop(e);
    w.close(CloseAs::Closed).expect("closed");
}

#[test]
fn a_track_not_counted_as_asked_fails_the_job() {
    let store = Arc::new(memory());
    let (mut w, e, input) = frames::begin(&store).expect("begun");
    drop(e);
    w.close(CloseAs::Closed).expect("closed");
    let (woken, reports) = channel();
    let target = Target {
        run: input.id,
        track: input.track,
        what: What::Fields(vec!["volume".into()]),
    };
    let job = Job::start(store, target, no_resolve, wake(woken)).expect("started");
    reports.recv().expect("a report");
    let report = job.report();
    assert!(
        matches!(&report.state, State::Failed(Error::Field { path, .. }) if path == "volume"),
        "{:?}",
        report.state
    );
}

/// Every fifth of `frames` last, past the reorder window.
fn some_late(frames: &[Frame]) -> (Vec<Frame>, Vec<Frame>) {
    let part = |late: bool| frames.iter().enumerate().filter(|(k, _)| (k % 5 == 2) == late).map(|(_, f)| f.clone()).collect();
    (part(false), part(true))
}

/// Late items count as the others do, those of a closed run and those that come while the count follows, and the quiet
/// between items is that between all of them in the end.
#[test]
fn late_items_count_with_the_others() {
    for is_live in [false, true] {
        let store = Arc::new(memory());
        let (mut w, mut e, input) = frames::begin(&store).expect("begun");
        let (own, late) = some_late(&input.frames);
        frames::push(&mut e, &own).expect("pushed");
        e.seal().expect("sealed");
        let (woken, reports) = channel();
        let start = || {
            let target = Target { run: input.id, track: input.track, what: fields() };
            Job::start(Arc::clone(&store), target, no_resolve, wake(woken.clone())).expect("started")
        };
        let job = is_live.then(&start);
        let mut finish = || {
            frames::push(&mut e, &late).expect("pushed");
            e.seal().expect("sealed");
        };
        if let Some(job) = &job {
            until(job, &reports, |r| matches!(r.state, State::Following) && r.progress.passed == own.len() as u64);
            finish();
            until(job, &reports, |r| {
                matches!(r.state, State::Following) && r.progress.passed == input.frames.len() as u64
            });
        } else {
            finish();
        }
        drop(e);
        assert!(w.close(CloseAs::Closed).expect("closed").backfill.is_some());
        let job = job.unwrap_or_else(&start);
        let done = until(&job, &reports, |r| matches!(r.state, State::Done));
        assert_eq!((done.progress.passed, done.progress.held), (input.frames.len() as u64, input.frames.len() as u64));
        let (levels, ids, unread) = naive(&input.frames);
        assert_counts(&done.spreads[0], &levels);
        assert_counts(&done.spreads[1], &ids);
        assert_eq!(done.spreads[0].unread(), unread);
        let Some(Detail::Items(items)) = &done.detail else {
            panic!("an events track")
        };
        let frames = &input.frames;
        let quiet = frames.windows(2).enumerate().map(|(i, pair)| {
            let last = frames[..=i].iter().map(|f| f.1).max().expect("some");
            (pair[1].0 - last).max(0) as f64
        });
        assert_counts(items.quiet(), &quiet.collect::<Vec<_>>());
        assert_eq!(items.unread(), 0);
    }
}
