//! Modules that break the contract with a recording: each job ends with a fault that names what was wrong, and nothing of
//! the file stays.

use eventfull_reader_module::api::{FoundOwned, WantedOwned};
use eventfull_table_host::{FeedLink, RunError};
use eventfull_table_trial::{BITS, LyingTakes, NOTES, Piece, SOUND, Take, TakeLie, takes_file};
use exact_units::Micros;
use futures_lite::future::block_on;

use super::host::{Way, through};
use super::stored::{Watched, assert_nothing_stays, memory};
use super::{Job, LEVELS, all, job, opened_by, samples, short_signals};

/// Two takes with samples, notes and gaps, the last piece a gap.
fn small() -> Vec<u8> {
    let take = Take {
        channels: 1,
        period: Micros::new(10),
        pieces: vec![
            Piece::Samples(samples(500, 1)),
            Piece::Note(7, 1),
            Piece::NotesLost(2),
            Piece::Lost(9),
        ],
    };
    takes_file(&LEVELS, &[take.clone(), take])
}

/// Reads `file` from a module that lies by `lie`: the fault that the host tells. Nothing of the file stays.
fn told(file: &[u8], lie: TakeLie, here: bool) -> String {
    let module = LyingTakes::new(lie);
    let link = FeedLink::in_app(|request, carrier| module.attach(request, carrier));
    let store = memory();
    let mut sink = Watched::new(&store, "one");
    let ended = block_on(through(&module, &link, &job(file, 200, 1024), &mut sink, &Way { here, ..Way::default() }));
    let (error, began) = ended.map(drop).expect_err(&format!("{lie:?} is not seen"));
    assert!(error.is_fault_of_module(), "{lie:?}: {error:?}");
    assert_eq!(module.cancelled(), 1, "{lie:?}: the job goes on in the module");
    let closed: &[&str] = if began { &["Faulty"] } else { &[] };
    assert_eq!(sink.closed, closed, "{lie:?}: {error:?}");
    assert_nothing_stays(&store, &sink, &format!("{lie:?}"));
    error.to_string()
}

#[test]
fn each_lie_about_a_recording_is_named_and_leaves_nothing() {
    let file = small();
    for here in [false, true] {
        for (lie, words) in TakeLie::ALL {
            let said = told(&file, lie, here);
            assert!(said.contains(words), "{lie:?}: {said}");
        }
    }
}

#[test]
fn each_lie_about_digital_signals_is_named_and_leaves_nothing() {
    let file = takes_file(&LEVELS, &[short_signals(), short_signals()]);
    for here in [false, true] {
        for (lie, words) in TakeLie::SIGNALS {
            let said = told(&file, lie, here);
            assert!(said.contains(words), "{lie:?}: {said}");
        }
    }
}

/// In the file above it is the gap at the end that goes past what is stated, here it is a sample.
#[test]
fn more_samples_than_stated_are_named() {
    let take = Take {
        channels: 1,
        period: Micros::new(10),
        pieces: vec![Piece::Samples(samples(500, 1))],
    };
    let said = told(&takes_file(&[], &[take]), TakeLie::FewerStated, false);
    assert!(said.contains("more than the 499 items that the file states"), "{said}");
}

/// The recordings without the table.
fn tracks_alone(found: &FoundOwned) -> WantedOwned {
    WantedOwned { parts: vec![], ..all(found) }
}

/// A module that lets a second job have the feed of the first: the host ends the second, and the first is not shown either.
#[test]
fn a_second_job_with_tracks_ends_by_itself() {
    let file = small();
    let module = LyingTakes::new(TakeLie::TwoJobs);
    let link = FeedLink::in_app(|request, carrier| module.attach(request, carrier));
    let first = opened_by(&module, &file);
    let store = memory();
    let mut sink = Watched::new(&store, "one");
    let job = Job { choose: tracks_alone, ..job(&file, 200, 1024) };
    let ended = block_on(through(&module, &link, &job, &mut sink, &Way::default()));
    let (error, _) = ended.map(drop).expect_err("the second job has no feed of its own");
    assert!(matches!(error, RunError::Module(_)), "{error:?}");
    assert_eq!((sink.closed.as_slice(), module.cancelled()), (&["Failed"][..], 1), "{first:?} is another");
    assert_nothing_stays(&store, &sink, "two jobs");
}

/// The honest one gives the same file whole by the same way, so what is wrong above is the lie.
#[test]
fn the_same_file_is_taken_from_an_honest_module() {
    let file = small();
    let module = eventfull_table_trial::takes();
    let link = FeedLink::in_app(|request, carrier| module.attach(request, carrier));
    let store = memory();
    let mut sink = Watched::new(&store, "one");
    let job = job(&file, 200, 1024);
    block_on(through(&module, &link, &job, &mut sink, &Way::default())).map_err(|(e, _)| e).unwrap();
    assert_eq!((sink.closed.as_slice(), sink.sink.stored().len()), (&["Done"][..], 2));
    assert_eq!(sink.sink.stored()[0].tracks.len(), [SOUND, NOTES].len());
    let file = takes_file(&LEVELS, &[short_signals(), short_signals()]);
    let store = memory();
    let mut sink = Watched::new(&store, "one");
    let job = Job { file: &file, ..job };
    block_on(through(&module, &link, &job, &mut sink, &Way::default())).map_err(|(e, _)| e).unwrap();
    assert_eq!(sink.sink.stored()[0].tracks.len(), [SOUND, NOTES, BITS].len());
}
