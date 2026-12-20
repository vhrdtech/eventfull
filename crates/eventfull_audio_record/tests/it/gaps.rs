use eventfull_audio_in::{Block, BlockFlags, BlockMark, Captured, EventOwned, FakeStep, StopCauseOwned, fake_samples};
use eventfull_audio_record::{
    At, FLAG_DISCONTINUITY, FLAG_PADDING, FLAG_SILENT, FLAG_TIMESTAMP_ERROR, RecordError, Recorder, RecorderOptions, Recording, Segment,
};
use eventfull_store::RunOptions;
use eventfull_time::Tick;
use exact_units::{Count, Index, Nanos};
use shrink_wrap::prelude::RefVec;

use super::{FORMAT, assert_holds, device, memory, open, record, samples};

fn segment(first: u64, item: u64, frames: u64) -> Segment {
    Segment { first, item, frames: Count::new(frames) }
}

fn gap(at: u64, lost: Option<u64>, flagged: bool) -> EventOwned {
    EventOwned::Discontinuity { at: Index::new(at), lost: lost.map(Count::new), flagged }
}

const GONE: EventOwned = EventOwned::Stopped { cause: StopCauseOwned::DeviceGone };

fn started() -> At<EventOwned> {
    At {
        from: 0,
        to: 0,
        item: EventOwned::Started { at: Nanos::new(1_000_000) },
    }
}

#[test]
fn an_undisturbed_stream_is_one_segment() {
    let store = memory();
    let (run, delivered) = record(&store, device(50, &[]), FORMAT);
    let recording = Recording::open(&store, run).expect("opens");
    assert_holds(&recording, &delivered);
    assert_eq!(recording.segments(), [segment(0, 0, 48_000)]);
    assert_eq!(recording.frames().get(), 48_000);
    assert_eq!(recording.events(None).expect("reads"), [started(), At { from: 48_000, to: 48_000, item: GONE }]);
    assert_eq!(recording.source().note, "gain at 12 o'clock");
    assert_eq!(Recording::list(&store).expect("lists"), [run]);
}

#[test]
fn lost_frames_are_a_gap_under_an_item_that_counts_them() {
    let store = memory();
    let steps = [(2, FakeStep::Skip(480)), (4, FakeStep::Overrun(1_920)), (4, FakeStep::Flag)];
    let (run, delivered) = record(&store, device(6, &steps), FORMAT);
    let recording = Recording::open(&store, run).expect("opens");
    assert_holds(&recording, &delivered);
    assert_eq!(
        recording.segments(),
        [segment(0, 0, 1_920), segment(2_400, 1_920, 1_920), segment(6_240, 3_840, 1_920)]
    );
    assert_eq!(
        recording.events(None).expect("reads"),
        [
            started(),
            At { from: 1_920, to: 2_400, item: gap(2_400, Some(480), false) },
            At {
                from: 4_320,
                to: 6_240,
                item: EventOwned::Overrun { at: Index::new(4_320), frames: Count::new(1_920) }
            },
            At { from: 6_240, to: 6_240, item: gap(6_240, Some(0), true) },
            At { from: 8_160, to: 8_160, item: GONE },
        ]
    );
    // each block stands where its samples do
    let blocks = recording.blocks(None).expect("reads");
    assert_eq!(blocks.iter().map(|b| b.from).collect::<Vec<_>>(), [0, 960, 2_400, 3_360, 6_240, 7_200]);
    assert!(blocks.iter().all(|b| b.to - b.from == 960 && b.item.position.get() == b.from));
    // a range of frames reads only what touches it
    assert_eq!(recording.blocks(Some(2_500..2_600)).expect("reads").len(), 1);
    assert_eq!(recording.events(Some(2_000..2_100)).expect("reads").len(), 1);
}

#[test]
fn positions_at_a_blocks_end_are_an_offset_and_no_gap() {
    let store = memory();
    let endpoint = device(4, &[(2, FakeStep::Skip(960))]).stamping_at_end();
    let (run, delivered) = record(&store, endpoint, FORMAT);
    let recording = Recording::open(&store, run).expect("opens");
    assert_holds(&recording, &delivered);
    assert_eq!(recording.segments(), [segment(0, 0, 1_920), segment(2_880, 1_920, 1_920)]);
    let span = recording.span().map(|span| (span.start(), span.end()));
    assert_eq!(span, Some((Tick(0), Tick(50_000_000))), "4 800 frames at 96 kHz, the skipped ones counted");
    let events = recording.events(None).expect("reads");
    assert_eq!(
        events.get(1),
        Some(&At {
            from: 0,
            to: 0,
            item: EventOwned::StartOffset { frames: Count::new(960) }
        })
    );
    assert_eq!(events.get(2), Some(&At { from: 1_920, to: 2_880, item: gap(3_840, Some(960), false) }));
    // the mark keeps the position as reported
    assert_eq!(
        recording.blocks(None).expect("reads").first().map(|b| (b.from, b.item.position.get())),
        Some((0, 960))
    );
}

#[test]
fn a_first_buffer_lost_leaves_the_run_start_empty() {
    let store = memory();
    let (run, delivered) = record(&store, device(2, &[(0, FakeStep::Skip(960))]), FORMAT);
    let recording = Recording::open(&store, run).expect("opens");
    assert_holds(&recording, &delivered);
    assert_eq!(recording.segments(), [segment(960, 0, 1_920)]);
    assert_eq!(
        recording.events(None).expect("reads").get(1),
        Some(&At { from: 0, to: 960, item: gap(960, Some(960), false) })
    );
}

#[test]
fn the_devices_flags_stay_with_the_block_and_its_samples() {
    let store = memory();
    let steps = [(1, FakeStep::Flag), (2, FakeStep::Silent), (3, FakeStep::TimestampError)];
    let (run, delivered) = record(&store, device(4, &steps), FORMAT);
    let recording = Recording::open(&store, run).expect("opens");
    assert_holds(&recording, &delivered);
    assert_eq!(recording.segments(), [segment(0, 0, 3_840)]);
    let held = store.read_run(run).expect("reads");
    let track = recording.tracks().blocks;
    let flags: Vec<u32> = held.chain_of(track).items(track, None).expect("reads").items.iter().map(|i| i.flags).collect();
    assert_eq!(flags, [0, FLAG_DISCONTINUITY, FLAG_SILENT, FLAG_TIMESTAMP_ERROR]);
}

/// A block of 100 frames reported at `position`, its samples those of frame `content` on.
fn block(position: u64, bytes: &[u8]) -> Block<'_> {
    Block {
        position: Index::new(position),
        frames: Count::new(100),
        host_time: Nanos::new(0),
        read_time: Nanos::new(0),
        flags: BlockFlags::default(),
        samples: RefVec::new_bytes(bytes),
        queued: None,
    }
}

#[test]
fn what_no_event_told_of_gets_an_item_of_its_own() {
    let store = memory();
    let (_stream, source) = open(device(1, &[]), FORMAT);
    let mut recorder = Recorder::begin(&store, &source, RecorderOptions::new(RunOptions::deterministic(), 1)).expect("begins");
    let bytes: Vec<Vec<u8>> = (0..4).map(|n| fake_samples(FORMAT, n * 100, 100)).collect();
    // missing frames with the event lost; a jump back without one; a jump back told
    let positions = [0, 150, 20, 40];
    for (i, (bytes, at)) in bytes.iter().zip(positions).enumerate() {
        if i == 3 {
            recorder.take(&Captured::Event(gap(40, None, true))).expect("records");
        }
        recorder.take(&Captured::Block(block(at, bytes))).expect("records");
    }
    let run = recorder.finish().expect("closes").run;
    let recording = Recording::open(&store, run).expect("opens");
    assert_eq!(recording.segments(), [segment(0, 0, 100), segment(150, 100, 300)]);
    assert!(samples(&recording) == bytes.concat());
    assert_eq!(
        recording.events(None).expect("reads"),
        [
            At { from: 100, to: 150, item: gap(150, Some(50), false) },
            At { from: 250, to: 250, item: gap(20, None, false) },
            At { from: 350, to: 350, item: gap(40, None, true) },
        ]
    );
    let placed: Vec<(u64, u64)> = recording.blocks(None).expect("reads").iter().map(|b| (b.from, b.item.position.get())).collect();
    assert_eq!(placed, [(0, 0), (150, 150), (250, 20), (350, 40)]);
}

#[test]
fn a_block_that_is_not_its_frames_is_refused() {
    let store = memory();
    let (_stream, source) = open(device(1, &[]), FORMAT);
    let mut recorder = Recorder::begin(&store, &source, RecorderOptions::new(RunOptions::deterministic(), 1)).expect("begins");
    let refused = recorder.take(&Captured::Block(block(0, &[0; 799]))).expect_err("refused");
    assert!(matches!(refused, RecordError::BlockLength { frames: 100, bytes: 799 }), "{refused}");
    assert_eq!(recorder.run(), recorder.finish().expect("closes").run);
}

#[test]
fn a_block_without_frames_is_marked() {
    let store = memory();
    let (_stream, source) = open(device(1, &[]), FORMAT);
    let mut recorder = Recorder::begin(&store, &source, RecorderOptions::new(RunOptions::deterministic(), 1)).expect("begins");
    let empty = Block { frames: Count::new(0), ..block(0, &[]) };
    let mark = BlockMark::from(&empty);
    recorder.take(&Captured::Block(empty)).expect("records");
    let recording = Recording::open(&store, recorder.finish().expect("closes").run).expect("opens");
    assert_eq!(recording.frames().get(), 0);
    assert_eq!(recording.blocks(None).expect("reads"), [At { from: 0, to: 0, item: mark }]);
}

#[test]
fn bits_set_below_the_valid_ones_are_marked_and_counted() {
    let store = memory();
    let (_stream, source) = open(device(1, &[]), FORMAT);
    let mut recorder = Recorder::begin(&store, &source, RecorderOptions::new(RunOptions::deterministic(), 1)).expect("begins");
    let clean = fake_samples(FORMAT, 0, 100);
    let mut padded = fake_samples(FORMAT, 100, 100);
    // the lowest byte of a 24-in-32 sample is padding: set in 3 samples of the second block
    for sample in [0, 7, 199] {
        *padded.get_mut(sample * 4).expect("in the block") = 0x01;
    }
    recorder.take(&Captured::Block(block(0, &clean))).expect("records");
    recorder.take(&Captured::Block(block(100, &padded))).expect("records");
    assert_eq!(recorder.padded().get(), 3);
    let finished = recorder.finish().expect("closes");
    assert_eq!(finished.padded.get(), 3);
    let recording = Recording::open(&store, finished.run).expect("opens");
    let padding = EventOwned::Padding { at: Index::new(100), samples: Count::new(3) };
    assert_eq!(recording.events(None).expect("reads"), [At { from: 100, to: 200, item: padding }]);
    let held = store.read_run(finished.run).expect("reads");
    let track = recording.tracks().blocks;
    let flags: Vec<u32> = held.chain_of(track).items(track, None).expect("reads").items.iter().map(|i| i.flags).collect();
    assert_eq!(flags, [0, FLAG_PADDING]);
    let mut rebuilt = padded.clone();
    for sample in [0, 7, 199] {
        *rebuilt.get_mut(sample * 4).expect("in the block") = 0;
    }
    assert!(samples(&recording) == [clean, rebuilt].concat(), "the device bytes without the padding");
}
