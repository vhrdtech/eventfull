//! Packets written to packet tracks read back through their source as the demuxer gave them, and decode to the
//! file's frames and sound; the keys resolve frame ids; a seek starts at the IDR picture the keys name.

use eventfull_core::FrameType;
use eventfull_ffmpeg::{MediaSource, Next, PacketKind, PacketSource};
use eventfull_packets::{Keys, TrackFile, find_frame};
use eventfull_time::Tick;

use crate::common::{self, Given};

#[test]
fn packets_read_from_the_tape_are_the_demuxers() {
    let dir = tempfile::tempdir().expect("scratch");
    for name in ["rec.ts", "rec.mp4"] {
        let path = common::write(dir.path(), name, &common::recording());
        let store = common::store(&dir.path().join(name.replace('.', "-")));
        let run = common::taped(&store, &path, common::options(16, 4));
        let want = common::given(&mut common::demuxed(&path).source());
        let got = common::given(&mut common::tape(&store, run));
        let streams = |g: &std::collections::BTreeMap<usize, Vec<Given>>| g.keys().copied().collect::<Vec<_>>();
        assert_eq!(streams(&got), streams(&want), "{name}: the video and the sound");
        for (stream, packets) in &want {
            assert!(packets.len() > 10, "{name}: packets of stream {stream}");
            assert_eq!(&got[stream], packets, "{name}: stream {stream}");
        }
    }
}

#[test]
fn the_tape_decodes_to_the_files_frames_and_sound() {
    let dir = tempfile::tempdir().expect("scratch");
    for name in ["rec.ts", "rec.mp4"] {
        let path = common::write(dir.path(), name, &common::recording());
        let store = common::store(&dir.path().join(name.replace('.', "-")));
        let run = common::taped(&store, &path, common::options(16, 4));
        let (frames, sound) = common::decode(MediaSource::File(path.clone()));
        let (got_frames, got_sound) = common::decode(MediaSource::Packets(Box::new(common::tape(&store, run))));
        assert_eq!(got_frames.len(), frames.len(), "{name}");
        assert!(got_frames == frames, "{name}: the frames bit for bit");
        assert_ne!(sound.len(), 0, "{name}: the tape's sound decodes");
        assert!(got_sound == sound, "{name}: the sound sample for sample");
    }
}

#[test]
fn the_keys_resolve_every_frame_id_to_its_item() {
    let dir = tempfile::tempdir().expect("scratch");
    // closed GOP by default: every GOP's keyframe is an IDR picture, in MPEG-TS and in MP4 alike
    for name in ["rec.ts", "rec.mp4"] {
        let path = common::write(dir.path(), name, &common::recording());
        let store = common::store(&dir.path().join(name.replace('.', "-")));
        let run = common::taped(&store, &path, common::options(16, 4));
        let (video, _) = common::defs();
        let keys = Keys::read(&store, run, video.keys_id().expect("a keys track")).expect("keys");
        let mut file = TrackFile::open(&store, run, video.packets_id()).expect("the track");
        let mut frames = 0;
        let mut idr = Vec::new();
        for item in 0..file.items() {
            let p = file.item(item).expect("read").expect("sealed");
            let packet = p.packet().expect("a packet");
            if packet.frame_type == FrameType::Idr {
                idr.push(item);
            }
            let frame = packet.frame.expect("a pts");
            assert_eq!(find_frame(&mut file, &keys, frame).expect("find"), Some(item), "{name}: frame at {}", frame.0);
            frames += 1;
        }
        assert_eq!(frames, 120, "{name}: four seconds at 30 fps");
        let keyed: Vec<u64> = keys.all().iter().filter(|k| k.key.frame_type == FrameType::Idr).map(|k| k.key.item).collect();
        assert_eq!(keyed, idr, "{name}: a key per IDR picture");
        assert_eq!(idr.len(), 4, "{name}: one IDR picture a second, every GOP closed");
        assert!(keys.all().iter().all(|k| k.key.run == run));
        assert_eq!(find_frame(&mut file, &keys, Tick(1)).expect("find"), None, "{name}: no frame shows at 1 ns");
    }
}

#[test]
fn a_seek_starts_the_video_at_the_idr_picture_at_or_before_the_tick() {
    let dir = tempfile::tempdir().expect("scratch");
    // a resume from any of the recording's 4 keys, not only its first, lands on a real IDR picture
    for name in ["rec.ts", "rec.mp4"] {
        let path = common::write(dir.path(), name, &common::recording());
        let store = common::store(&dir.path().join(name.replace('.', "-")));
        let run = common::taped(&store, &path, common::options(16, 4));
        let mut tape = common::tape(&store, run);
        let video = tape.streams().iter().find(|s| s.kind == PacketKind::Video).expect("a video stream").index;
        let tb = tape.streams().iter().find(|s| s.index == video).expect("video").time_base;
        let origin = tape.origin_ns();
        for second in [0, 1, 2, 3] {
            let at = Tick(second * 1_000_000_000 + 400_000_000);
            tape.seek(at).expect("seek");
            let first = loop {
                match tape.next().expect("next") {
                    Next::Packet(p) if p.stream == video => break p,
                    Next::Packet(_) | Next::Params(_) => {}
                    other => panic!("{name}: a video packet after a seek, not {other:?}"),
                }
            };
            assert!(first.keyframe, "{name}: a seek to {at:?} starts at a keyframe");
            let pts = first.pts.expect("a pts");
            let shown = i128::from(pts) * i128::from(tb.num) * 1_000_000_000 / i128::from(tb.den) - origin;
            assert!(
                shown <= i128::from(at.0) && shown > i128::from(at.0) - 1_000_000_000,
                "{name} {second}: the IDR picture before, at {shown}"
            );
        }
    }
}

/// Each packet's bytes lie in a mapping of a file of the project: the decoder reads them where the stream file holds
/// them.
#[cfg(target_os = "linux")]
#[test]
fn a_packet_is_given_without_a_copy_of_its_bytes() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = common::write(dir.path(), "rec.ts", &common::recording());
    let project = dir.path().join("project");
    let store = common::store(&project);
    let run = common::taped(&store, &path, common::options(16, 4));
    let mut tape = common::tape(&store, run);
    let mut given = 0;
    loop {
        match tape.next().expect("next") {
            Next::Packet(p) => {
                let bytes: &[u8] = &p.bytes;
                let file = mapped_file(bytes).unwrap_or_else(|| panic!("packet {given} of {} bytes lies in no mapped file", bytes.len()));
                assert!(file.starts_with(&project), "packet {given} lies in {}, not a file of the project", file.display());
                given += 1;
            }
            Next::Params(_) => {}
            Next::Pending => panic!("a closed run is not pending"),
            Next::End => break,
        }
    }
    assert!(given > 100, "packets given: {given}");
}

/// The file mapped where `bytes` lie, from this process's mappings.
#[cfg(target_os = "linux")]
fn mapped_file(bytes: &[u8]) -> Option<std::path::PathBuf> {
    let maps = std::fs::read_to_string("/proc/self/maps").expect("this process's mappings");
    let from = bytes.as_ptr() as usize;
    let to = from + bytes.len();
    maps.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        let (start, end) = fields.next()?.split_once('-')?;
        let (start, end) = (usize::from_str_radix(start, 16).ok()?, usize::from_str_radix(end, 16).ok()?);
        let path = fields.nth(4)?;
        (start <= from && to <= end && path.starts_with('/')).then(|| std::path::PathBuf::from(path))
    })
}

/// An overlay reads its base's packet tracks from the base's stream files: the packets are the demuxer's (CORE-159).
#[test]
fn an_overlay_reads_its_bases_packets_from_the_bases_stream_files() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = common::write(dir.path(), "rec.ts", &common::recording());
    let run = {
        let base = common::store(&dir.path().join("base"));
        common::taped(&base, &path, common::options(16, 4))
    };
    let base = std::sync::Arc::new(
        eventfull_store::Store::open_read(
            &dir.path().join("base").join("project.wwp"),
            eventfull_store::StoreOptions::deterministic(),
            eventfull_store::Follow::OnRefresh,
        )
        .expect("the base opens to read"),
    );
    std::fs::create_dir_all(dir.path().join("overlay")).expect("the overlay's folder");
    let overlay = std::sync::Arc::new(
        eventfull_store::Store::open_on(
            &dir.path().join("overlay").join("project.wwp"),
            eventfull_store::StoreOptions::deterministic(),
            base,
        )
        .expect("the overlay opens on its base"),
    );
    assert_eq!(
        overlay.project().data_in(run),
        Some(overlay.project().base().expect("a base")),
        "the run is the base's"
    );
    let want = common::given(&mut common::demuxed(&path).source());
    let got = common::given(&mut common::tape(&overlay, run));
    assert_eq!(got, want, "the base's packets, read through the overlay");
}
