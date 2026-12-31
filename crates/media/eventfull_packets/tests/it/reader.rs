//! A run's packet tracks read without FFmpeg (TL-124): in decode order across them, sought, followed while written, and
//! by whole chunks where no file is mapped; a stream of segments given packet by packet (TL-384).

use std::path::Path;
use std::sync::Arc;

use eventfull_core::{RunId, StreamKind};
use eventfull_packets::synth::{self, Stream};
use eventfull_packets::{LiveOptions, LiveTape, NextPacket, PacketReader, PacketTrackError, TrackFile, packet_bytes};
use eventfull_store::{CloseAs, Store};
use eventfull_time::Tick;

use crate::common;
use crate::older::{self, FRAMES};

/// The project of 0.133.0 copied under `dir`, its closed run and the one stopped partway.
fn old(dir: &Path) -> (Arc<Store>, RunId, RunId) {
    older::copy(&dir.join("old"));
    let (whole, stopped) = older::write(&dir.join("new"));
    (common::store(&dir.join("old")), whole, stopped)
}

/// Every item of `file`: its start and its bytes.
fn items(file: &mut TrackFile) -> Vec<(i64, Vec<u8>)> {
    (file.first_item()..file.items())
        .map(|n| {
            let p = file.item(n).expect("reads").expect("held");
            (p.start, p.bytes.to_vec())
        })
        .collect()
}

/// A packet given: its stream, its tick and its bytes.
type Given = (u32, i64, Vec<u8>);

/// What `reader` gives until it has no more now: each packet's stream, tick and bytes; how often parameters changed.
fn given(reader: &mut PacketReader) -> (Vec<Given>, usize, bool) {
    let (mut packets, mut changes) = (Vec::new(), 0);
    loop {
        match reader.next().expect("the next packet") {
            NextPacket::Packet(p) => {
                let packet = p.item.packet().expect("a packet");
                packets.push((p.stream, p.item.start, packet_bytes(&packet).expect("padded").to_vec()));
            }
            NextPacket::Params(_) => changes += 1,
            NextPacket::Pending => return (packets, changes, false),
            NextPacket::End => return (packets, changes, true),
        }
    }
}

#[test]
fn a_track_read_by_its_chunks_is_the_mapped_one() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let (store, whole, stopped) = old(dir.path());
    let (video, sound) = common::defs();
    for (run, defs) in [(whole, &video), (whole, &sound), (stopped, &video)] {
        let mut mapped = TrackFile::open(&store, run, defs.packets_id()).expect("mapped");
        let mut read = TrackFile::open_read(&store, run, defs.packets_id()).expect("read by chunks");
        assert_ne!(read.items(), 0, "packets");
        assert_eq!(items(&mut read), items(&mut mapped), "the same items");
        for tick in (-1..100).map(|t| t * 40_000_000) {
            assert_eq!(read.at_or_before(tick).expect("reads"), mapped.at_or_before(tick).expect("reads"), "at {tick}");
        }
    }
}

#[test]
fn a_track_read_by_its_chunks_grows_and_is_closed() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let store = common::store(dir.path());
    let (video, _) = common::defs();
    let mut w = common::begin(&store, common::options(8, 2));
    let mut writer = older::writer(&mut w, &video);
    let mut read = TrackFile::open_read(&store, w.id(), video.packets_id()).expect("open");
    assert_eq!(read.items(), 0, "nothing written yet");
    for upto in [20, 50, FRAMES] {
        let from = usize::try_from(writer.items()).expect("few packets");
        older::push_video(&mut writer, from..upto);
        writer.seal().expect("seal");
        assert!(read.refresh(&store).expect("refresh"), "more came");
        assert!(read.is_written(), "its writer goes on");
        assert_eq!(read.items(), upto as u64);
        assert_eq!(items(&mut read).len(), upto);
    }
    writer.finish().expect("finish");
    drop(writer);
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    read.refresh(&store).expect("refresh");
    assert!(!read.is_written(), "closed");
    let mut mapped = TrackFile::open(&store, run, video.packets_id()).expect("mapped");
    assert_eq!(items(&mut read), items(&mut mapped), "the same items once closed");
}

#[test]
fn packets_come_in_decode_order_across_the_tracks() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let (store, run, _) = old(dir.path());
    let (video, sound) = common::defs();
    let mut reader = PacketReader::open(Arc::clone(&store), run, &[common::ids(&video), common::ids(&sound)]).expect("open");
    let kinds: Vec<_> = reader.streams().iter().map(|s| (s.index, s.kind)).collect();
    assert_eq!(kinds, [(0, StreamKind::Video), (1, StreamKind::Sound)]);
    assert_eq!(reader.origin_ns(), 1_400_000_000);
    assert_eq!(reader.gaps().len(), 1, "the video's gap");
    assert_eq!(reader.gaps()[0].0, 0);
    let (packets, changes, ended) = given(&mut reader);
    assert!(ended, "a closed run ends");
    assert_eq!(changes, 1, "the video's parameters change once");
    assert_eq!(packets.iter().filter(|p| p.0 == 0).count(), FRAMES);
    assert_eq!(packets.iter().filter(|p| p.0 == 1).count(), 60);
    assert!(packets.is_sorted_by_key(|p| p.1), "decode order across the tracks");

    // the group that starts at 0.5 s, its IDR first
    reader.seek(Tick(700_000_000)).expect("seek");
    let (after, ..) = given(&mut reader);
    let first = after.iter().find(|p| p.0 == 0).expect("a picture");
    let pictures: Vec<_> = packets.iter().filter(|p| p.0 == 0).collect();
    assert_eq!(first, pictures[15], "the second group's IDR picture, decoded before the tick it is shown at");
    let on = packets.iter().filter(|p| p.0 == 0 && p.1 >= first.1).count();
    assert_eq!(after.iter().filter(|p| p.0 == 0).count(), on, "every packet from it on");
}

#[test]
fn a_run_still_written_is_followed() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let store = common::store(dir.path());
    let (video, _) = common::defs();
    let mut w = common::begin(&store, common::options(8, 2));
    let mut writer = older::writer(&mut w, &video);
    older::push_video(&mut writer, 0..20);
    writer.seal().expect("seal");
    let mut reader = PacketReader::open(Arc::clone(&store), w.id(), &[common::ids(&video)]).expect("open");
    let (packets, _, ended) = given(&mut reader);
    assert_eq!((packets.len(), ended), (20, false), "pending after what is sealed");
    older::push_video(&mut writer, 20..FRAMES);
    writer.finish().expect("finish");
    reader.wait(common::WAIT_MAX).expect("wait");
    let (packets, changes, _) = given(&mut reader);
    assert_eq!((packets.len(), changes), (FRAMES - 20, 1));
    drop(writer);
    w.close(CloseAs::Closed).expect("close");
    reader.wait(common::WAIT_MAX).expect("wait");
    assert!(given(&mut reader).2, "the end once closed");
}

#[test]
fn a_stream_of_segments_takes_packets_of_any_source() {
    let clock = common::media_clock().key();
    let mut tape = LiveTape::new(&common::run_record(1), clock, LiveOptions::default()).expect("a tape");
    let reader = tape.reader();
    assert!(reader.video().expect("reads").is_none(), "no video yet");
    let stream = Stream::at_fps(60, 30, 30);
    let (params, packets) = (stream.params(), stream.packets());
    let mut kept = 0;
    // the stream's clock starts anew with each segment
    for segment in 0..3_u8 {
        let arrived = tape
            .segment(None, |s| {
                packets.iter().try_for_each(|p| s.packet(&synth::packet_in(&params, p, &[segment; 40])))?;
                Ok::<(), PacketTrackError>(())
            })
            .expect("a segment");
        kept += arrived.packets;
    }
    tape.finish().expect("finish");
    let mut video = reader.video().expect("reads").expect("the video");
    let (given, ..) = given(&mut video);
    assert_eq!(given.len() as u64, kept, "every packet kept is given");
    assert_eq!(given.len(), 180);
    assert!(given.is_sorted_by_key(|p| p.1), "one timeline that never goes back");
    assert_eq!(reader.frames().len(), 180, "its frame index");
    assert_eq!(given.last().map(|p| p.2.clone()), Some(vec![2; 40]), "the last segment's bytes");

    let failed = tape.segment(None, |_| Err(PacketTrackError::NoTick));
    assert!(matches!(failed, Err(PacketTrackError::NoTick)), "the source's own error is given back");
}
