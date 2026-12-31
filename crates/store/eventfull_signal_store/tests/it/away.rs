//! A signal of a project on another PC, read without waiting.

use std::path::Path;

use eventfull_remote_store::{Bell, FakeHome, LONG};
use eventfull_signal::{ReadError, Repeats, SignalRead, Step};
use eventfull_signal_store::RunSignals;
use eventfull_signal_testkit::Random;
use eventfull_store::{Follow, ReadView, RunOptions, Store, StoreOptions};
use eventfull_time::{ClockKey, Tick, TickSpan};
use exact_units::Ratio64;
use ww_tape::Element;

use crate::written::{Place, Written};

#[test]
fn a_read_that_does_not_wait_says_away_and_goes_on_where_it_was() {
    let shape = (1, Ratio64::new(1, 1).expect("a period"));
    let options = RunOptions { chunk_bytes: 1 << 16, ..RunOptions::deterministic() };
    let mut w = Written::begin_as(Place::file(), (ClockKey(3), Element::Bool), shape, 0, options);
    let mut random = Random::new(1);
    let samples: Vec<bool> = (0..4_000_000).map(|_| random.one_in(400)).collect();
    w.series().push_samples(&samples).expect("samples");
    w.close();
    w.store.project().flush().expect("written");
    let expected: Vec<i64> = (1..samples.len()).filter(|i| samples[*i] != samples[i - 1]).map(|i| i as i64).collect();

    let Place::File(folder) = &w.place else {
        panic!("a project in a file")
    };
    let (shown, cache) = (Path::new("/other-pc/project"), tempfile::tempdir().expect("scratch"));
    let home = FakeHome::of(folder.path()).expect("the folder reads");
    let files = home.files(cache.path(), shown, LONG);
    let bell = Bell::of(&files);
    let options = StoreOptions { files, ..StoreOptions::deterministic() };
    let store = Store::open_read(&shown.join("p.wwt"), options, Follow::OnRefresh).expect("the other PC's project");
    let run = RunSignals::open(&store, w.run).expect("the run");
    let signal = run.series(&store, w.track).expect("a signal");

    home.shut();
    let view = ReadView::new();
    let range = TickSpan::new(Tick(1), signal.known_to()).expect("in order");
    let mut cursor = signal.changes(range, Repeats::Last).expect("it reads nothing yet");
    let (mut told, mut waited) = (Vec::new(), 0);
    loop {
        // each time it lacks bytes one more request is answered
        let mut is_first = true;
        let is_over = bell.until(|| {
            view.read(|| match cursor.next() {
                Ok(Step::Changes(changes)) => {
                    told.extend_from_slice(changes.ticks);
                    Some(false)
                }
                Ok(Step::Start { level, .. }) => {
                    assert!(level.is_some(), "sample 0 is read");
                    Some(false)
                }
                Ok(Step::End(_)) => Some(true),
                Ok(step) => panic!("nothing is missing: {step:?}"),
                Err(ReadError::Away(_)) => {
                    if std::mem::take(&mut is_first) {
                        waited += 1;
                        home.let_through(1);
                    }
                    None
                }
                Err(e) => panic!("the bytes only take long: {e:?}"),
            })
        });
        if is_over {
            break;
        }
    }
    assert!(waited > 1, "it lacked bytes at its start and further on");
    assert!(told == expected, "{} changes told of {}", told.len(), expected.len());
}
