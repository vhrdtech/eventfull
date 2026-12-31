//! A caller's own [PacketSource] over [TapePackets]: a source that adds to a run's packets, decoded as the run itself.

use std::sync::Arc;
use std::time::Duration;

use eventfull_ffmpeg::{MediaSource, Next, PacketSource, SourceError, StreamParams};
use eventfull_packets_ffmpeg::TapePackets;
use eventfull_time::{Tick, Ticks};

use crate::common;

/// An app's source: a tape under a name of its own, its packets passed on.
struct Named {
    tape: TapePackets,
    name: String,
}

impl PacketSource for Named {
    fn streams(&self) -> &[StreamParams] {
        self.tape.streams()
    }

    fn origin_ns(&self) -> i128 {
        self.tape.origin_ns()
    }

    fn length(&self) -> Option<Ticks> {
        self.tape.length()
    }

    fn seek(&mut self, at: Tick) -> Result<(), SourceError> {
        self.tape.seek(at)
    }

    fn next(&mut self) -> Result<Next, SourceError> {
        self.tape.next()
    }

    fn wait(&mut self, max: Duration) -> Result<(), SourceError> {
        self.tape.wait(max)
    }

    fn name(&self) -> String {
        self.name.clone()
    }
}

#[test]
fn a_tape_inside_a_callers_own_source_decodes_as_itself() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = common::write(dir.path(), "rec.ts", &common::recording());
    let store = common::store(&dir.path().join("store"));
    let run = common::taped(&store, &path, common::options(16, 4));
    let (video, audio) = common::defs();
    let named = || Named {
        tape: TapePackets::open(Arc::clone(&store), run, &[common::ids(&video), common::ids(&audio)]).expect("open the tape"),
        name: "camera 1".to_owned(),
    };
    assert_eq!(common::given(&mut named()), common::given(&mut common::tape(&store, run)), "the same packets");
    let (frames, sound) = common::decode(MediaSource::Packets(Box::new(named())));
    let (want_frames, want_sound) = common::decode(MediaSource::Packets(Box::new(common::tape(&store, run))));
    assert_ne!(frames.len(), 0, "frames decode");
    assert!(frames == want_frames, "the frames bit for bit");
    assert!(sound == want_sound, "the sound sample for sample");
}
