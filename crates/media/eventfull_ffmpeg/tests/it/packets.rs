//! Whole packets out of a pump: timestamps, frame types and each stream's parameters, the same from a file, a pipe
//! and a byte stream fed segments, and a change of the parameters reported where the stream changes.

use std::io::Write;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use eventfull_ffmpeg::synth::{self, Recording, WriteOptions};
use eventfull_ffmpeg::{
    FfmpegError, FrameType, MediaParams, MediaSource, PacketKind, PacketSink, Pump, PumpOptions, SourcePacket, StreamParams,
};
use eventfull_time::Tick;
use exact_units::Millis;

/// A packet as a sink saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Seen {
    pub(crate) stream: usize,
    pub(crate) kind: PacketKind,
    pub(crate) pts: Option<i64>,
    pub(crate) dts: Option<i64>,
    pub(crate) duration: i64,
    pub(crate) start: Option<Tick>,
    pub(crate) frame_type: FrameType,
    pub(crate) keyframe: bool,
    pub(crate) data: Vec<u8>,
    pub(crate) side_data: Vec<(u32, Vec<u8>)>,
}

/// Every packet and every report of a stream's parameters, with the number of packets seen before the report.
#[derive(Debug, Default)]
pub(crate) struct Collect {
    pub(crate) packets: Vec<Seen>,
    pub(crate) streams: Vec<(usize, StreamParams)>,
}

impl PacketSink for Collect {
    fn stream(&mut self, params: &StreamParams) -> Result<(), FfmpegError> {
        self.streams.push((self.packets.len(), params.clone()));
        Ok(())
    }

    fn packet(&mut self, p: &SourcePacket<'_>) -> Result<(), FfmpegError> {
        assert_eq!(p.params().index, p.stream(), "a packet carries its own stream's parameters");
        self.packets.push(Seen {
            stream: p.stream(),
            kind: p.kind(),
            pts: p.pts(),
            dts: p.dts(),
            duration: p.duration(),
            start: p.start(),
            frame_type: p.frame_type(),
            keyframe: p.keyframe(),
            data: p.data().to_vec(),
            side_data: p.side_data().map(|(k, d)| (k, d.to_vec())).collect(),
        });
        Ok(())
    }

    fn finish(&mut self) -> Result<(), FfmpegError> {
        Ok(())
    }
}

pub(crate) fn recording() -> Recording {
    Recording {
        width: synth::WIDTH,
        height: synth::HEIGHT,
        length: Millis::new(4_000),
        fps: 30,
        gop: 30,
        cuts: vec![Millis::new(1_500)],
        jump: None,
        audio: true,
        b_frames: 2,
        stamp: true,
        durations: Vec::new(),
    }
}

fn write(dir: &Path, name: &str, rec: &Recording, options: WriteOptions) -> PathBuf {
    let path = dir.join(name);
    synth::write_with(&path, rec, options).expect("a synthetic recording");
    path
}

/// The packets of `source`, read whole, nothing decoded.
pub(crate) fn collect(source: MediaSource) -> Collect {
    let pump = Pump::open_source(source, PumpOptions::default()).expect("open");
    let mut collect = Collect::default();
    pump.run(&mut [&mut collect], &mut [], &AtomicBool::new(false)).expect("read");
    collect
}

/// `bytes` fed to a pump in segments of `size` bytes, from a thread of their own.
fn segments(bytes: Vec<u8>, size: usize) -> MediaSource {
    let (source, feed) = MediaSource::segments(NonZeroUsize::new(2).expect("two"));
    std::thread::spawn(move || {
        for segment in bytes.chunks(size) {
            feed.push(segment.to_vec()).expect("the pump reads");
        }
    });
    source
}

/// `bytes` written into a pipe from a thread of their own.
fn pipe(bytes: Vec<u8>) -> MediaSource {
    let (reader, mut writer) = std::io::pipe().expect("a pipe");
    std::thread::spawn(move || writer.write_all(&bytes).expect("the pump reads"));
    MediaSource::Stream(Box::new(reader))
}

#[test]
fn packets_come_whole_from_a_file_a_pipe_and_segments() {
    let dir = tempfile::tempdir().expect("scratch");
    let rec = recording();
    let path = write(dir.path(), "recording.ts", &rec, WriteOptions::default());
    let file = collect(MediaSource::File(path.clone()));
    let bytes = std::fs::read(&path).expect("the recording");
    check_packets(&file);
    check_streams(&file);
    let piped = collect(pipe(bytes.clone()));
    assert_eq!(piped.packets, file.packets, "a pipe gives the file's packets");
    assert_eq!(piped.streams, file.streams, "and its streams");
    for size in [188 * 7, 64 * 1024, 1_000_003] {
        let fed = collect(segments(bytes.clone(), size));
        assert_eq!(fed.packets, file.packets, "segments of {size} bytes give the file's packets");
        assert_eq!(fed.streams, file.streams, "and its streams");
    }
}

/// The synthetic recording's packets in MPEG-TS: timestamps, lengths and frame types.
fn check_packets(file: &Collect) {
    let video: Vec<&Seen> = file.packets.iter().filter(|p| p.kind == PacketKind::Video).collect();
    assert_eq!(video.len(), 120, "30 frames a second over 4 s");
    assert!(video.iter().all(|p| p.dts.is_some() && p.pts.is_some() && p.duration > 0), "timestamps and lengths");
    assert!(video.iter().any(|p| p.dts != p.pts), "B-frames decode before they show");
    // tick 0 is the sound's start, AAC's priming before the first frame
    let idr: Vec<_> = video
        .iter()
        .filter(|p| p.frame_type == FrameType::Idr)
        .map(|p| p.start.expect("a start").0)
        .collect();
    let first = *idr.first().expect("an IDR picture");
    assert!((0..100_000_000).contains(&first), "the first frame is an IDR picture: {first}");
    let steps: Vec<_> = idr.windows(2).filter_map(|w| Some(w.get(1)? - w.first()?)).collect();
    assert_eq!(steps, [1_000_000_000; 3], "an IDR picture every 30 frames");
    assert!(
        video.iter().all(|p| (p.frame_type == FrameType::Idr) == p.keyframe),
        "each keyframe of x264 is an IDR"
    );
    for kind in [FrameType::P, FrameType::B] {
        assert!(video.iter().any(|p| p.frame_type == kind), "{kind:?} pictures");
    }
    let sound = file.packets.iter().filter(|p| p.kind == PacketKind::Sound);
    assert!(sound.clone().count() > 180, "the tone in AAC frames");
    assert!(sound.into_iter().all(|p| p.frame_type == FrameType::Sound));
}

/// The synthetic recording's streams in MPEG-TS, each reported once.
fn check_streams(file: &Collect) {
    let reported: Vec<_> = file.streams.iter().map(|(before, p)| (*before, p.kind)).collect();
    assert_eq!(reported.len(), 2, "each stream reported once: {reported:?}");
    let params = |kind| file.streams.iter().map(|(_, p)| p).find(|p| p.kind == kind).expect("reported");
    let v = params(PacketKind::Video);
    assert_eq!(v.codec, "h264");
    let MediaParams::Video(pictures) = &v.media else {
        panic!("a video stream: {v:?}")
    };
    assert_eq!((pictures.width, pictures.height, pictures.format.as_deref()), (320, 180, Some("yuv420p")));
    assert_eq!(pictures.frame_rate.map(|r| (r.num, r.den)), Some((30, 1)));
    let a = params(PacketKind::Sound);
    let sound = a.sound().expect("a sound stream");
    assert_eq!((a.codec.as_str(), sound.rate, sound.channels), ("aac", 48_000, 2));
    assert!(a.extradata.is_empty(), "AAC in MPEG-TS carries its setup in each packet's ADTS header");
}

#[test]
fn packets_of_an_mp4_file_tell_their_frames() {
    let dir = tempfile::tempdir().expect("scratch");
    // open GOP: x264 marks the later keyframes of this file as recovery points, I-pictures that are not IDR
    let options = WriteOptions { closed_gop: false, ..WriteOptions::default() };
    let path = write(dir.path(), "recording.mp4", &recording(), options);
    let got = collect(MediaSource::File(path));
    let video: Vec<_> = got.packets.iter().filter(|p| p.kind == PacketKind::Video).collect();
    let keys: Vec<_> = video.iter().filter(|p| p.keyframe).map(|p| p.frame_type).collect();
    assert_eq!(keys.len(), 4, "a keyframe every 30 frames");
    assert_eq!(
        keys.first(),
        Some(&FrameType::Idr),
        "the first is an IDR picture, read in units with length prefixes"
    );
    assert!(keys.iter().all(|t| matches!(t, FrameType::Idr | FrameType::I)), "{keys:?}");
    assert!(video.iter().any(|p| p.frame_type == FrameType::B));
    let v = got.streams.iter().map(|(_, p)| p).find(|p| p.kind == PacketKind::Video).expect("video");
    assert_eq!(v.extradata.first(), Some(&1), "the avcC record");
    let a = got.streams.iter().map(|(_, p)| p).find(|p| p.kind == PacketKind::Sound).expect("sound");
    assert!(!a.extradata.is_empty(), "AAC's AudioSpecificConfig");
}

#[test]
fn closed_gop_keeps_an_idr_at_every_keyframe_of_an_mp4_file() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = write(dir.path(), "recording.mp4", &recording(), WriteOptions::default());
    let got = collect(MediaSource::File(path));
    let video: Vec<_> = got.packets.iter().filter(|p| p.kind == PacketKind::Video).collect();
    let keys: Vec<_> = video.iter().filter(|p| p.keyframe).map(|p| p.frame_type).collect();
    assert_eq!(keys.len(), 4, "a keyframe every 30 frames");
    assert!(keys.iter().all(|t| *t == FrameType::Idr), "closed GOP: every keyframe an IDR picture: {keys:?}");
}

#[test]
fn a_change_of_the_picture_size_is_reported() {
    let dir = tempfile::tempdir().expect("scratch");
    let small = recording();
    let large = Recording { width: 640, height: 360, ..recording() };
    let first = write(dir.path(), "a.ts", &small, WriteOptions::default());
    let second = write(dir.path(), "b.ts", &large, WriteOptions { start: Millis::new(4_000), ..WriteOptions::default() });
    let mut bytes = std::fs::read(first).expect("the first part");
    bytes.extend(std::fs::read(second).expect("the second part"));
    let got = collect(segments(bytes, 188 * 512));

    let video: Vec<_> = got.streams.iter().filter(|(_, p)| p.kind == PacketKind::Video).collect();
    let sizes: Vec<_> = video.iter().map(|(_, p)| p.video().map(|v| (v.width, v.height))).collect();
    assert_eq!(sizes, [Some((320, 180)), Some((640, 360))], "the new size reported once");
    let (before, _) = video.get(1).expect("a change");
    let next = got.packets.get(*before).expect("a packet after the change");
    assert_eq!(next.kind, PacketKind::Video);
    assert_eq!(next.frame_type, FrameType::Idr, "the second part starts at its IDR picture");
    let last = got
        .packets
        .get(..*before)
        .and_then(|p| p.iter().rev().find(|p| p.kind == PacketKind::Video))
        .expect("the first part");
    let step = next.start.expect("a start").0 - last.start.expect("a start").0;
    assert!((0..200_000_000).contains(&step), "the second part follows the first: {step} ns later");
    let videos = got.packets.iter().filter(|p| p.kind == PacketKind::Video).count();
    assert_eq!(videos, 240, "every packet of both parts");
}
