//! Generated video as a host would hand it (TL-38): [SampleVideo] answers [FrameSource] with `eventfull_datagen`'s
//! frames at a fixed rate, made on the asking thread at the size asked.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use eventfull_datagen::video::frame;
use eventfull_picture::{FixedRate, FrameRef, Picture, PictureError, PixelFormat, Plane, YuvColour};
use eventfull_time::{Clock, ClockKey, Period, SampleRate, SeriesTiming, Tick};
use eventfull_view::frames::{FrameSource, PictureSize};

/// Pictures a [SampleVideo] keeps, so the same frame at the same size is the same `Arc`.
pub const PICTURES_KEPT_MAX: usize = 256;
/// Keyframes every this many frames.
pub const KEYFRAME_EVERY: u64 = 30;

/// Pictures kept by frame and size, oldest first.
type Kept = VecDeque<((u64, PictureSize), Arc<Picture>)>;

/// A video of `eventfull_datagen::video` frames at a fixed rate.
#[derive(Debug)]
pub struct SampleVideo {
    clock: ClockKey,
    index: FixedRate,
    size: [u32; 2],
    kept: Mutex<Kept>,
}

impl SampleVideo {
    /// `len` frames of `size` pixels at `rate` frames a second on `clock` from `start`; none where the rate has no exact
    /// period on the clock.
    pub fn new(clock: &Clock, start: Tick, rate: SampleRate, len: u64, size: [u32; 2]) -> Option<Self> {
        let period = Period::of_rate(clock, rate)?;
        let index = FixedRate {
            timing: SeriesTiming { start, period },
            len,
            keyframe_every: KEYFRAME_EVERY,
        };
        Some(Self {
            clock: clock.key(),
            index,
            size,
            kept: Mutex::new(VecDeque::new()),
        })
    }

    fn make(&self, ordinal: u64, size: PictureSize) -> Result<Picture, PictureError> {
        let [w, h] = self.size;
        let (w, h) = match size {
            PictureSize::Full => (w, h),
            PictureSize::Thumb { height_px } => {
                let height = height_px.clamp(1, h);
                (((u64::from(w) * u64::from(height)).div_ceil(u64::from(h.max(1))) as u32).max(1), height)
            }
        };
        let f = frame(ordinal, w, h);
        let cw = w.div_ceil(2);
        let planes = vec![
            Plane { data: f.y, stride: w },
            Plane { data: f.u, stride: cw },
            Plane { data: f.v, stride: cw },
        ];
        Picture::new(w, h, PixelFormat::I420, YuvColour::default(), planes)
    }
}

impl FrameSource for SampleVideo {
    fn clock(&self) -> ClockKey {
        self.clock
    }

    fn len(&self) -> u64 {
        self.index.len
    }

    fn frame(&self, ordinal: u64) -> Option<FrameRef> {
        self.index.frame(ordinal)
    }

    fn ordinal_at(&self, t: Tick) -> Option<u64> {
        self.index.ordinal_at(t)
    }

    fn size(&self) -> [u32; 2] {
        self.size
    }

    fn picture(&self, ordinal: u64, size: PictureSize) -> Option<Arc<Picture>> {
        if ordinal >= self.index.len {
            return None;
        }
        // spirit-level: allow(lock-unwrap) a poisoned lock panics, as the assertion policy says
        let mut kept = self.kept.lock().expect("not poisoned: making a picture does not panic");
        if let Some((_, p)) = kept.iter().find(|(k, _)| *k == (ordinal, size)) {
            return Some(Arc::clone(p));
        }
        let p = Arc::new(self.make(ordinal, size).ok()?);
        if kept.len() >= PICTURES_KEPT_MAX {
            kept.pop_front();
        }
        kept.push_back(((ordinal, size), Arc::clone(&p)));
        Some(p)
    }
}
