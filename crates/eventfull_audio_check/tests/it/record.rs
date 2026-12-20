use std::io::Cursor;

use eventfull_audio_check::{RecordError, Report, Stats, Take, parse, record, record_run, replay, show};
use eventfull_audio_in::Container;
use eventfull_audio_in::{FakeEndpoint, FakeInput, FakeStep, Format, Period, RefusalOwned, StopCauseOwned, UMC202HD_ID, fake_samples};
use eventfull_audio_record::Recording;
use eventfull_store::{MemoryBound, Store, StoreOptions};
use eventfull_time::Tick;
use exact_units::Count;

const AT_96K: Format = Format::int(96_000, 2, Container::bounded(32), 24).with_mask(0x3);

fn run(endpoint: FakeEndpoint, frames: u64) -> (Report, Vec<u8>) {
    let (report, sink) =
        record(&FakeInput::new(endpoint), UMC202HD_ID, AT_96K, Period::Default, frames, Cursor::new(Vec::new())).expect("records");
    (report, sink.into_inner())
}

#[test]
fn ten_seconds_at_96k_hold_the_device_samples_unchanged() {
    let (report, file) = run(FakeEndpoint::umc202hd(), 960_000);
    let wav = parse(&file).expect("the file reads back");
    assert_eq!(wav.format, AT_96K);
    assert_eq!(wav.data.len(), 7_680_000);
    let expected = fake_samples(AT_96K, 0, 960_000);
    assert!(wav.data == expected.as_slice(), "the file holds the device samples");
    let mut stats = Stats::new(&wav.format);
    stats.add(wav.data);
    assert_eq!(stats.hash(), report.stats.hash(), "the file's hash is the recording's");
    assert_eq!(report.frames.get(), 960_000);
    assert_eq!(report.blocks.get(), 1_000);
    assert_eq!(report.first_position, Some(0));
    assert_eq!(report.stats.padding_nonzero(), 0);
    assert_eq!(report.stop, Some(StopCauseOwned::Caller));
    assert!(report.clean(), "{report:?}");
}

#[test]
fn the_last_block_is_cut_at_the_frame_asked_for() {
    let (report, file) = run(FakeEndpoint::umc202hd(), 1_000);
    assert_eq!(report.frames.get(), 1_000);
    assert_eq!(parse(&file).expect("reads back").data, fake_samples(AT_96K, 0, 1_000));
}

#[test]
fn a_skip_is_reported_and_left_as_it_is() {
    let (report, file) = run(FakeEndpoint::umc202hd().with_step(2, FakeStep::Skip(480)), 3 * 960);
    assert_eq!(report.discontinuities.get(), 1);
    assert_eq!(report.lost.get(), 480);
    assert!(!report.clean());
    let data = parse(&file).expect("reads back").data.to_vec();
    let expected = [fake_samples(AT_96K, 0, 2 * 960), fake_samples(AT_96K, 2 * 960 + 480, 960)].concat();
    assert!(data == expected, "nothing is filled in");
}

#[test]
fn flags_and_overruns_are_counted() {
    let endpoint = FakeEndpoint::umc202hd()
        .with_step(1, FakeStep::Flag)
        .with_step(2, FakeStep::Silent)
        .with_step(3, FakeStep::TimestampError)
        .with_step(4, FakeStep::Overrun(960));
    let (report, _) = run(endpoint, 6 * 960);
    assert_eq!((report.flagged.get(), report.discontinuities.get()), (1, 1));
    assert_eq!(report.silent.get(), 1);
    assert_eq!(report.timestamp_errors.get(), 1);
    assert_eq!((report.overruns.get(), report.overrun_frames.get()), (1, 960));
    assert!(!report.clean());
}

#[test]
fn a_device_gone_ends_the_recording_early() {
    let (report, file) = run(FakeEndpoint::umc202hd().with_step(5, FakeStep::Gone), 960_000);
    assert_eq!(report.frames.get(), 5 * 960);
    assert_eq!(report.stop, Some(StopCauseOwned::DeviceGone));
    assert_eq!(parse(&file).expect("the file is whole").data.len(), 5 * 960 * 8);
    assert!(!report.clean());
}

#[test]
fn a_refused_format_names_what_the_device_takes() {
    let input = FakeInput::new(FakeEndpoint::umc202hd());
    let asked = Format::int(96_000, 2, Container::bounded(16), 16);
    let Err(RecordError::Refused(RefusalOwned::FormatRefused { accepted, .. })) =
        record(&input, UMC202HD_ID, asked, Period::Default, 960, Cursor::new(Vec::new()))
    else {
        panic!("the format is refused");
    };
    assert_eq!(accepted.len(), 6);
}

#[test]
fn a_start_offset_is_reported_and_the_run_is_clean() {
    let (report, file) = run(FakeEndpoint::umc202hd().stamping_at_end(), 96_000);
    assert_eq!(report.first_position, Some(960));
    assert_eq!(report.start_offset.map(|frames| frames.get()), Some(960));
    assert_eq!(report.discontinuities.get(), 0);
    assert!(report.clean(), "{report:?}");
    assert!(
        parse(&file).expect("reads back").data == fake_samples(AT_96K, 0, 96_000),
        "every frame from the start on"
    );
    let text = show::report(&report, &show::plain);
    assert!(text.contains("start      offset 960 frames"), "{text}");
    assert!(
        text.contains("first block read 10.200 ms after the start; blocks read 0.200 ms to 0.200 ms after"),
        "{text}"
    );
}

#[test]
fn a_first_buffer_really_lost_is_a_gap() {
    let (report, _) = run(FakeEndpoint::umc202hd().with_step(0, FakeStep::Skip(960)), 9_600);
    assert_eq!((report.first_position, report.start_offset), (Some(960), None));
    assert_eq!((report.discontinuities.get(), report.lost.get()), (1, 960));
    assert!(!report.clean());
    let text = show::report(&report, &show::plain);
    assert!(text.contains("at position 960, the frames before it lost"), "{text}");
}

#[test]
fn the_clock_is_fitted_with_its_error_and_the_length_it_needs() {
    let (report, _) = run(FakeEndpoint::umc202hd(), 96_000);
    let clock = report.clock().expect("a second of blocks");
    assert!(clock.ppm.abs() < 0.1 && !clock.trusted(), "{clock:?}");
    let text = show::report(&report, &show::plain);
    assert!(text.contains("within 10 ppm takes a run of 150 s"), "{text}");
}

#[test]
fn a_run_holds_all_its_report_says() {
    let endpoint = FakeEndpoint::umc202hd()
        .with_step(1, FakeStep::Flag)
        .with_step(2, FakeStep::Silent)
        .with_step(3, FakeStep::TimestampError)
        .with_step(4, FakeStep::Overrun(960))
        .with_step(5, FakeStep::Skip(7))
        .stamping_at_end();
    let input = FakeInput::new(endpoint);
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::default()).expect("a memory store");
    // the last block is cut
    let take = Take {
        id: UMC202HD_ID,
        format: AT_96K,
        period: Period::Default,
        frames: Count::new(9 * 960 + 100),
        note: "",
        epoch: 1,
    };
    let (report, finished) = record_run(&input, &take, &store).expect("records");
    assert_eq!((report.discontinuities.get(), report.overruns.get(), report.frames.get()), (2, 1, 8_740));
    let recording = Recording::open(&store, finished.run).expect("opens");
    assert_eq!(replay(&recording).expect("reads"), report);
    // the fake's counter runs on the device's clock from 1 ms, past the overrun and the skip, its times rounded down
    // to whole nanoseconds
    let map = finished.host_map.expect("a map");
    assert_eq!(recording.host_map(), Some(&map));
    let [s] = map.segments() else { panic!("one segment: {map:?}") };
    let (num, den) = s.slope().parts();
    assert_eq!((s.b0(), s.error()), (Tick(1_000_000), 2));
    assert!((num as f64 / den as f64 - 1.0).abs() < 1e-7, "{num}/{den}");
    let mut samples = Vec::new();
    recording.samples(None, |_, bytes| samples.extend_from_slice(bytes)).expect("reads");
    assert!(samples.ends_with(&fake_samples(AT_96K, 9 * 960 + 960 + 7, 100)));
}
