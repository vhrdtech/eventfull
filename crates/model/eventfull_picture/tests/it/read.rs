//! The reading contract: a video read by span, every frame or at a rate, implemented over generated frames.

use std::num::NonZeroU32;
use std::sync::Arc;

use eventfull_picture::{
    FixedRate, FrameRate, FrameShape, HwDecode, Picture, PixelFormat, Plane, Step, TICKS_PER_SECOND, VideoFrame, VideoInfo, VideoRead,
    YuvColour,
};
use eventfull_time::{Period, Ratio64, SeriesTiming, Tick, TickSpan, Ticks};

/// Why the generated video refused a read.
#[derive(Debug)]
struct Refused;

impl core::fmt::Display for Refused {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("only the source's planes")
    }
}

impl std::error::Error for Refused {}

/// 25 gray frames a second, frame `i` filled with `i`, a keyframe every 5.
struct Generated {
    index: FixedRate,
    info: VideoInfo,
    pictures: Vec<Arc<Picture>>,
}

impl Generated {
    fn new(len: u64) -> Self {
        let period = Period::new(Ratio64::new(40_000_000, 1).expect("a fraction"));
        let pictures = (0..len)
            .map(|i| {
                let fill = u8::try_from(i).expect("small");
                let plane = Plane { data: vec![fill; 4], stride: 2 };
                Arc::new(Picture::new(2, 2, PixelFormat::Gray, YuvColour::default(), vec![plane]).expect("valid"))
            })
            .collect();
        let rate = FrameRate {
            num: NonZeroU32::new(25).expect("not 0"),
            den: NonZeroU32::new(1).expect("not 0"),
        };
        Self {
            index: FixedRate {
                timing: SeriesTiming { start: Tick(0), period },
                len,
                keyframe_every: 5,
            },
            info: VideoInfo {
                width: 2,
                height: 2,
                frame_rate: Some(rate),
                length: Some(Ticks(40_000_000 * i64::try_from(len).expect("small"))),
                decode: HwDecode::Software,
            },
            pictures,
        }
    }

    fn at(&self, t: Tick) -> Option<VideoFrame> {
        let f = self.index.frame(self.index.ordinal_at(t)?)?;
        let shown = f.span.start() <= t && t < f.span.end();
        let picture = self.pictures.get(usize::try_from(f.ordinal).ok()?)?;
        shown.then(|| VideoFrame {
            start: f.span.start(),
            at: t.max(f.span.start()),
            keyframe: f.keyframe,
            picture: Arc::clone(picture),
        })
    }
}

impl VideoRead for Generated {
    type Error = Refused;
    type Frames<'r> = std::vec::IntoIter<Result<VideoFrame, Refused>>;

    fn info(&self) -> &VideoInfo {
        &self.info
    }

    fn frames(&mut self, span: TickSpan, shape: FrameShape, step: Step) -> Result<Self::Frames<'_>, Refused> {
        if shape != FrameShape::Planes {
            return Err(Refused);
        }
        let mut out = Vec::new();
        match step {
            Step::Every => {
                let mut t = span.start();
                while let Some(f) = self.at(t) {
                    let next = Tick(f.start.0 + 40_000_000);
                    out.push(Ok(f));
                    if span.is_instant() || next >= span.end() {
                        break;
                    }
                    t = next;
                }
            }
            Step::Rate(rate) => {
                for i in 0.. {
                    let Some(t) = rate.slot(span.start(), i) else { break };
                    if i > 0 && t >= span.end() {
                        break;
                    }
                    out.extend(self.at(t).map(Ok));
                    if span.is_instant() {
                        break;
                    }
                }
            }
        }
        Ok(out.into_iter())
    }
}

fn fill(f: &VideoFrame) -> u8 {
    f.picture.planes()[0].data[0]
}

#[test]
fn every_frame_of_a_span_starts_with_the_one_on_screen_at_its_start() {
    let mut v = Generated::new(50);
    let span = TickSpan::new(Tick(100_000_000), Tick(200_000_000)).expect("ordered");
    let frames: Vec<VideoFrame> = v.frames(span, FrameShape::Planes, Step::Every).expect("read").map(|f| f.expect("frame")).collect();
    let fills: Vec<u8> = frames.iter().map(fill).collect();
    assert_eq!(fills, [2, 3, 4], "frame 2 is on screen at 100 ms, 3 and 4 start inside");
    assert_eq!(frames[0].at, Tick(100_000_000), "read for the span's start");
    assert_eq!(frames[1].at, frames[1].start);
    assert!(!frames[0].keyframe, "frame 2 is no keyframe");
    assert!(frames.iter().all(|f| f.keyframe == fill(f).is_multiple_of(5)), "a keyframe every 5");
}

#[test]
fn a_rate_repeats_or_skips_frames_by_its_slots() {
    let mut v = Generated::new(50);
    let span = TickSpan::new(Tick(0), Tick(TICKS_PER_SECOND / 5)).expect("ordered");
    let fifty = FrameRate {
        num: NonZeroU32::new(50).expect("not 0"),
        den: NonZeroU32::new(1).expect("not 0"),
    };
    let fast: Vec<u8> = v
        .frames(span, FrameShape::Planes, Step::Rate(fifty))
        .expect("read")
        .map(|f| fill(&f.expect("frame")))
        .collect();
    assert_eq!(fast, [0, 0, 1, 1, 2, 2, 3, 3, 4, 4], "50 slots a second over 25 frames a second");
    let ten = FrameRate {
        num: NonZeroU32::new(10).expect("not 0"),
        den: NonZeroU32::new(1).expect("not 0"),
    };
    let slow: Vec<u8> = v
        .frames(span, FrameShape::Planes, Step::Rate(ten))
        .expect("read")
        .map(|f| fill(&f.expect("frame")))
        .collect();
    assert_eq!(slow, [0, 2], "10 slots a second");
}

#[test]
fn frame_at_is_the_frame_exact_seek() {
    let mut v = Generated::new(50);
    let f = v.frame_at(Tick(1_999_999_999), FrameShape::Planes).expect("read").expect("on screen");
    assert_eq!((fill(&f), f.start), (49, Tick(1_960_000_000)), "the last frame's last tick");
    assert_eq!(v.frame_at(Tick(2_000_000_000), FrameShape::Planes).expect("read"), None, "past the last frame");
    assert_eq!(v.frame_at(Tick(-1), FrameShape::Planes).expect("read"), None, "before the first");
    let a = v.frame_at(Tick(10), FrameShape::Planes).expect("read").expect("on screen");
    let b = v.frame_at(Tick(20), FrameShape::Planes).expect("read").expect("on screen");
    assert!(Arc::ptr_eq(&a.picture, &b.picture), "the same picture is the same Arc");
    let scaled = FrameShape::Scaled {
        width: NonZeroU32::MIN,
        height: NonZeroU32::MIN,
        format: PixelFormat::Rgba,
    };
    assert!(v.frame_at(Tick(0), scaled).is_err(), "a source may refuse a shape");
}

#[test]
fn a_rate_slot_is_exact_and_rounded_down() {
    let ntsc = FrameRate {
        num: NonZeroU32::new(60_000).expect("not 0"),
        den: NonZeroU32::new(1_001).expect("not 0"),
    };
    assert_eq!(ntsc.slot(Tick(0), 1), Some(Tick(16_683_333)));
    assert_eq!(ntsc.slot(Tick(5), 60_000), Some(Tick(1_001_000_000_005)), "60000 slots are 1001 s exactly");
    assert_eq!(ntsc.slot(Tick(i64::MAX), 1), None, "past the clock's ticks");
}
