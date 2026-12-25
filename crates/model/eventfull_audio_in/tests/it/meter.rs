use eventfull_audio_in::Mode;
use eventfull_audio_in::{Block, BlockOwned, LEVEL_WINDOW, PEAK_HOLD};
use eventfull_audio_in::{
    BlockFlags, Captured, ClockFitted, Container, EventOwned, Format, Meter, SILENCE_DBFS, StopCauseOwned, StreamInfoOwned,
};
use exact_units::{Count, Index, Nanos};
use shrink_wrap::prelude::RefVec;

const RATE: u32 = 48_000;
/// Frames of one block: 10 ms.
const BLOCK: u32 = 480;
/// Frames of one level window: 20 ms.
const WINDOW: u32 = 960;
/// Blocks of one level window.
const BLOCKS: u64 = 2;

fn format() -> Format {
    Format::int(RATE, 2, Container::bounded(32), 24).with_mask(0x3)
}

fn meter() -> Meter {
    let info = StreamInfoOwned {
        endpoint: "fake".to_owned(),
        format: format(),
        period: Nanos::new(10_000_000),
        buffer: Count::new(BLOCK),
        backend: "test".to_owned(),
        realtime: true,
        mode: Mode::Exclusive,
    };
    Meter::new(info, LEVEL_WINDOW, PEAK_HOLD)
}

/// A 24-bit sample at the top of its 32-bit container, as a fraction of full scale.
fn sample(fraction: f64) -> [u8; 4] {
    #[expect(clippy::cast_possible_truncation, reason = "a 24-bit code")]
    let code = (fraction * f64::from(1 << 23)).round().clamp(-8_388_608.0, 8_388_607.0) as i32;
    (code << 8).to_le_bytes()
}

/// A block at `position`: channel 0 a square wave of `amplitude`, channel 1 silent; stamped by a device `ppm` fast.
fn block(position: u64, amplitude: f64, ppm: f64, jitter: u64) -> BlockOwned {
    let mut samples = Vec::new();
    for frame in 0..u64::from(BLOCK) {
        let sign = if (position + frame).is_multiple_of(2) { 1.0 } else { -1.0 };
        samples.extend(sample(sign * amplitude));
        samples.extend(sample(0.0));
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "test times"
    )]
    let host = (position as f64 * 1e9 / (f64::from(RATE) * (1.0 + ppm * 1e-6))) as u64 + (position / u64::from(BLOCK) % 2) * jitter;
    BlockOwned {
        position: Index::new(position),
        frames: Count::new(BLOCK),
        host_time: Nanos::new(1_000_000 + host),
        read_time: Nanos::new(1_000_000 + host + 2_000_000),
        flags: BlockFlags::default(),
        samples,
        queued: Some(Count::new(96)),
    }
}

/// `block` as a stream delivers it.
fn borrowed(block: &BlockOwned) -> Block<'_> {
    Block {
        position: block.position,
        frames: block.frames,
        host_time: block.host_time,
        read_time: block.read_time,
        flags: block.flags,
        samples: RefVec::new_bytes(&block.samples),
        queued: block.queued,
    }
}

/// Feeds `blocks` blocks from `from` to `meter`.
fn feed(meter: &mut Meter, from: u64, blocks: u64, amplitude: f64) {
    for i in 0..blocks {
        let block = block(from + i * u64::from(BLOCK), amplitude, 0.0, 0);
        meter.take(&Captured::Block(borrowed(&block)));
    }
}

fn near(value: f32, expected: f32) -> bool {
    (value - expected).abs() < 0.05
}

#[test]
fn levels_come_at_each_window_and_a_peak_is_held() {
    let mut meter = meter();
    feed(&mut meter, 0, BLOCKS - 1, 0.5);
    assert_eq!(meter.levels(), None, "no window ended yet");

    feed(&mut meter, (BLOCKS - 1) * u64::from(BLOCK), 1, 0.5);
    let levels = meter.levels().expect("a window ended").clone();
    assert_eq!(levels.at, Index::new(u64::from(WINDOW)));
    let [left, right] = levels.channels.as_slice() else {
        panic!("two channels")
    };
    assert!(
        near(left.peak.get(), -6.02) && near(left.rms.get(), -6.02) && near(left.held.get(), -6.02),
        "{left:?}"
    );
    assert!(near(right.peak.get(), SILENCE_DBFS) && near(right.rms.get(), SILENCE_DBFS), "{right:?}");

    feed(&mut meter, u64::from(WINDOW), BLOCKS, 0.25);
    let left = meter.levels().expect("a second window").channels[0];
    assert!(near(left.peak.get(), -12.04), "{left:?}");
    assert!(near(left.held.get(), -6.02), "the louder window is held: {left:?}");
}

#[test]
fn a_held_peak_lets_go_after_the_hold() {
    let mut meter = meter();
    feed(&mut meter, 0, BLOCKS, 0.5);
    let windows_held = PEAK_HOLD.get() / LEVEL_WINDOW.get();
    feed(&mut meter, u64::from(WINDOW), windows_held * BLOCKS, 0.25);
    let left = meter.levels().expect("windows ended").channels[0];
    assert!(near(left.held.get(), -12.04), "{left:?}");
}

#[test]
fn samples_at_full_scale_are_counted() {
    let mut meter = meter();
    feed(&mut meter, 0, BLOCKS, 1.0);
    let left = meter.levels().expect("a window").channels[0];
    assert_eq!(left.full_scale, Count::new(u64::from(WINDOW)), "both signs of a full square wave");
    assert!(near(left.peak.get(), 0.0), "{left:?}");
}

#[test]
fn counters_follow_the_blocks_and_events() {
    let mut meter = meter();
    meter.take(&Captured::Event(EventOwned::Started { at: Nanos::new(1_000_000) }));
    meter.take(&Captured::Event(EventOwned::StartOffset { frames: Count::new(3) }));
    feed(&mut meter, 0, 2, 0.1);
    meter.take(&Captured::Event(EventOwned::Discontinuity {
        at: Index::new(1060),
        lost: Some(Count::new(100)),
        flagged: true,
    }));
    meter.take(&Captured::Event(EventOwned::Overrun { at: Index::new(2000), frames: Count::new(960) }));
    let mut silent = block(3000, 0.0, 0.0, 0);
    silent.flags.silent = true;
    silent.flags.timestamp_error = true;
    meter.take(&Captured::Block(borrowed(&silent)));
    meter.take(&Captured::Event(EventOwned::EventsLost { count: Count::new(4) }));
    meter.take(&Captured::Event(EventOwned::Stopped { cause: StopCauseOwned::Caller }));

    let c = meter.counters();
    assert_eq!(c.started, Some(Nanos::new(1_000_000)));
    assert_eq!(c.start_offset, Some(Count::new(3)));
    assert_eq!((c.blocks.get(), c.frames.get()), (3, 3 * u64::from(BLOCK)));
    assert_eq!(c.position, Some(Index::new(3000 + u64::from(BLOCK))));
    assert_eq!(c.queued, Some(Count::new(96)));
    assert_eq!((c.gaps.get(), c.gaps_flagged.get(), c.frames_lost.get()), (1, 1, 100));
    assert_eq!((c.overruns.get(), c.overrun_frames.get()), (1, 960));
    assert_eq!((c.silent_blocks.get(), c.timestamp_errors.get(), c.events_lost.get()), (1, 1, 4));
    assert_eq!(c.stopped, Some(StopCauseOwned::Caller));
}

#[test]
fn the_clock_fit_finds_a_fast_device_and_keeps_its_history() {
    let mut meter = meter();
    // 600 s of 10 ms blocks, the host's times wavering by 20 us
    let blocks = 60_000;
    for i in 0..blocks {
        let block = block(i * u64::from(BLOCK), 0.0, 50.0, 20_000);
        meter.take(&Captured::Block(borrowed(&block)));
    }
    let clock = meter.clock();
    let ClockFitted { ppm, ppm_error, trusted, .. } = clock.estimate.expect("a fit");
    assert!((ppm.get() - 50.0).abs() < 1.0, "{ppm:?} +- {ppm_error:?}");
    assert!(trusted, "{ppm_error:?} after ten minutes");
    let since = clock.trusted_since.expect("trusted at some point");
    assert!(since.get() > 0 && since.get() < 600_000_000_000, "{since:?}");
    assert!(clock.history.len() <= eventfull_audio_in::CLOCK_POINTS_MAX, "{}", clock.history.len());
    assert!(clock.history.len() > 60, "{}", clock.history.len());
    assert!(clock.history.windows(2).all(|w| w[0].after < w[1].after), "in time order");
    assert_eq!(meter.live().clock, clock.estimate);
}
