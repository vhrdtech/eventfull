//! A project written before the packet track was split from FFmpeg (eventfull 0.133.0) reads as it did, goes on being
//! written, and what is written now is the same bytes (TL-124).
//!
//! `tests/fixtures/written_0_133/` holds the project and `seen.txt`, what 0.133.0 read from it.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_core::{
    FrameType, ItemsOwned, Ratio32, RunId, SideDataOwned, SoundParamsOwned, StreamKind, StreamMediaOwned, StreamParamsOwned,
};
use eventfull_packets::synth::{self, Faults, Stream};
use eventfull_packets::{KEYS, Keys, PACKETS, PacketIn, PacketTrackDefs, PacketWriter, Recovered, TapeFrames, TrackFile};
use eventfull_picture::FrameIndex;
use eventfull_store::{CloseAs, Follow, Store, StoreOptions, StoreWriter};
use eventfull_time::Tick;

use crate::common;

/// The project of 0.133.0.
fn data() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/written_0_133")
}

/// Nanoseconds of the streams' timestamps at tick 0.
const ORIGIN_NS: i128 = 1_400_000_000;
/// Packets of the video, and those the stopped run kept.
pub const FRAMES: usize = 90;
const STOPPED_AT: usize = 50;

/// The video's packets: B-frames, faults of the frame index, a setup that changes, side data.
pub fn video() -> Stream {
    let faults = Faults {
        frameless: 30,
        late: 30,
        twice: 20,
        far: 10,
        crossing: 200,
        leading: 200,
        no_duration: 50,
    };
    Stream {
        b_frames: 2,
        faults,
        seed: 7,
        ..Stream::at_fps(FRAMES as u64, 30, 15)
    }
}

fn sound_params() -> StreamParamsOwned {
    StreamParamsOwned {
        index: 1,
        kind: StreamKind::Sound,
        codec: "aac".to_owned(),
        codec_tag: 0x6134_706d,
        time_base: Ratio32 { num: 1, den: 48_000 },
        extradata: vec![0x11, 0x90],
        bit_rate: 128_000,
        bits_per_coded_sample: 16,
        bits_per_raw_sample: 0,
        profile: 1,
        level: -1,
        side_data: vec![SideDataOwned { kind: 9, bytes: vec![1, 2, 3] }],
        media: StreamMediaOwned::Sound(SoundParamsOwned {
            rate: 48_000,
            channels: 2,
            layout_mask: 3,
            format: Some("fltp".to_owned()),
            frame_size: 1024,
            block_align: 0,
            initial_padding: 1024,
            trailing_padding: 0,
            seek_preroll: 0,
        }),
    }
}

/// Push the video's packets `range`, a gap before the 31st.
pub fn push_video(w: &mut PacketWriter, range: core::ops::Range<usize>) {
    let packets = video().packets();
    for (i, p) in packets.iter().enumerate().take(range.end).skip(range.start) {
        let mut params = video().params();
        // from the third group on another setup
        params.extradata = if i < 30 {
            vec![0, 0, 0, 1, 0x67, 0x64]
        } else {
            vec![0, 0, 0, 1, 0x67, 0x4d, 0x40]
        };
        let data: Vec<u8> = (0..20 + i % 7).map(|b| (b * 31 + i) as u8).collect();
        let mut packet: PacketIn<'_> = synth::packet_in(&params, p, &data);
        packet.origin_ns = ORIGIN_NS;
        if i % 11 == 3 {
            packet.side_data = vec![(4, &[9, 8, 7]), (30, &[])];
        }
        if i == 30 {
            w.gap();
            for t in [&mut packet.decode_at, &mut packet.frame].into_iter().flatten() {
                t.0 += 500_000_000;
            }
        } else if i > 30 {
            for t in [&mut packet.decode_at, &mut packet.frame].into_iter().flatten() {
                t.0 += 500_000_000;
            }
        }
        w.push(&packet).expect("push");
    }
}

fn push_sound(w: &mut PacketWriter) {
    let params = sound_params();
    for i in 0..60_i64 {
        let data = [i as u8; 9];
        let at = Tick(i * 1024 * 1_000_000_000 / 48_000);
        let packet = PacketIn {
            params: &params,
            origin_ns: ORIGIN_NS,
            pts: Some(i * 1024),
            dts: Some(i * 1024),
            duration: 1024,
            decode_at: Some(at),
            frame: Some(at),
            keyframe: true,
            frame_type: FrameType::Sound,
            side_data: Vec::new(),
            data: &data,
        };
        w.push(&packet).expect("push");
    }
}

pub fn writer(w: &mut StoreWriter, defs: &PacketTrackDefs) -> PacketWriter {
    let packets = w.add_events_track_with(&defs.packets, PACKETS).expect("the packet track");
    let keys = defs.keys.as_ref().map(|k| w.add_events_track_with(k, KEYS).expect("the keys track"));
    PacketWriter::new(w.id(), packets, keys)
}

/// A closed run of the video and the sound, and one of the video alone, its writer stopped partway.
pub fn write(root: &Path) -> (RunId, RunId) {
    let store = common::store(root);
    let (v, s) = common::defs();
    let mut w = store.begin_run(&common::run_record(1), common::options(32, 100)).expect("begin");
    w.add_clock(&common::media_clock()).expect("clock");
    let (mut pv, mut ps) = (writer(&mut w, &v), writer(&mut w, &s));
    push_video(&mut pv, 0..FRAMES);
    push_sound(&mut ps);
    pv.finish().expect("finish");
    ps.finish().expect("finish");
    drop((pv, ps));
    let whole = w.id();
    w.close(CloseAs::Closed).expect("close");
    let mut w = store.begin_run(&common::run_record(2), common::options(32, 100)).expect("begin");
    w.add_clock(&common::media_clock()).expect("clock");
    let mut pv = writer(&mut w, &v);
    push_video(&mut pv, 0..STOPPED_AT);
    (whole, w.id())
}

fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3))
}

/// Everything `run` holds of the tracks `defs`: their definitions, the packets, the setups, the keys, the frame index,
/// the gaps.
fn seen(store: &Arc<Store>, run: RunId, defs: &PacketTrackDefs) -> String {
    let mut out = String::new();
    let reader = store.read_run(run).expect("the run");
    for id in [Some(defs.packets_id()), defs.keys_id()].into_iter().flatten() {
        let def = reader.chain_of(id).described().track_by_id(id).expect("its definition");
        let ItemsOwned::ShrinkWrap(t) = &def.items else {
            panic!("typed items")
        };
        writeln!(out, "track {id:?} {}: {} of {:?} from {:?}", def.label, t.path, t.krate.crate_id, t.wire).expect("a string");
    }
    let mut file = TrackFile::open(store, run, defs.packets_id()).expect("the packet track");
    for n in 0..file.items() {
        let p = file.item(n).expect("reads").expect("held");
        let packet = p.packet().expect("a packet");
        writeln!(
            out,
            "packet {n} at {} hash {:016x} pts {:?} frame {:?}",
            p.start,
            hash(&p.bytes),
            packet.pts,
            packet.frame
        )
        .expect("a string");
        if packet.setup.is_some() {
            writeln!(out, "  setup {:?}", packet.setup).expect("a string");
        }
    }
    writeln!(out, "gaps {:?}", store.gaps(run, defs.packets_id())).expect("a string");
    if let Some(keys) = defs.keys_id() {
        for k in Keys::read(store, run, keys).expect("the keys").all() {
            writeln!(out, "key {k:?}").expect("a string");
        }
        let frames = TapeFrames::open(Arc::clone(store), run, common::ids(defs)).expect("the index");
        for n in 0..frames.len() {
            writeln!(out, "frame {:?}", frames.frame(n)).expect("a string");
        }
    }
    out
}

fn all_seen(store: &Arc<Store>, (whole, stopped): (RunId, RunId)) -> String {
    let (v, s) = common::defs();
    [(whole, &v), (whole, &s), (stopped, &v)].map(|(run, defs)| seen(store, run, defs)).concat()
}

/// The project of 0.133.0 copied to `to`, to be read and written there.
pub fn copy(to: &Path) {
    let files = "project.files";
    std::fs::create_dir_all(to.join(files)).expect("the project's folder");
    std::fs::copy(data().join("project.wwp"), to.join("project.wwp")).expect("the project file");
    for file in std::fs::read_dir(data().join(files)).expect("the stream files") {
        let file = file.expect("a stream file");
        std::fs::copy(file.path(), to.join(files).join(file.file_name())).expect("a stream file copied");
    }
}

/// `seen` as 0.133.0 read it.
fn assert_as_seen(seen: &str) {
    let was = std::fs::read_to_string(data().join("seen.txt")).expect("what 0.133.0 read");
    for (n, (now, was)) in seen.lines().zip(was.lines()).enumerate() {
        assert_eq!(now, was, "line {}", n + 1);
    }
    assert_eq!(seen.lines().count(), was.lines().count());
}

#[test]
fn a_project_written_before_reads_as_it_did() {
    let dir = tempfile::tempdir().expect("a temp dir");
    copy(&dir.path().join("old"));
    // the runs' ids come from their records alone
    let runs = write(&dir.path().join("new"));
    let old = dir.path().join("old/project.wwp");
    let store = Arc::new(Store::open_read(&old, StoreOptions::deterministic(), Follow::OnRefresh).expect("open"));
    assert_as_seen(&all_seen(&store, runs));
}

#[test]
fn the_same_packets_are_written_as_before() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let runs = write(dir.path());
    assert_as_seen(&all_seen(&common::store(dir.path()), runs));
}

#[test]
fn a_run_stopped_before_goes_on() {
    let dir = tempfile::tempdir().expect("a temp dir");
    copy(&dir.path().join("old"));
    let (whole, stopped) = write(&dir.path().join("new"));
    let store = common::store(&dir.path().join("old"));
    let (video, _) = common::defs();
    let recovered = Recovered::read(&store, stopped, &video).expect("recovered");
    assert!((1..STOPPED_AT as u64).contains(&recovered.items), "{} packets sealed", recovered.items);
    recovered.repair(&store).expect("repaired");
    let mut w = store.reopen(stopped, common::options(32, 100)).expect("reopen");
    let mut writer = common::resumed(&mut w, &video, &recovered);
    push_video(&mut writer, 0..FRAMES);
    writer.finish().expect("finish");
    drop(writer);
    w.close(CloseAs::Closed).expect("close");
    let packets = |run| {
        let seen = seen(&store, run, &video);
        seen.lines()
            .filter(|l| !l.starts_with("key") && !l.starts_with("frame"))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(packets(stopped), packets(whole), "the packets, the setups and the gap of a run written whole");
    let keys = |run| {
        let keys = Keys::read(&store, run, video.keys_id().expect("a keys track")).expect("the keys");
        keys.all().iter().map(|k| (k.at, k.key.item)).collect::<Vec<_>>()
    };
    assert_eq!(keys(stopped), keys(whole));
}
