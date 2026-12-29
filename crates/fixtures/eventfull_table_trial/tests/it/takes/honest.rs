//! The test that every reader of recordings passes, and what it finds.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use eventfull_reader_module::api::{Amount, FileHeadOwned, FoundOwned, ReaderInfoOwned, RequestOwned, RestOwned, Sure};
use eventfull_reader_module::{Desk, Module, Reader, Result as ReadResult, Work, value};
use eventfull_table_host::FeedLink;
use eventfull_table_testkit::{Sample, check_readers, check_readers_program, check_recordings, read_whole};
use eventfull_table_trial::{LyingTakes, NOTES, Piece, SOUND, Take, TakeFault, TakeLie, TakesSettings, faulty_takes, takes, takes_file};
use eventfull_takes_trial::recording;
use exact_units::{Micros, Nanos};
use ww_tape::ItemsOwned;
use ww_version::WireVersion;

use super::{LEVELS, PROGRAM, samples};

/// Three takes, short enough to be damaged at every byte: with gaps, with a gap alone, and with notes.
fn short() -> Vec<u8> {
    let take = |channels, pieces| Take { channels, period: Micros::new(10), pieces };
    let holes = vec![
        Piece::Lost(2),
        Piece::Samples(samples(6, 2)),
        Piece::Note(3000, 7),
        Piece::Lost(3),
        Piece::NotesLost(1),
        Piece::Samples(samples(4, 2)),
        Piece::Lost(1),
    ];
    takes_file(
        &LEVELS,
        &[
            take(2, holes),
            take(1, vec![Piece::Lost(5)]),
            take(1, vec![Piece::Note(1, 2), Piece::Samples(samples(9, 1))]),
        ],
    )
}

fn sample(bytes: &[u8]) -> Sample<'_> {
    Sample { reader: "takes", name: "a.take", bytes }
}

fn check(module: &Module, sample: Sample<'_>) {
    check_recordings(module, FeedLink::in_app(|request, carrier| module.attach(request, carrier)), &[sample], &[]);
}

#[test]
fn the_reader_of_takes_keeps_the_contract() {
    let module = takes();
    let link = FeedLink::in_app(|request, carrier| module.attach(request, carrier));
    let file = short();
    check_recordings(&module, link, &[Sample { reader: "takes", name: "a.take", bytes: &file }], &[]);
}

/// Larger than a frame, so that its feed rests for want of room.
#[test]
fn a_long_recording_is_the_same_in_frames_of_any_size() {
    let long = Take {
        channels: 2,
        period: Micros::new(21),
        pieces: vec![Piece::Samples(samples(20_000, 2)), Piece::Lost(3)],
    };
    check(&takes(), sample(&takes_file(&[], &[long])));
}

#[test]
fn a_program_of_recordings_keeps_the_contract() {
    check_readers_program(Path::new(PROGRAM), &[sample(&short())], &[]);
}

/// A file that ends too early gives what is there, and says what is not.
#[test]
fn a_file_cut_short_gives_its_good_part() {
    let module = takes();
    let link = FeedLink::in_app(|request, carrier| module.attach(request, carrier));
    let file = takes_file(
        &[],
        &[Take {
            channels: 1,
            period: Micros::new(10),
            pieces: vec![Piece::Samples(samples(9, 1))],
        }],
    );
    let read = |bytes: &[u8]| {
        let settings = vec![value(&TakesSettings::default()).unwrap()];
        read_whole(&module, &link, &module.readers().readers[0], "a.take", bytes, settings).unwrap()
    };
    let cut = read(&file[..file.len() - 5]);
    assert_eq!(cut.recordings[&0].tracks[&SOUND].samples[0].values.get::<i16>().unwrap(), &samples(9, 1)[..6]);
    assert_eq!(cut.rest.left_out[0].text, "Take 1 ends 3 samples too early.");
    assert_eq!((cut.rest.short.len(), cut.rest.short[0].track), (1, SOUND));
    assert_eq!(read(&file).rest.short, []);
}

/// What the test says of a module that it does not pass.
fn found(check: impl FnOnce()) -> Option<String> {
    let caught = catch_unwind(AssertUnwindSafe(check)).err()?;
    Some(
        caught
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| caught.downcast_ref::<&str>().map(|said| (*said).to_owned()))
            .unwrap_or_default(),
    )
}

#[test]
fn every_lie_about_a_recording_is_found() {
    let file = short();
    let all = TakeLie::ALL.into_iter().chain([(TakeLie::TwoJobs, "two jobs read recordings at once")]);
    for (lie, words) in all {
        let module = LyingTakes::new(lie);
        let link = FeedLink::in_app(|request, carrier| module.attach(request, carrier));
        let said = found(|| check_recordings(&module, link, &[sample(&file)], &[]));
        let said = said.unwrap_or_else(|| panic!("{lie:?} is not found"));
        // here a gap runs over what the file states before it runs over the last number
        let is_named = said.contains(words) || (lie == TakeLie::EndlessGap && said.contains("items that the file states"));
        assert!(is_named, "{lie:?}: {said}");
    }
}

#[test]
fn every_fault_of_an_author_is_found() {
    for fault in TakeFault::ALL {
        let module = faulty_takes(fault);
        let said = found(|| check(&module, Sample { reader: "faulty", name: "a.bad", bytes: &[0; 100] }));
        assert!(said.is_some(), "{fault:?} is not found");
    }
}

/// A reader whose crate has the wire version `w0.0`, as a new crate has.
struct Unstable;

impl Reader for Unstable {
    fn info(&self) -> ReaderInfoOwned {
        ReaderInfoOwned {
            id: "unstable".to_owned(),
            settings: vec![],
            ..takes().readers().readers.remove(0)
        }
    }

    fn recognise(&self, _: &FileHeadOwned) -> Option<(Sure, String)> {
        Some((Sure::Sure, "It reads every file.".to_owned()))
    }

    fn read(&self, _: RequestOwned, mut desk: Desk) -> Work<ReadResult<RestOwned>> {
        Box::pin(async move {
            let mut recording = recording(1, 1, Nanos::new(1000), 0)?;
            if let ItemsOwned::ShrinkWrap(ty) = &mut recording.tracks[1].def.items {
                ty.wire = Some(WireVersion::new(0, 0));
            }
            let wanted = desk.choose(FoundOwned { recordings: vec![recording], ..FoundOwned::default() }).await;
            for recording in &wanted.recordings {
                desk.open(recording).await?.finish().await?;
            }
            Ok(RestOwned::default())
        })
    }
}

#[test]
fn items_that_no_project_keeps_are_found() {
    let module = Module::new("org.example.unstable", "Unstable", "1.0.0", "MIT").reader(Unstable);
    let said = found(|| check(&module, Sample { reader: "unstable", name: "a.bad", bytes: &[0; 100] }));
    let said = said.expect("it is found");
    assert!(said.contains("set `w1.0` or later"), "{said}");
}

#[test]
fn the_test_of_tables_sends_a_reader_of_recordings_to_the_other_one() {
    let said = found(|| check_readers(&takes(), &[sample(&short())], &[])).unwrap();
    assert!(said.contains("check it by `check_recordings`"), "{said}");
}

/// What an author asks of the numbers.
#[test]
fn a_recording_reads_as_lists() {
    let module = takes();
    let link = FeedLink::in_app(|request, carrier| module.attach(request, carrier));
    let info = &module.readers().readers[0];
    let whole = read_whole(&module, &link, info, "a.take", &short(), vec![value(&TakesSettings::default()).unwrap()]);
    let whole = whole.unwrap();
    assert_eq!(whole.found.recordings[0].tracks[0].amount, Some(Amount::Stated(16)));
    let sound = &whole.recordings[&0].tracks[&SOUND];
    let places: Vec<_> = sound.samples.iter().map(|samples| (samples.first, samples.at.0, samples.values.len())).collect();
    assert_eq!(places, [(2, 20_000, 12), (11, 110_000, 8)]);
    assert_eq!(sound.samples[0].values.get::<i16>().unwrap(), samples(6, 2));
    assert_eq!((sound.gaps.as_slice(), sound.len), (&[(0, 2), (8, 3), (15, 1)][..], Some(16)));
    let note = &whole.recordings[&0].tracks[&NOTES].items[0];
    assert_eq!((note.number, note.start.0, note.payload.as_slice()), (0, 3000, &7_u32.to_le_bytes()[..]));
    assert_eq!(whole.recordings[&1].tracks[&SOUND].gaps, [(0, 5)]);
}
