//! `picture-lane [SCRATCH]`: a picture lane laid out over a video packet track's frame index (TL-130), on four hours
//! of 60 fps.
//!
//! It writes a synthetic stream to a run in SCRATCH: an IDR picture every two seconds, two B-frames between
//! references, packets of `PAYLOAD` bytes (default 1024). Then, for a window of 4 s, 600 s and the whole video about
//! the middle, on an index opened anew with its reader thread: the first layout (cold: no group read yet), the time
//! until a layout finds every frame it lays out in memory, and a layout then (warm). The page cache is warm from the
//! write. Every layout must read nothing on the calling thread: the index's blocking reads stay at 0.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use eventfull_packets::synth::{Faults, Stream};
use eventfull_packets::{TapeFrames, TrackIds};
use eventfull_picture::{FrameIndex, Picture};
use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockOrigin, Rate, Tick};
use eventfull_view::frames::{FrameSource, PictureLane, PictureLaneInput, PictureSize};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};
use exact_units::Magnitude;

use crate::packet_index::{defs, written};

/// Four hours at 60 fps.
const FRAMES: u64 = 4 * 3600 * 60;
/// Points along the lane, and across.
const LANE_PX: f64 = 1500.0;
const THICK_PX: f32 = 45.0;
/// Layouts timed warm, the median printed.
const WARM_REPS: usize = 21;
/// The longest wait for the reader thread's next group.
const READ_WAIT_MAX: Duration = Duration::from_secs(30);

/// The index as a host's frame source, with no pictures: only the layout is timed.
struct Tape {
    clock: ClockKey,
    index: Arc<TapeFrames>,
}

impl FrameSource for Tape {
    fn clock(&self) -> ClockKey {
        self.clock
    }

    fn index(&self) -> &dyn FrameIndex {
        &*self.index
    }

    fn size(&self) -> [u32; 2] {
        [1920, 1080]
    }

    fn picture(&self, _: u64, _: PictureSize) -> Option<Arc<Picture>> {
        None
    }
}

/// Reads the reader thread has told of.
#[derive(Default)]
struct Told {
    reads: Mutex<u64>,
    changed: Condvar,
}

impl Told {
    fn count(&self) -> u64 {
        *self.reads.lock().expect("no panic holds the count")
    }

    /// Waits until more than `seen` reads were told; whether they were.
    fn wait_past(&self, seen: u64) -> bool {
        let reads = self.reads.lock().expect("no panic holds the count");
        let (reads, _) = self
            .changed
            .wait_timeout_while(reads, READ_WAIT_MAX, |r| *r <= seen)
            .expect("no panic holds the count");
        *reads > seen
    }
}

fn media_clock() -> Result<Clock, Box<dyn std::error::Error>> {
    Ok(Clock::with_tick_resolution(
        ClockKey(0x3ed1a),
        ClockOrigin::MediaStart,
        Rate::new(Magnitude::pow10(9)),
        "media".into(),
    )?)
}

/// One layout of `lane` over `span_s` seconds about `mid_s`, in microseconds.
fn layout(lane: &mut PictureLane, source: &Tape, clock: &Clock, (mid_s, span_s): (f64, f64)) -> Result<f64, Box<dyn std::error::Error>> {
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), (mid_s - span_s / 2.0).max(0.0), span_s)?;
    let axis = TimeAxis::new(clock, window, Viewport::new(LANE_PX).ok_or("a lane length")?, NO_SPANS, IdleMode::Folded)?;
    let input = PictureLaneInput {
        clock,
        map: None,
        axis: &axis,
        orientation: Orientation::Horizontal,
        thickness: THICK_PX,
        pixels_per_point: 1.0,
        cursor: Some(Tick((mid_s * 1e9) as i64)),
    };
    let t = Instant::now();
    lane.layout(source, &input)?;
    Ok(t.elapsed().as_secs_f64() * 1e6)
}

pub fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    let payload = std::env::var("PAYLOAD").ok().map(|p| p.parse()).transpose()?.unwrap_or(1024);
    let dir = tempfile::tempdir_in(scratch)?;
    let stream = Stream {
        frames: FRAMES,
        fps: 60,
        gop: 120,
        b_frames: 2,
        faults: Faults::default(),
        seed: 1,
    };
    let t = Instant::now();
    let (store, run) = written(dir.path(), &stream, payload)?;
    let defs = defs();
    let ids = TrackIds { packets: defs.packets_id(), keys: defs.keys_id() };
    println!(
        "== picture lane over four hours at 60 fps: {FRAMES} packets of {payload} bytes, an IDR picture every 2 s, written in {:.1} s",
        t.elapsed().as_secs_f64()
    );
    println!("window       tiles  by keys  step   cold layout  read until laid out (groups)   warm layout  caller reads");
    let clock = media_clock()?;
    let whole_s = FRAMES as f64 / 60.0;
    for (name, span_s) in [("4 s", 4.0), ("600 s", 600.0), ("whole", whole_s)] {
        let index = Arc::new(TapeFrames::open(Arc::clone(&store), run, ids)?);
        let told = Arc::new(Told::default());
        let tell = Arc::clone(&told);
        index.start_reader(Some(Arc::new(move || {
            *tell.reads.lock().expect("no panic holds the count") += 1;
            tell.changed.notify_all();
        })))?;
        let source = Tape { clock: clock.key(), index: Arc::clone(&index) };
        let mut lane = PictureLane::default();
        let at = (whole_s / 2.0, span_s);
        let cold_us = layout(&mut lane, &source, &clock, at)?;
        let t = Instant::now();
        while lane.reading > 0 {
            let seen = told.count();
            if !told.wait_past(seen) {
                return Err(format!("{name}: no group read in {READ_WAIT_MAX:?}, {} tiles reading", lane.reading).into());
            }
            layout(&mut lane, &source, &clock, at)?;
        }
        let read_ms = t.elapsed().as_secs_f64() * 1e3;
        let mut warm: Vec<f64> = (0..WARM_REPS).map(|_| layout(&mut lane, &source, &clock, at)).collect::<Result<_, _>>()?;
        warm.sort_by(f64::total_cmp);
        let reads = index.group_reads();
        assert_eq!(reads.blocking, 0, "{name}: a layout read on the calling thread");
        println!(
            "{name:<10} {:>6}  {:>7}  {:>4}  {cold_us:>9.1} us  {read_ms:>16.1} ms ({:>4})   {:>8.1} us  {:>12}",
            lane.tiles.len(),
            lane.by_keys,
            lane.step,
            reads.background,
            warm[WARM_REPS / 2],
            reads.blocking,
        );
    }
    Ok(())
}
