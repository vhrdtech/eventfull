//! Generated sources: frames carrying their ordinal, and sound whose every sample carries its own tick.

use std::num::{NonZeroU16, NonZeroU32};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

use eventfull_picture::{
    FixedRate, FrameRate, FrameShape, HwDecode, Picture, PixelFormat, Plane, Step, VideoFrame, VideoInfo, VideoRead, YuvColour,
};
use eventfull_sound::{AudioInfo, SoundRead, SoundShape, SoundStream};
use eventfull_time::{Period, Ratio64, SeriesTiming, Tick, TickSpan, Ticks};

pub const GOP: u64 = 30;
pub const RATE: u32 = 48_000;
/// A sample's value is its tick in microseconds over this: exact in an f32 for 16 s.
pub const MICROS_SCALE: f32 = 16_777_216.0;

#[derive(Debug)]
pub struct Refused;

impl core::fmt::Display for Refused {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("refused")
    }
}

impl std::error::Error for Refused {}

/// The index of `len` frames at 30 fps, a keyframe every 30.
pub fn index(len: u64) -> FixedRate {
    index_at(len, 30, GOP)
}

/// The index of `len` frames at `fps`, a keyframe every `gop`.
pub fn index_at(len: u64, fps: u32, gop: u64) -> FixedRate {
    let period = Period::new(Ratio64::new(1_000_000_000, u64::from(fps)).expect("a fraction"));
    FixedRate {
        timing: SeriesTiming { start: Tick(0), period },
        len,
        keyframe_every: gop,
    }
}

/// What a generated source did, for the tests to read.
#[derive(Debug, Clone, Default)]
pub struct Log {
    /// Ordinals of the frames handed out, full size.
    pub decoded: Arc<Mutex<Vec<u64>>>,
    /// Ordinals of the thumbnails handed out.
    pub thumbs: Arc<Mutex<Vec<u64>>>,
    /// Sources dropped.
    pub dropped: Arc<Mutex<u32>>,
    /// Each read of several frames or of a keyframe alone: whether alone, and the ordinals read.
    pub reads: Arc<Mutex<Vec<Read>>>,
    /// Where set, the next such read says it arrived on the first and waits for the second.
    pub gate: Arc<Mutex<Option<Gate>>>,
}

/// One read of the fake video: whether a keyframe alone, and the ordinals read.
pub type Read = (bool, Vec<u64>);
/// A read held until the test lets it go: it says it arrived, then waits.
pub type Gate = (Sender<()>, Receiver<()>);

/// A video of `index`'s frames, frame `i` a 4x1 gray picture holding `i` little-endian.
pub struct Video {
    pub index: FixedRate,
    pub info: VideoInfo,
    pub log: Log,
    pub alive: Arc<AtomicBool>,
}

impl Video {
    pub fn new(len: u64, log: &Log) -> Self {
        Self::at(index(len), 30, log)
    }

    /// A video of `index`'s frames at `fps`.
    pub fn at(index: FixedRate, fps: u32, log: &Log) -> Self {
        let rate = FrameRate {
            num: NonZeroU32::new(fps).expect("not 0"),
            den: NonZeroU32::new(1).expect("not 0"),
        };
        let length = Ticks(i64::try_from(index.len).expect("small") * 1_000_000_000 / i64::from(fps));
        let info = VideoInfo {
            width: 640,
            height: 360,
            frame_rate: Some(rate),
            length: Some(length),
            decode: HwDecode::Software,
        };
        Self {
            index,
            info,
            log: log.clone(),
            alive: Arc::new(AtomicBool::new(true)),
        }
    }

    fn picture(ordinal: u64, shape: FrameShape) -> Picture {
        match shape {
            FrameShape::Planes => {
                let bytes = u32::try_from(ordinal).expect("small").to_le_bytes().to_vec();
                Picture::new(4, 1, PixelFormat::Gray, YuvColour::default(), vec![Plane { data: bytes, stride: 4 }]).expect("valid")
            }
            FrameShape::Scaled { width, height, .. } => {
                let (w, h) = (width.get(), height.get());
                let fill = (ordinal & 0xff) as u8;
                let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
                let planes = vec![
                    Plane { data: vec![fill; (w * h) as usize], stride: w },
                    Plane { data: vec![128; (cw * ch) as usize], stride: cw },
                    Plane { data: vec![128; (cw * ch) as usize], stride: cw },
                ];
                Picture::new(w, h, PixelFormat::I420, YuvColour::default(), planes).expect("valid")
            }
        }
    }
}

/// The ordinal a full-size picture of [Video] holds.
pub fn ordinal_of(p: &Picture) -> u64 {
    let b = &p.planes()[0].data;
    u64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

impl Drop for Video {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
        *self.log.dropped.lock().expect("not poisoned") += 1;
    }
}

impl Video {
    /// Waits at the gate, where one is set, once.
    fn wait_at_gate(&self) {
        let gate = self.log.gate.lock().expect("not poisoned").take();
        if let Some((arrived, open)) = gate {
            arrived.send(()).expect("the test waits");
            open.recv().expect("the test opens the gate");
        }
    }

    /// Logs a read of `got`, alone or not.
    fn log_read(&self, alone: bool, got: &[Option<VideoFrame>]) {
        let ordinals = got.iter().flatten().filter_map(|f| self.index.ordinal_at(f.start)).collect();
        self.log.reads.lock().expect("not poisoned").push((alone, ordinals));
    }
}

impl VideoRead for Video {
    type Error = Refused;
    type Frames<'r> = std::vec::IntoIter<Result<VideoFrame, Refused>>;

    fn info(&self) -> &VideoInfo {
        &self.info
    }

    fn frames(&mut self, span: TickSpan, shape: FrameShape, step: Step) -> Result<Self::Frames<'_>, Refused> {
        if step != Step::Every {
            return Err(Refused);
        }
        let Some(first) = self.index.ordinal_at(span.start()) else {
            return Ok(Vec::new().into_iter());
        };
        let mut out = Vec::new();
        let mut o = first;
        while let Some(f) = self.index.frame(o) {
            if o > first && (span.is_instant() || f.span.start() >= span.end()) {
                break;
            }
            if o == first && f.span.end() <= span.start() {
                break;
            }
            let log = if shape == FrameShape::Planes {
                &self.log.decoded
            } else {
                &self.log.thumbs
            };
            log.lock().expect("not poisoned").push(o);
            out.push(Ok(VideoFrame {
                start: f.span.start(),
                at: span.start().max(f.span.start()),
                keyframe: f.keyframe,
                picture: Arc::new(Self::picture(o, shape)),
            }));
            o += 1;
        }
        Ok(out.into_iter())
    }

    fn keyframe_at(&mut self, t: Tick, shape: FrameShape) -> Result<Option<VideoFrame>, Refused> {
        self.wait_at_gate();
        let got = self.frame_at(t, shape)?;
        self.log_read(true, core::slice::from_ref(&got));
        Ok(got)
    }

    fn frames_at(&mut self, ticks: &[Tick], shape: FrameShape) -> Result<Vec<Option<VideoFrame>>, Refused> {
        self.wait_at_gate();
        let got = ticks.iter().map(|t| self.frame_at(*t, shape)).collect::<Result<Vec<_>, _>>()?;
        self.log_read(false, &got);
        Ok(got)
    }
}

/// Mono sound at 48 kHz whose sample at tick `t` is `t` in microseconds over [MICROS_SCALE].
pub struct Sound {
    pub info: AudioInfo,
    pub log: Log,
    /// Gives any rate and channels, every channel the same, as a source that resamples does; else its own only.
    pub any_shape: bool,
}

impl Sound {
    pub fn new(length: Ticks, log: &Log) -> Self {
        let info = AudioInfo {
            rate: NonZeroU32::new(RATE).expect("not 0"),
            channels: NonZeroU16::new(1).expect("not 0"),
            length: Some(length),
        };
        Self { info, log: log.clone(), any_shape: false }
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        *self.log.dropped.lock().expect("not poisoned") += 1;
    }
}

pub struct Stream {
    span: TickSpan,
    shape: SoundShape,
    next: i64,
}

impl SoundStream for Stream {
    type Error = Refused;

    fn shape(&self) -> SoundShape {
        self.shape
    }

    fn start(&self) -> Tick {
        self.span.start()
    }

    fn read(&mut self, out: &mut [f32]) -> Result<usize, Refused> {
        let mut n = 0;
        let channels = usize::from(self.shape.channels.get());
        for frame in out.chunks_exact_mut(channels) {
            let t = self.shape.tick_of(self.span.start(), self.next).ok_or(Refused)?;
            if t >= self.span.end() {
                break;
            }
            frame.fill(tick_value(t));
            self.next += 1;
            n += channels;
        }
        Ok(n)
    }
}

/// The value of the sample at `t`.
pub fn tick_value(t: Tick) -> f32 {
    (t.0 / 1000) as f32 / MICROS_SCALE
}

/// The tick a sample's value holds, to the microsecond.
pub fn value_tick(v: f32) -> Tick {
    Tick((f64::from(v) * f64::from(MICROS_SCALE)).round() as i64 * 1000)
}

impl SoundRead for Sound {
    type Error = Refused;
    type Stream<'r> = Stream;

    fn info(&self) -> &AudioInfo {
        &self.info
    }

    fn sound(&mut self, span: TickSpan, shape: SoundShape) -> Result<Stream, Refused> {
        if shape != self.info.shape() && !self.any_shape {
            return Err(Refused);
        }
        Ok(Stream { span, shape, next: 0 })
    }
}
