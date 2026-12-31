//! The frame index of a recording's packet track is the one a scan of its packets gives (TL-125).

use std::sync::Arc;

use eventfull_packets::synth;
use eventfull_packets::{Keys, TapeFrames, TrackFile};
use eventfull_picture::FrameIndex;

use crate::common;

#[test]
fn a_recording_on_tape_gives_the_scans_index() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = common::write(dir.path(), "rec.ts", &common::recording());
    let store = common::store(&dir.path().join("project"));
    let run = common::taped(&store, &path, common::options(16, 4));
    let (video, _) = common::defs();
    let keys = Keys::read(&store, run, video.keys_id().expect("a keys track")).expect("the keys");
    let anchored = keys.all().iter().filter(|k| k.key.ordinal.is_some()).count();
    assert!(anchored + 1 >= keys.all().len(), "keys with an ordinal: {anchored} of {}", keys.all().len());
    assert!(keys.all().len() > 1, "more groups than one");

    let index = TapeFrames::open(Arc::clone(&store), run, common::ids(&video)).expect("open the index");
    let mut file = TrackFile::open(&store, run, video.packets_id()).expect("the track");
    let scan = synth::scan(&mut file, true).expect("the scan");
    assert_eq!(index.len(), scan.len(), "frames");
    // the last first: each frame is asked before the group ahead of it was read
    for o in (0..scan.len()).rev() {
        let frame = scan.frame(o).expect("a frame of the scan");
        assert_eq!(index.frame(o), Some(frame), "frame {o}");
        assert_eq!(index.ordinal_at(frame.span.start()), Some(o), "the frame at its start");
    }
    assert_eq!(index.frame(scan.len()), None, "past the last frame");
    assert!(index.fault().is_none(), "{:?}", index.fault());
}
