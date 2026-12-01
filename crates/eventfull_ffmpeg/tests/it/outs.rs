//! Sinks whose output goes to the caller: the packets, pictures, frames and samples the file sinks write, the same
//! bytes, from one pump.

use std::num::{NonZeroU16, NonZeroU32};
use std::path::Path;
use std::sync::atomic::AtomicBool;

use eventfull_ffmpeg::synth::{self, Recording};
use eventfull_ffmpeg::{
    EncodeSize, EncodedPacket, EncodedStream, FfmpegError, FrameOut, ImageOptions, ImageWriter, JpegFiles, MediaSource, PacketKind,
    PacketOut, Pick, Pump, PumpOptions, RawFormat, RawFrame, RawSound, RawVideo, SampleOut, Setup, SoundEncoder, SoundEncoderOptions,
    StreamParams, VideoEncoder, VideoEncoderOptions, VideoOptions,
};
use eventfull_picture::{FrameRate, FrameShape, HwDecode, PixelFormat, Step};
use eventfull_sound::SoundShape;
use eventfull_time::Tick;
use exact_units::Millis;

/// A packet as the caller keeps it: its start, keyframe flag, pts, dts and bytes.
pub(crate) type Kept = (Tick, bool, Option<i64>, Option<i64>, Vec<u8>);

/// An encoder's stream as the caller keeps it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Packets {
    pub(crate) setup: Setup,
    pub(crate) streams: Vec<StreamParams>,
    pub(crate) packets: Vec<Kept>,
}

impl PacketOut for Packets {
    fn setup(&mut self) -> Result<Setup, FfmpegError> {
        Ok(self.setup)
    }

    fn stream(&mut self, stream: &EncodedStream<'_>) -> Result<(), FfmpegError> {
        self.streams.push(stream.params().clone());
        Ok(())
    }

    fn packet(&mut self, p: &EncodedPacket<'_>) -> Result<(), FfmpegError> {
        self.packets.push((p.start(), p.keyframe(), p.pts(), p.dts(), p.data().to_vec()));
        Ok(())
    }
}

/// Raw frames as the caller keeps them: their bytes, and each one's number and start.
#[derive(Debug, Default)]
pub(crate) struct Frames {
    pub(crate) bytes: Vec<u8>,
    pub(crate) frames: Vec<(u64, Tick)>,
}

impl FrameOut for Frames {
    fn frame(&mut self, frame: &RawFrame<'_>) -> Result<(), FfmpegError> {
        self.frames.push((frame.index(), frame.start()));
        for row in frame.rows() {
            self.bytes.extend_from_slice(row);
        }
        Ok(())
    }
}

/// Samples as the caller keeps them, silence written out, each call checked to follow the one before.
#[derive(Debug, Default)]
pub(crate) struct Samples {
    pub(crate) first: Option<u64>,
    pub(crate) next: u64,
    pub(crate) values: Vec<f32>,
    channels: usize,
}

impl Samples {
    pub(crate) fn new(channels: usize) -> Self {
        Self { channels, ..Self::default() }
    }

    fn at(&mut self, first: u64, count: u64) {
        if self.first.is_none() {
            self.first = Some(first);
            self.next = first;
        }
        assert_eq!(first, self.next, "samples follow each other");
        self.next += count;
    }
}

impl SampleOut for Samples {
    fn silence(&mut self, first: u64, count: u64) -> Result<(), FfmpegError> {
        self.at(first, count);
        let n = usize::try_from(count).expect("short") * self.channels;
        self.values.resize(self.values.len() + n, 0.0);
        Ok(())
    }

    fn samples(&mut self, first: u64, samples: &[f32]) -> Result<(), FfmpegError> {
        self.at(first, (samples.len() / self.channels) as u64);
        self.values.extend_from_slice(samples);
        Ok(())
    }
}

fn recording() -> Recording {
    Recording {
        width: synth::WIDTH,
        height: synth::HEIGHT,
        length: Millis::new(6_000),
        fps: 30,
        gop: 60,
        cuts: vec![Millis::new(2_500)],
        jump: None,
        audio: true,
        b_frames: 2,
        stamp: true,
        durations: Vec::new(),
    }
}

pub(crate) fn rate(per_second: u32) -> FrameRate {
    FrameRate {
        num: NonZeroU32::new(per_second).expect("a rate"),
        den: NonZeroU32::MIN,
    }
}

pub(crate) fn video_options() -> VideoEncoderOptions {
    VideoEncoderOptions {
        encoder: "libx264".to_owned(),
        options: vec![("preset".to_owned(), "veryfast".to_owned()), ("threads".to_owned(), "1".to_owned())],
        size: EncodeSize::Width(NonZeroU32::new(160).expect("a width")),
        step: Step::Rate(rate(2)),
        gop: None,
        restart: None,
    }
}

pub(crate) fn thumbs() -> FrameShape {
    FrameShape::Scaled {
        width: NonZeroU32::new(64).expect("a width"),
        height: NonZeroU32::new(36).expect("a height"),
        format: PixelFormat::Gray,
    }
}

pub(crate) fn stereo16k() -> SoundShape {
    SoundShape {
        rate: NonZeroU32::new(16_000).expect("a rate"),
        channels: NonZeroU16::new(2).expect("two"),
    }
}

fn flac() -> SoundEncoderOptions {
    SoundEncoderOptions {
        encoder: "flac".to_owned(),
        options: Vec::new(),
        shape: stereo16k(),
    }
}

/// The streams of the file at `path`, read back.
fn file_streams(path: &Path) -> Vec<StreamParams> {
    crate::packets::collect(MediaSource::File(path.to_owned()))
        .streams
        .into_iter()
        .map(|(_, p)| p)
        .collect()
}

/// The bytes of `packets` one after another.
fn joined(packets: &Packets) -> Vec<u8> {
    packets.packets.iter().flat_map(|p| p.4.clone()).collect()
}

#[test]
fn caller_sinks_give_what_the_file_sinks_write() {
    let dir = tempfile::tempdir().expect("scratch");
    let source = dir.path().join("recording.mp4");
    synth::write(&source, &recording()).expect("a synthetic recording");
    let cpu = VideoOptions::only(HwDecode::Software);
    let pump = Pump::open(&source, PumpOptions { video: Some(cpu), sound: true }).expect("open");
    let p = |name: &str| dir.path().join(name);

    // an elementary stream holds the packets as they are, their setup in the keyframes; MP4 rewrites both
    let mut video_file = VideoEncoder::create(&p("video.h264"), video_options()).expect("an encoder");
    let inline = Packets { setup: Setup::InKeyframes, ..Packets::default() };
    let mut video_inline = VideoEncoder::new(video_options(), inline).expect("an encoder");
    let mut mp4_file = VideoEncoder::create(&p("video.mp4"), video_options()).expect("an encoder");
    let mut video = VideoEncoder::new(video_options(), Packets::default()).expect("an encoder");
    let mut flac_file = SoundEncoder::create(&p("audio.flac"), &flac()).expect("an encoder");
    let mut flac_out = SoundEncoder::new(&flac(), Packets::default()).expect("an encoder");
    let pictures = ImageOptions { pick: Pick::Keyframes, quality: 3 };
    let mut jpeg_files = ImageWriter::create(&p("keyframes"), pictures).expect("a writer");
    let mut jpeg = ImageWriter::new(pictures, Packets::default()).expect("a writer");
    let mut raw_file = RawVideo::create(&p("thumbs.u8"), thumbs(), Step::Rate(rate(10))).expect("raw");
    let mut raw = RawVideo::new(thumbs(), Step::Rate(rate(10)), Frames::default());
    let mut sound_file = RawSound::create(&p("audio.f32"), stereo16k(), RawFormat::F32).expect("raw");
    let mut sound = RawSound::new(stereo16k(), Samples::new(2));
    pump.run(
        &mut [],
        &mut [
            &mut video_file,
            &mut video_inline,
            &mut mp4_file,
            &mut video,
            &mut flac_file,
            &mut flac_out,
            &mut jpeg_files,
            &mut jpeg,
            &mut raw_file,
            &mut raw,
            &mut sound_file,
            &mut sound,
        ],
        &AtomicBool::new(false),
    )
    .expect("one read");

    check_video(&dir.path().join("video.h264"), &dir.path().join("video.mp4"), video_inline.out(), video.out());
    let flac_bytes = joined(&flac_out.into_out());
    let file = std::fs::read(p("audio.flac")).expect("FLAC");
    assert!(!flac_bytes.is_empty() && file.ends_with(&flac_bytes), "the FLAC file ends with the caller's frames");

    let jpeg = jpeg.into_out();
    assert_eq!(jpeg.packets.len(), 3, "a picture at each keyframe");
    for (start, _, _, _, bytes) in &jpeg.packets {
        let path = JpegFiles::path_of(&p("keyframes"), *start);
        assert_eq!(&std::fs::read(&path).expect("a picture"), bytes, "{}", path.display());
    }

    let raw = raw.into_out();
    assert_eq!(std::fs::read(p("thumbs.u8")).expect("thumbnails"), raw.bytes, "the same frames");
    assert_eq!(raw.frames.len(), 60, "10 a second over 6 s");
    assert!(
        raw.frames
            .iter()
            .enumerate()
            .all(|(i, (k, t))| *k == i as u64 && t.0 == i64::try_from(i).expect("few") * 100_000_000),
        "slots in order"
    );

    let samples = sound.into_out();
    let bytes: Vec<u8> = samples.values.iter().flat_map(|v| v.to_le_bytes()).collect();
    assert_eq!(std::fs::read(p("audio.f32")).expect("samples"), bytes, "the same samples");
    assert_eq!(samples.first, Some(0), "from tick 0");
}

/// The video encoder's packets to the caller: those in the elementary stream byte for byte, the parameters those of
/// the MP4 file.
fn check_video(h264: &Path, mp4: &Path, inline: &Packets, video: &Packets) {
    assert_eq!(std::fs::read(h264).expect("H.264"), joined(inline), "the file holds the caller's packets");
    assert_eq!(video.packets.len(), 12, "2 frames a second over 6 s");
    let mp4 = file_streams(mp4);
    let mp4 = mp4
        .iter()
        .find(|s| s.kind == PacketKind::Video)
        .and_then(StreamParams::video)
        .map(|v| (v.width, v.height));
    assert_eq!(mp4, Some((160, 90)), "MP4 takes the parameters given apart");
    let starts: Vec<_> = video.packets.iter().map(|p| p.0.0).collect();
    let mut sorted = starts.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, (0..12).map(|i| i * 500_000_000).collect::<Vec<_>>(), "each packet starts at its slot");
    let ours = video.streams.first().expect("parameters");
    assert_eq!(video.streams.len(), 1, "one set of parameters");
    assert!(!ours.extradata.is_empty(), "the setup apart, in the parameters");
    assert!(inline.streams.first().is_some_and(|s| s.extradata.is_empty()), "or in the keyframes");
    assert_eq!(ours.video().map(|v| (v.width, v.height)), Some((160, 90)));
}
