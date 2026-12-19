use std::io::Cursor;

use eventfull_audio_check::{RecordError, Report, Stats, parse, record};
use eventfull_audio_in::{FakeEndpoint, FakeInput, FakeStep, Format, Period, RefusalOwned, StopCauseOwned, UMC202HD_ID, fake_samples};

const AT_96K: Format = Format::int(96_000, 2, 32, 24).with_mask(0x3);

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
    let asked = Format::int(96_000, 2, 16, 16);
    let Err(RecordError::Refused(RefusalOwned::FormatRefused { accepted, .. })) =
        record(&input, UMC202HD_ID, asked, Period::Default, 960, Cursor::new(Vec::new()))
    else {
        panic!("the format is refused");
    };
    assert_eq!(accepted.len(), 6);
}
