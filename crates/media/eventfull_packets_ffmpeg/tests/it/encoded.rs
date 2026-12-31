//! An encoder's packets onto a packet track: they read back as the encoder gave them, keyed at its keyframes, and
//! decode to a frame at each packet's pts: the frame's id.

use std::num::NonZeroU32;
use std::sync::atomic::AtomicBool;

use eventfull_core::FrameType;
use eventfull_ffmpeg::{
    EncodeSize, EncodedPacket, EncodedStream, FfmpegError, MediaSource, PacketOut, Pump, PumpOptions, VideoEncoder, VideoEncoderOptions,
    VideoOptions,
};
use eventfull_packets::{KEYS, Keys, PACKETS, PacketWriter};
use eventfull_packets_ffmpeg::{EncodedTape, TapePackets};
use eventfull_picture::{HwDecode, Step};
use eventfull_store::CloseAs;
use eventfull_time::Tick;

use crate::common::{self, Given};

/// An encoder's packets as it gave them: its pts on the media clock, keyframe and bytes.
#[derive(Debug, Default)]
struct Kept {
    packets: Vec<(Tick, bool, Vec<u8>)>,
}

impl PacketOut for Kept {
    fn stream(&mut self, _stream: &EncodedStream<'_>) -> Result<(), FfmpegError> {
        Ok(())
    }

    fn packet(&mut self, p: &EncodedPacket<'_>) -> Result<(), FfmpegError> {
        let tb = p.time_base();
        let pts = p.pts().expect("an encoder's pts");
        let at = i128::from(pts) * i128::from(tb.num) * 1_000_000_000 / i128::from(tb.den);
        self.packets.push((Tick(i64::try_from(at).expect("in range")), p.keyframe(), p.data().to_vec()));
        Ok(())
    }
}

/// x264 on one thread, deterministic, with B-frames: a keyframe every 15 frames, 160 pixels wide.
fn x264() -> VideoEncoderOptions {
    VideoEncoderOptions {
        encoder: "libx264".to_owned(),
        options: vec![("preset".to_owned(), "veryfast".to_owned()), ("threads".to_owned(), "1".to_owned())],
        size: EncodeSize::Width(NonZeroU32::new(160).expect("a width")),
        step: Step::Every,
        gop: NonZeroU32::new(15),
        restart: None,
    }
}

#[test]
fn an_encoders_packets_read_back_as_it_gave_them() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = common::write(dir.path(), "rec.ts", &common::recording());
    let store = common::store(dir.path());
    let mut w = common::begin(&store, common::options(16, 4));
    let (video, _) = common::defs();
    let packets = w.add_events_track_with(&video.packets, PACKETS).expect("the packet track");
    let keys = video.keys.as_ref().map(|k| w.add_events_track_with(k, KEYS).expect("the keys track"));
    let mut taped = VideoEncoder::new(x264(), EncodedTape::new(PacketWriter::new(w.id(), packets, keys))).expect("an encoder");
    let mut kept = VideoEncoder::new(x264(), Kept::default()).expect("an encoder");
    let options = PumpOptions {
        video: Some(VideoOptions::only(HwDecode::Software)),
        sound: false,
    };
    Pump::open(&path, options)
        .expect("open")
        .run(&mut [], &mut [&mut taped, &mut kept], &AtomicBool::new(false))
        .expect("encode");
    drop(taped);
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    let kept = kept.into_out().packets;
    assert_eq!(kept.len(), 120, "a packet per frame");

    let source = || TapePackets::open(std::sync::Arc::clone(&store), run, &[common::ids(&video)]).expect("open the tape");
    let given = common::given(&mut source());
    let got: Vec<(bool, Vec<u8>)> = given
        .values()
        .flatten()
        .filter_map(|g| match g {
            Given::Packet { bytes, keyframe, .. } => Some((*keyframe, bytes.clone())),
            Given::Params(_) => None,
        })
        .collect();
    let want: Vec<(bool, Vec<u8>)> = kept.iter().map(|(_, k, b)| (*k, b.clone())).collect();
    assert!(got == want, "the encoder's packets in its order, bit for bit");

    let keys = Keys::read(&store, run, video.keys_id().expect("a keys track")).expect("keys");
    let keyframes: Vec<Tick> = kept.iter().filter(|(_, k, _)| *k).map(|(t, _, _)| *t).collect();
    assert_eq!(keys.all().iter().map(|k| k.at).collect::<Vec<_>>(), keyframes, "a key per keyframe, where it shows");
    assert!(
        keys.all().iter().all(|k| k.key.frame_type == FrameType::Idr),
        "an encoder's keyframes start closed groups"
    );

    let (frames, _) = common::decode(MediaSource::Packets(Box::new(source())));
    let mut starts: Vec<Tick> = kept.iter().map(|(t, _, _)| *t).collect();
    starts.sort();
    assert_eq!(frames.iter().map(|(t, _)| *t).collect::<Vec<_>>(), starts, "a frame at each pts: its id");
}
