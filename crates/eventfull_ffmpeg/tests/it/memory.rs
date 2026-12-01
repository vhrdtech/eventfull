//! Reads that hold no memory past the packet in hand: each reader over the same file many times keeps the process's
//! anonymous memory flat, where a reader that leaks its packets grows by the file's size each time.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use eventfull_ffmpeg::synth::{self, Recording};
use eventfull_ffmpeg::{FrameScan, Pump, PumpOptions, SoundReader, VideoOptions, VideoReader};
use eventfull_picture::{FrameShape, HwDecode, Step};
use eventfull_time::{Tick, TickSpan};
use exact_units::Millis;

/// Times each reader reads the whole file.
const READS: usize = 32;
/// Growth of anonymous memory over all reads after the first, in bytes: under a third of what a leak of every packet
/// adds.
const GROWTH_BYTES_MAX: u64 = 8 << 20;
/// Packets a step of the scan reads at most.
const STEP_PACKETS: usize = 4096;

/// A minute of small grey frames and the tone: most of its bytes are the sound's packets.
fn minute() -> Recording {
    Recording {
        width: synth::WIDTH,
        height: synth::HEIGHT,
        length: Millis::new(60_000),
        fps: 30,
        gop: 30,
        cuts: Vec::new(),
        jump: None,
        audio: true,
        b_frames: 0,
        stamp: false,
        durations: Vec::new(),
    }
}

/// The process's anonymous resident memory in bytes, from `/proc/self/status`.
fn anon_bytes() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").expect("the process's status");
    let line = status.lines().find(|l| l.starts_with("RssAnon:")).expect("an RssAnon line");
    let kb: u64 = line.split_whitespace().nth(1).and_then(|v| v.parse().ok()).expect("a size in kB");
    kb * 1024
}

/// Read `path` once with `read`, then [READS] times more; the growth after the first read stays under the bound
/// although the reads together pass the file's packets through many times that.
fn flat(path: &Path, what: &str, mut read: impl FnMut(&Path)) {
    let size = std::fs::metadata(path).expect("the file").len();
    assert!(
        size * READS as u64 > 3 * GROWTH_BYTES_MAX,
        "the file is {size} bytes: too small for a leak to pass the bound"
    );
    read(path);
    let before = anon_bytes();
    for _ in 0..READS {
        read(path);
    }
    let grown = anon_bytes().saturating_sub(before);
    assert!(
        grown < GROWTH_BYTES_MAX,
        "{what}: anonymous memory grew {grown} bytes over {READS} reads of a {size}-byte file"
    );
}

/// The whole minute.
fn everything() -> TickSpan {
    TickSpan::new(Tick(0), Tick(60_000_000_000)).expect("ordered")
}

#[test]
fn each_reader_lets_go_of_the_packets_it_read() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("minute.mp4");
    synth::write(&path, &minute()).expect("a synthetic recording");

    flat(&path, "a scan", |p| {
        let mut scan = FrameScan::open(p).expect("a scan");
        while !scan.read_on(STEP_PACKETS).expect("a step").at_end {}
    });
    flat(&path, "a pump", |p| {
        let pump = Pump::open(p, PumpOptions { video: None, sound: false }).expect("a pump");
        pump.run(&mut [], &mut [], &AtomicBool::new(false)).expect("a read");
    });
    flat(&path, "frames", |p| {
        let mut video = VideoReader::open(p, VideoOptions::only(HwDecode::Software)).expect("its video");
        let mut frames = video.frames(everything(), FrameShape::Planes, Step::Every).expect("a read");
        while frames.next_frame().expect("a frame").is_some() {}
    });
    flat(&path, "sound", |p| {
        let mut sound = SoundReader::open(p).expect("its sound");
        let shape = sound.info().shape();
        let mut stream = sound.sound(everything(), shape).expect("a read");
        let mut out = vec![0.0; 48_000];
        while stream.read(&mut out).expect("samples") > 0 {}
    });
}
