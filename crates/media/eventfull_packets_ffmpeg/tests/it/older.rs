//! A project written before the packet track was split from FFmpeg (eventfull 0.133.0) goes to a decoder as its packets
//! are, and FFmpeg's own packets are written as the same items (TL-124).

use std::path::Path;
use std::sync::Arc;

use eventfull_core::{FrameType, RunId};
use eventfull_ffmpeg::{self as ff, Next, PacketSource};
use eventfull_packets::{KEYS, PACKETS, PacketTrackDefs, PacketWriter, TrackFile, packet_bytes};
use eventfull_packets_ffmpeg::{PacketIn, TapePackets, from_tape};
use eventfull_store::{CloseAs, Store};
use eventfull_time::Tick;

use crate::common;

/// The project of 0.133.0, copied to `to`.
fn old(to: &Path) -> Arc<Store> {
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../eventfull_packets/tests/fixtures/written_0_133");
    let files = "project.files";
    std::fs::create_dir_all(to.join(files)).expect("the project's folder");
    std::fs::copy(from.join("project.wwp"), to.join("project.wwp")).expect("the project file");
    for file in std::fs::read_dir(from.join(files)).expect("the stream files") {
        let file = file.expect("a stream file");
        std::fs::copy(file.path(), to.join(files).join(file.file_name())).expect("a stream file copied");
    }
    common::store(to)
}

/// The items of track `defs` of `run`: their ticks and bytes.
fn items(store: &Store, run: RunId, defs: &PacketTrackDefs) -> Vec<(i64, Vec<u8>)> {
    let mut file = TrackFile::open(store, run, defs.packets_id()).expect("the packet track");
    (0..file.items())
        .map(|n| {
            let p = file.item(n).expect("reads").expect("held");
            (p.start, p.bytes.to_vec())
        })
        .collect()
}

/// The kind FFmpeg's side calls `ty`.
fn frame_type(ty: FrameType) -> ff::FrameType {
    [ff::FrameType::Idr, ff::FrameType::Sound, ff::FrameType::Unknown]
        .into_iter()
        .find(|t| eventfull_packets_ffmpeg::frame_type(*t) == ty)
        .expect("a kind the project's packets are of")
}

#[test]
fn a_project_written_before_goes_through_ffmpegs_types_and_back() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let was = old(&dir.path().join("old"));
    let now = common::store(&dir.path().join("new"));
    let (video, sound) = common::defs();
    let mut w = now.begin_run(&common::run_record(1), common::options(32, 100)).expect("begin");
    w.add_clock(&common::media_clock()).expect("clock");
    // a run's id comes from its record alone
    let whole = w.id();
    for (defs, count) in [(&video, 90), (&sound, 60)] {
        let packets = w.add_events_track_with(&defs.packets, PACKETS).expect("the packet track");
        let keys = defs.keys.as_ref().map(|k| w.add_events_track_with(k, KEYS).expect("the keys track"));
        let mut writer = PacketWriter::new(w.id(), packets, keys);
        let mut file = TrackFile::open(&was, whole, defs.packets_id()).expect("the packet track");
        let mut source = TapePackets::open(Arc::clone(&was), whole, &[common::ids(defs)]).expect("the source");
        let mut params = source.streams()[0].clone();
        let gap = source.gaps().first().map(|(_, gap)| gap.end());
        let mut item = 0;
        loop {
            let held = match source.next().expect("the next packet") {
                Next::Packet(p) => p,
                Next::Params(p) => {
                    params = p;
                    continue;
                }
                Next::Pending => panic!("a closed run has every packet"),
                Next::End => break,
            };
            let on_tape = file.item(item).expect("reads").expect("held");
            let packet = on_tape.packet().expect("a packet");
            assert_eq!((held.pts, held.dts, held.duration), (packet.pts, packet.dts, packet.duration), "packet {item}");
            assert_eq!(held.keyframe, packet.keyframe, "packet {item}");
            assert_eq!(&held.bytes[..], packet_bytes(&packet).expect("padded"), "packet {item}");
            if let Some(setup) = &packet.setup {
                assert_eq!(params, from_tape(&setup.params).expect("the parameters"), "packet {item}");
            }
            let at = Tick(on_tape.start);
            if gap == Some(at) {
                writer.gap();
            }
            let again = PacketIn {
                params: &params,
                origin_ns: source.origin_ns(),
                pts: held.pts,
                dts: held.dts,
                duration: held.duration,
                decode_at: Some(at),
                frame: packet.frame,
                keyframe: held.keyframe,
                frame_type: frame_type(packet.frame_type),
                side_data: held.side_data.iter().map(|(kind, bytes)| (*kind, bytes.as_slice())).collect(),
                data: &held.bytes,
            };
            writer.push(&again).expect("push");
            item += 1;
        }
        assert_eq!(item, count, "every packet");
        writer.finish().expect("finish");
    }
    w.close(CloseAs::Closed).expect("close");
    for defs in [&video, &sound] {
        assert_eq!(items(&now, whole, defs), items(&was, whole, defs), "the same items");
        assert_eq!(now.gaps(whole, defs.packets_id()), was.gaps(whole, defs.packets_id()), "the same gaps");
    }
}
