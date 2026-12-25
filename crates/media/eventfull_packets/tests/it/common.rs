//! A synthetic recording, a store with a run, its packet tracks, and what reads them gives.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use eventfull_core::{ProducerOwned, RunId, RunRecordOwned};
use eventfull_ffmpeg::synth::{self, Recording};
use eventfull_ffmpeg::{
    DecodedSound, DecodedVideo, FfmpegError, FrameSink, MediaSource, MemoryPackets, Next, PacketKind, PacketSource, Pump, PumpOptions,
    Pumped, RawSound, SampleOut, StreamParams, VideoOptions,
};
use eventfull_packets::{KEYS, PACKETS, PacketTape, PacketTrackDefs, PacketTrackSpec, PacketWriter, Recovered, TapePackets, TrackIds};
use eventfull_picture::HwDecode;
use eventfull_sound::SoundShape;
use eventfull_store::{CloseAs, RunOptions, Store, StoreOptions, StoreWriter};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::{Magnitude, Millis};
use ww_version::{FullVersionOwned, VersionOwned};

pub const MEDIA: ClockKey = ClockKey(0x3ed1a);

/// Four seconds at 30 fps, an IDR picture a second, two B-frames between references, the tone, a cut.
pub fn recording() -> Recording {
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

/// The recording written to `name` under `dir`.
pub fn write(dir: &Path, name: &str, rec: &Recording) -> PathBuf {
    let path = dir.join(name);
    synth::write(&path, rec).expect("a synthetic recording");
    path
}

pub fn run_record(seed: u64) -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "packets".into(),
            version: FullVersionOwned::new("eventfull_packets".into(), VersionOwned::new(0, 1, 0)),
            git_sha: format!("{seed:x}"),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

/// The video track's definitions, numbers 1 and 2, and the sound's, 3, on clock 1.
pub fn defs() -> (PacketTrackDefs, PacketTrackDefs) {
    defs_on(1)
}

/// [defs] on clock `clock`.
pub fn defs_on(clock: u32) -> (PacketTrackDefs, PacketTrackDefs) {
    let spec = |number, keys_number, label: &str| PacketTrackSpec {
        number,
        keys_number,
        clock,
        key: ww_tape::track_key(ww_tape::api_root_id("eventfull_packets_tests"), &[ww_tape::Segment::Name(label)]),
        label: label.to_owned(),
        dimensions: Vec::new(),
    };
    (
        PacketTrackDefs::new(&spec(1, Some(2), "src.video")),
        PacketTrackDefs::new(&spec(3, None, "src.audio")),
    )
}

pub fn ids(defs: &PacketTrackDefs) -> TrackIds {
    TrackIds { packets: defs.packets_id(), keys: defs.keys_id() }
}

/// Chunks of `items` packets, a piece cut every `cut` chunks.
pub fn options(items: u32, cut: u64) -> RunOptions {
    let mut o = RunOptions::deterministic();
    o.chunk_items = items;
    o.window = 0;
    o.cut.chunks = exact_units::Count::new(cut);
    o
}

/// The store of the project under `root`.
pub fn store(root: &Path) -> Arc<Store> {
    std::fs::create_dir_all(root).expect("the project's folder");
    Arc::new(Store::open(&root.join("project.wwp"), StoreOptions::deterministic()).expect("open the store"))
}

/// The clock of the packets' ticks, number 1 of a run.
pub fn media_clock() -> Clock {
    Clock::with_tick_resolution(MEDIA, ClockOrigin::MediaStart, Rate::new(Magnitude::pow10(9)), "media".into()).expect("a clock")
}

/// A run of `store` with the media clock.
pub fn begin(store: &Store, o: RunOptions) -> StoreWriter {
    let mut w = store.begin_run(&run_record(124), o).expect("begin");
    w.add_clock(&media_clock()).expect("clock");
    w
}

/// The definitions of the tracks of a stream of kind `kind`: the video's and the sound's, others none.
pub fn defs_of(kind: PacketKind) -> Option<PacketTrackDefs> {
    let (video, audio) = defs();
    match kind {
        PacketKind::Video => Some(video),
        PacketKind::Sound => Some(audio),
        PacketKind::Other(_) => None,
    }
}

/// The writer of the stream of `params` in run `w`: the video and the sound to their tracks, others nowhere.
pub fn writer_for(w: &mut StoreWriter, params: &StreamParams) -> Option<PacketWriter> {
    let defs = defs_of(params.kind)?;
    let packets = w.add_events_track_with(&defs.packets, PACKETS).expect("the packet track");
    let keys = defs.keys.as_ref().map(|k| w.add_events_track_with(k, KEYS).expect("the keys track"));
    Some(PacketWriter::new(w.id(), packets, keys))
}

/// The writer that goes on with tracks `defs` of reopened run `w` after `recovered`: a track the run lost is added
/// again.
pub fn resumed(w: &mut StoreWriter, defs: &PacketTrackDefs, recovered: &Recovered) -> PacketWriter {
    // a reopened run numbers its clocks anew, and keeps those its tracks are on: the producer takes the media
    // clock's number, or adds the clock again where its tracks were all lost
    let clock = match w.clock_number(&media_clock()) {
        Some(n) => n,
        None => w.add_clock(&media_clock()).expect("the clock again"),
    };
    let (video, audio) = defs_on(clock);
    let defs = if defs.packets_id() == video.packets_id() { &video } else { &audio };
    let mut track = |def: &ww_tape::TrackDefOwned, id: eventfull_core::TrackId, options| match w.track_number(id) {
        Some(n) => w.events(n).expect("its handle"),
        None => w.add_events_track_with(def, options).expect("the track again"),
    };
    let packets = track(&defs.packets, defs.packets_id(), PACKETS);
    let keys = defs.keys.as_ref().map(|k| track(k, defs.keys_id().expect("a keys track"), KEYS));
    PacketWriter::resume(w.id(), packets, keys, recovered).expect("resume")
}

/// Pump the file at `path` onto run `w`'s packet tracks.
pub fn pump_onto(w: &mut StoreWriter, path: &Path) {
    let mut tape = PacketTape::new(|p: &StreamParams| Ok(writer_for(w, p)));
    let pump = Pump::open(path, PumpOptions::default()).expect("open");
    pump.run(&mut [&mut tape], &mut [], &AtomicBool::new(false)).expect("onto the tape");
}

/// A closed run of `store` holding the file at `path`.
pub fn taped(store: &Store, path: &Path, o: RunOptions) -> RunId {
    let mut w = begin(store, o);
    pump_onto(&mut w, path);
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    run
}

/// The packets of the file at `path` as its demuxer gives them, kept in memory.
pub fn demuxed(path: &Path) -> MemoryPackets {
    let packets = MemoryPackets::new();
    let mut writer = packets.writer();
    let pump = Pump::open(path, PumpOptions::default()).expect("open");
    pump.run(&mut [&mut writer], &mut [], &AtomicBool::new(false)).expect("read");
    packets.end();
    packets
}

/// What a source gives, one stream's: its parameters as they change, and its packets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Given {
    Params(StreamParams),
    Packet {
        bytes: Vec<u8>,
        pts: Option<i64>,
        dts: Option<i64>,
        duration: i64,
        keyframe: bool,
        side_data: Vec<(u32, Vec<u8>)>,
    },
}

/// What a source gave, by stream index: its first parameters, then what follows.
pub type GivenAll = std::collections::BTreeMap<usize, Vec<Given>>;

/// The streams `source` opened with, as a [GivenAll] starts.
pub fn opened(source: &dyn PacketSource) -> GivenAll {
    let mut out = GivenAll::new();
    for p in source.streams() {
        out.entry(p.index).or_default().push(Given::Params(p.clone()));
    }
    out
}

/// Take what `source` gives into `out` until it ends (true) or is pending (false).
pub fn take(source: &mut dyn PacketSource, out: &mut GivenAll) -> bool {
    loop {
        match source.next().expect("next") {
            Next::Packet(p) => out.entry(p.stream).or_default().push(Given::Packet {
                bytes: p.bytes.to_vec(),
                pts: p.pts,
                dts: p.dts,
                duration: p.duration,
                keyframe: p.keyframe,
                side_data: p.side_data,
            }),
            Next::Params(p) => out.entry(p.index).or_default().push(Given::Params(p)),
            Next::Pending => return false,
            Next::End => return true,
        }
    }
}

/// Everything `source` gives to its end, which a closed run reaches without a wait.
pub fn given(source: &mut dyn PacketSource) -> GivenAll {
    let mut out = opened(source);
    assert!(take(source, &mut out), "a closed run is not pending");
    out
}

/// Everything `source` gives to its end, waiting while it is pending: the most a wait takes is a bound, not a pace.
pub fn followed(source: &mut dyn PacketSource, out: &mut GivenAll) {
    while !take(source, out) {
        source.wait(WAIT_MAX).expect("wait");
    }
}

/// The longest a test waits for a writer before it fails.
pub const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(60);

/// The video and the sound tracks of run `run` as a source.
pub fn tape(store: &Arc<Store>, run: RunId) -> TapePackets {
    let (video, audio) = defs();
    TapePackets::open(Arc::clone(store), run, &[ids(&video), ids(&audio)]).expect("open the tape")
}

/// A frame as a pump gave it: its start and its planes.
pub type Picture = (Tick, Vec<u8>);

/// Every frame a pump decodes, and its sound at 16 kHz in stereo.
pub struct Decoded {
    pub frames: Vec<Picture>,
    pub sound: RawSound<Samples>,
}

/// Samples in order, silence written out.
#[derive(Debug, Default)]
pub struct Samples {
    pub values: Vec<f32>,
}

impl SampleOut for Samples {
    fn silence(&mut self, _first: u64, count: u64) -> Result<(), FfmpegError> {
        self.values.resize(self.values.len() + usize::try_from(count).expect("short") * 2, 0.0);
        Ok(())
    }

    fn samples(&mut self, _first: u64, samples: &[f32]) -> Result<(), FfmpegError> {
        self.values.extend_from_slice(samples);
        Ok(())
    }
}

impl FrameSink for Decoded {
    fn video(&mut self, frame: &DecodedVideo<'_>) -> Result<(), FfmpegError> {
        let mut bytes = Vec::new();
        for plane in frame.planes() {
            for y in 0..plane.rows {
                bytes.extend_from_slice(plane.row(y).expect("a row"));
            }
        }
        self.frames.push((frame.start(), bytes));
        Ok(())
    }

    fn sound(&mut self, sound: &DecodedSound<'_>) -> Result<(), FfmpegError> {
        self.sound.sound(sound)
    }

    fn finish(&mut self, pumped: &Pumped) -> Result<(), FfmpegError> {
        self.sound.finish(pumped)
    }
}

/// Every frame and the sound a pump of `source` decodes in software.
pub fn decode(source: MediaSource) -> (Vec<Picture>, Vec<f32>) {
    let shape = SoundShape {
        rate: core::num::NonZeroU32::new(16_000).expect("a rate"),
        channels: core::num::NonZeroU16::new(2).expect("two"),
    };
    let mut decoded = Decoded {
        frames: Vec::new(),
        sound: RawSound::new(shape, Samples::default()),
    };
    Pump::open_source(source, PumpOptions { video: Some(VideoOptions::only(HwDecode::Software)), sound: true })
        .expect("open")
        .run(&mut [], &mut [&mut decoded], &AtomicBool::new(false))
        .expect("decode");
    (decoded.frames, decoded.sound.into_out().values)
}
