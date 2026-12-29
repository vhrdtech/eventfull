//! A graphics chip that opens and does not take the stream, and the choice of the chip: on a PC with a VA-API GPU.
//!
//! No chip is known to decode lossless H.264, whose profile is High 4:4:4 Predictive. What a chip refused is remembered
//! for the process, and nextest runs each test in its own.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use eventfull_ffmpeg::synth::{self, Recording};
use eventfull_ffmpeg::{
    DecodedBy, DecodedVideo, EncodeSize, FfmpegError, FrameSink, NodeChoice, Pump, PumpOptions, Pumped, RenderNode, VideoEncoder,
    VideoEncoderOptions, VideoOptions, VideoReader, devices,
};
use eventfull_picture::{FrameShape, HwDecode, Step};
use eventfull_time::{Tick, TickSpan};
use exact_units::Millis;

const SECOND: i64 = 1_000_000_000;
const CPU: DecodedBy = DecodedBy { device: HwDecode::Software, node: None };
/// VA-API, else the CPU.
const GPU: VideoOptions = VideoOptions {
    device: HwDecode::Vaapi,
    fallback: HwDecode::Software,
    threads: eventfull_ffmpeg::DecodeThreads::ONE,
    node: NodeChoice::Any,
};

/// Whether this PC has a chip that decodes.
fn has_gpu() -> bool {
    devices().contains(&HwDecode::Vaapi)
}

/// Two seconds at 30 fps, a keyframe a second, each frame stamped with its index.
fn stamped(dir: &Path) -> PathBuf {
    let path = dir.join("recording.mp4");
    let recording = Recording {
        width: synth::WIDTH,
        height: synth::HEIGHT,
        length: Millis::new(2_000),
        fps: 30,
        gop: 30,
        cuts: Vec::new(),
        jump: None,
        audio: false,
        b_frames: 2,
        stamp: true,
        durations: Vec::new(),
    };
    synth::write(&path, &recording).expect("a synthetic recording");
    path
}

/// The same without loss.
fn lossless(dir: &Path) -> PathBuf {
    let path = dir.join("lossless.mp4");
    let option = |name: &str, value: &str| (name.to_owned(), value.to_owned());
    let options = VideoEncoderOptions {
        encoder: "libx264".to_owned(),
        options: vec![option("qp", "0"), option("preset", "ultrafast")],
        size: EncodeSize::Source,
        step: Step::Every,
        gop: None,
        restart: None,
    };
    let mut encoder = VideoEncoder::create(&path, options).expect("an encoder");
    let video = Some(VideoOptions::default());
    let pump = Pump::open(&stamped(dir), PumpOptions { video, sound: false }).expect("open");
    pump.run(&mut [], &mut [&mut encoder], &AtomicBool::new(false)).expect("encode");
    path
}

/// The indices of all frames of the reader.
fn indices(reader: &mut VideoReader) -> Vec<u32> {
    let all = TickSpan::new(Tick(0), Tick(2 * SECOND)).expect("ordered");
    let mut frames = reader.frames(all, FrameShape::Planes, Step::Every).expect("seek");
    let mut got = Vec::new();
    while let Some(frame) = frames.next_frame().expect("read") {
        let luma = frame.plane(0).expect("a luma plane");
        got.push(synth::stamp(luma.data, luma.stride));
    }
    got
}

#[test]
fn a_reader_tells_the_chip_that_decodes() {
    if !has_gpu() {
        eprintln!("skipped: no VA-API device on this PC");
        return;
    }
    let dir = tempfile::tempdir().expect("scratch");
    let mut reader = VideoReader::open(&stamped(dir.path()), GPU).expect("open");
    let watch = reader.decode_watch();
    assert_eq!(watch.get(), None, "nothing is decoded yet");
    assert_eq!(indices(&mut reader), (0..60).collect::<Vec<_>>());
    let by = watch.get().expect("frames came");
    assert_eq!((by.device, reader.decoded_by()), (HwDecode::Vaapi, Some(by)));

    let node = by.node.expect("a chip of the system's list");
    let missing = RenderNode::from_path(Path::new("/dev/dri/renderD65535")).expect("a node");
    for (choice, wanted) in [
        (NodeChoice::Only(node), by),
        (NodeChoice::Only(missing), CPU),
        (NodeChoice::First(missing), by),
    ] {
        let mut reader = VideoReader::open(&stamped(dir.path()), GPU.with_node(choice)).expect("open");
        assert_eq!(indices(&mut reader).len(), 60);
        assert_eq!(reader.decoded_by(), Some(wanted), "{choice:?}");
    }
}

#[test]
fn a_stream_no_chip_takes_is_decoded_on_the_cpu_from_its_first_frame() {
    if !has_gpu() {
        eprintln!("skipped: no VA-API device on this PC");
        return;
    }
    let dir = tempfile::tempdir().expect("scratch");
    let path = lossless(dir.path());
    for (opened, falls_back) in [(HwDecode::Vaapi, true), (HwDecode::Software, false)] {
        let mut reader = VideoReader::open(&path, GPU).expect("open");
        assert_eq!(reader.info().decode, opened, "a chip that refused is not asked again");
        assert_eq!(indices(&mut reader), (0..60).collect::<Vec<_>>());
        assert_eq!((reader.decoded_by(), reader.info().decode), (Some(CPU), HwDecode::Software));
        assert_eq!(reader.take_fallback().is_some(), falls_back);
    }
    // without a fallback FFmpeg's own decoder on the CPU goes on, and is told for what it is
    let mut reader = VideoReader::open(&path, VideoOptions::only(HwDecode::Vaapi).with_node(named())).expect("open");
    assert_eq!(indices(&mut reader), (0..60).collect::<Vec<_>>());
    assert_eq!(reader.decoded_by(), Some(CPU));
}

/// The first chip of this PC, named: it is asked whatever it refused before.
fn named() -> NodeChoice {
    let nodes = std::fs::read_dir("/dev/dri").expect("a GPU");
    let mut nodes: Vec<RenderNode> = nodes.flatten().filter_map(|entry| RenderNode::from_path(&entry.path())).collect();
    nodes.sort_unstable();
    NodeChoice::Only(*nodes.first().expect("a GPU"))
}

/// Counts frames.
#[derive(Default)]
struct Count(Vec<Tick>);

impl FrameSink for Count {
    fn video(&mut self, frame: &DecodedVideo<'_>) -> Result<(), FfmpegError> {
        self.0.push(frame.start());
        Ok(())
    }

    fn finish(&mut self, _pumped: &Pumped) -> Result<(), FfmpegError> {
        Ok(())
    }
}

#[test]
fn a_pump_decodes_a_stream_no_chip_takes_on_the_cpu() {
    if !has_gpu() {
        eprintln!("skipped: no VA-API device on this PC");
        return;
    }
    let dir = tempfile::tempdir().expect("scratch");
    let pump = |path: &Path| {
        let mut count = Count::default();
        let pump = Pump::open(path, PumpOptions { video: Some(GPU), sound: false }).expect("open");
        let pumped = pump.run(&mut [], &mut [&mut count], &AtomicBool::new(false)).expect("pump");
        assert_eq!(count.0.len(), 60, "each frame once");
        assert!(count.0.is_sorted(), "in order");
        pumped
    };
    let refused = pump(&lossless(dir.path()));
    let moved = refused.fallback.map(|f| (f.from, f.to));
    assert_eq!(moved, Some((HwDecode::Vaapi, HwDecode::Software)));
    assert_eq!((refused.decoded_on, refused.node), (Some(HwDecode::Software), None));
    let taken = pump(&stamped(dir.path()));
    assert_eq!((taken.decoded_on, taken.fallback), (Some(HwDecode::Vaapi), None));
    assert!(taken.node.is_some());
}
