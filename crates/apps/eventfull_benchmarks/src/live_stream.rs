//! `live-stream [FILE [MINUTES]]`: a live stream kept in memory and played 45 s behind its edge, on the CPU and on each GPU
//! decoder that opens on this PC.
//!
//! FILE is one segment, a transport stream of a few seconds with H.264 or HEVC and sound, sent over and over: its clock starts
//! anew each time, which the tape joins. Without it a synthetic two seconds of 1080p50 is made, whose flat pictures take few
//! bytes: a FILE at a real bit rate tells what a stream costs.
//!
//! It prints the time from the first segment's arrival to the first picture, what taking MINUTES (10) of the stream in costs,
//! the bytes held and the process's memory, then the CPU time of 20 s of play in real time while segments come.

use std::io::Cursor;
use std::num::{NonZeroU16, NonZeroU32};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use eventfull_core::{ProducerOwned, RunRecordOwned};
use eventfull_ffmpeg::synth::{self, Recording};
use eventfull_ffmpeg::{MediaSource, SoundReader, VideoOptions, VideoReader, devices};
use eventfull_packets_ffmpeg::{LiveOptions, LiveReader, LiveTape};
use eventfull_picture::HwDecode;
use eventfull_player::{AudioOut, DevicePace, Extent, PacedAudioOut, Player, PlayerInput, PlayerSettings, VideoInput};
use eventfull_sound::SoundShape;
use eventfull_time::{ClockKey, FloatSecs, Ticks};
use eventfull_view::{PlayClock, SystemPlayClock};
use exact_units::Millis;
use ww_version::{FullVersionOwned, VersionOwned};

type Error = Box<dyn std::error::Error>;

/// How far behind the live edge it plays.
const BEHIND: Ticks = Ticks(45_000_000_000);
/// How long it plays in real time.
const PLAY: Duration = Duration::from_secs(20);
/// How often the host looks at the player: 60 times a second.
const FRAME: Duration = Duration::from_micros(16_667);
/// How much of the stream is held by default.
const KEPT: Duration = Duration::from_mins(10);
/// Against a hang only.
const WAIT: Duration = Duration::from_secs(20);

fn synthetic() -> Result<Vec<u8>, Error> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("segment.ts");
    let rec = Recording {
        width: 1920,
        height: 1080,
        length: Millis::new(2_000),
        fps: 50,
        gop: 50,
        cuts: Vec::new(),
        jump: None,
        audio: true,
        b_frames: 2,
        stamp: true,
        durations: Vec::new(),
    };
    synth::write(&path, &rec)?;
    Ok(std::fs::read(&path)?)
}

fn tape() -> Result<LiveTape, Error> {
    let record = RunRecordOwned {
        producer: ProducerOwned {
            id: "live-stream".into(),
            version: FullVersionOwned::new("live-stream".into(), VersionOwned::new(0, 1, 0)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    };
    Ok(LiveTape::new(&record, ClockKey(1), LiveOptions::default())?)
}

fn push(tape: &mut LiveTape, segment: &[u8]) -> Result<(), Error> {
    let source = MediaSource::Stream(Box::new(Cursor::new(segment.to_vec())));
    tape.segment(source, None, &AtomicBool::new(false))?;
    Ok(())
}

/// The process's CPU time so far, every thread's.
fn cpu() -> Duration {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::ProcessCPUTime);
    Duration::new(t.tv_sec.cast_unsigned(), u32::try_from(t.tv_nsec).unwrap_or(0))
}

/// The process's anonymous resident memory in MiB; 0 where the system does not say.
fn anon_mib() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find_map(|l| l.strip_prefix("RssAnon:"));
    line.and_then(|l| l.split_whitespace().next()?.parse::<u64>().ok()).unwrap_or(0) / 1024
}

/// A player of `reader` decoding on `device`, and its sound device, which plays in real time.
fn player(reader: &LiveReader, device: HwDecode, wall: &Arc<dyn PlayClock>) -> Result<(Player, Arc<PacedAudioOut>), Error> {
    let shape = SoundShape {
        rate: NonZeroU32::new(48_000).expect("not 0"),
        channels: NonZeroU16::new(2).expect("not 0"),
    };
    let pace = DevicePace {
        start_latency: FloatSecs::of(0.01),
        callback_samples: 480,
        delay: FloatSecs::of(0.02),
        misreport: FloatSecs::of(0.0),
    };
    let out = Arc::new(PacedAudioOut::new(shape, pace, Arc::clone(wall), WAIT));
    let edge = reader.clone();
    let first = edge.reach().ok_or("the segment holds no picture")?;
    let extent = move || {
        let r = edge.reach().unwrap_or(first);
        Extent { span: r.span, live: r.live }
    };
    let player = Player::new(PlayerInput {
        video: Some(VideoInput {
            video: VideoReader::open_source(reader.video()?.ok_or("no video")?, VideoOptions::only(device))?,
            thumbs: None,
            index: Some(reader.frames()),
            fast: None,
        }),
        sound: Some(SoundReader::open_source(reader.sound()?.ok_or("no sound")?)?),
        out: Some(Arc::clone(&out) as Arc<dyn AudioOut>),
        wall: Arc::clone(wall),
        clock: reader.clock(),
        extent: Some(Arc::new(extent)),
        settings: PlayerSettings { live_refill: Millis::new(3_000), ..PlayerSettings::default() },
        repaint: None,
    })?;
    Ok((player, out))
}

/// From the first segment's arrival to its first picture on `device`: until it could be read, and until it is decoded.
fn first_picture(segment: &[u8], device: HwDecode, wall: &Arc<dyn PlayClock>) -> Result<(Duration, Duration), Error> {
    let came = Instant::now();
    let mut tape = tape()?;
    push(&mut tape, segment)?;
    let held = came.elapsed();
    let (mut player, _out) = player(&tape.reader(), device, wall)?;
    player.go_live(BEHIND);
    while player.update().is_none() {
        if came.elapsed() > WAIT {
            return Err("no picture came".into());
        }
        std::thread::sleep(Duration::from_micros(200));
    }
    Ok((held, came.elapsed()))
}

pub fn run(file: Option<&Path>, kept: Option<Duration>) -> Result<(), Error> {
    let segment = match file {
        Some(file) => std::fs::read(file)?,
        None => synthetic()?,
    };
    let wall: Arc<dyn PlayClock> = Arc::new(SystemPlayClock::new());
    let devices = devices();
    println!("a segment of {} KiB", segment.len() / 1024);
    for &device in &devices {
        let mut took: Vec<_> = (0..5).map(|_| first_picture(&segment, device, &wall)).collect::<Result<_, _>>()?;
        took.sort_by_key(|t| t.1);
        if let Some((held, shown)) = took.get(took.len() / 2) {
            println!("{device:?}: a segment held after {held:.1?}, its first picture after {shown:.1?} (median of 5)");
        }
    }

    let before = anon_mib();
    let mut tape = tape()?;
    let reader = tape.reader();
    let length = i64::try_from(kept.unwrap_or(KEPT).as_nanos())?;
    let (started, used, mut worst) = (Instant::now(), cpu(), Duration::ZERO);
    let mut came = 0u32;
    // half as much again: the oldest part goes
    while came == 0 || reader.reach().is_some_and(|r| r.span.end().0 < length + length / 2) {
        let one = Instant::now();
        push(&mut tape, &segment)?;
        worst = worst.max(one.elapsed());
        came += 1;
    }
    let end = reader.reach().ok_or("nothing is held")?.span.end().0;
    let took_in = Duration::from_nanos(end.unsigned_abs());
    let each = took_in / came;
    let held = reader.store().memory_held().ok_or("not in memory")??;
    let span = reader.reach().ok_or("nothing is held")?.span;
    println!(
        "{came} segments of {each:.2?} taken in: {:.2} % of a core, {:.1?} in all, the longest {worst:.1?}",
        cpu().saturating_sub(used).as_secs_f64() / took_in.as_secs_f64() * 100.0,
        started.elapsed(),
    );
    println!(
        "held: {:.1} min, {} MiB in {} pieces; memory grew {} MiB",
        (span.end().0 - span.start().0) as f64 / 60e9,
        held.bytes >> 20,
        held.pieces,
        anon_mib().saturating_sub(before),
    );
    for &device in &devices {
        let (mut player, out) = player(&reader, device, &wall)?;
        player.go_live(BEHIND);
        let (started, used, from) = (Instant::now(), cpu(), player.position());
        let (mut next, mut pictures, mut last) = (each, 0u32, None);
        while started.elapsed() < PLAY {
            if started.elapsed() >= next {
                push(&mut tape, &segment)?;
                next += each;
            }
            out.run();
            let shown = player.update().map(|f| f.ordinal);
            if shown != last {
                pictures += 1;
                last = shown;
            }
            std::thread::sleep(FRAME);
        }
        let real = started.elapsed().as_secs_f64();
        println!(
            "{device:?}: {:.1} s of play in {real:.1} s, {pictures} pictures, {:.1} % of a core, memory {} MiB, {:.1} s behind",
            (player.position().0 - from.0) as f64 / 1e9,
            cpu().saturating_sub(used).as_secs_f64() / real * 100.0,
            anon_mib().saturating_sub(before),
            player.behind().0 as f64 / 1e9,
        );
    }
    Ok(())
}
