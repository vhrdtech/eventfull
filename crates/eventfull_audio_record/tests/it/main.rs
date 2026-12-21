//! Recordings of the fake source's streams, read back against what the source delivered.

mod formats;
mod gaps;
mod host_map;
mod other_runs;
mod project;
mod routes;

use std::time::Duration;

use eventfull_audio_in::Container;
use eventfull_audio_in::{
    AudioInput, BlockMark, CaptureStream, Captured, EventOwned, FakeEndpoint, FakeInput, FakeStep, Format, Period, SourceOwned, UMC202HD_ID,
};
use eventfull_audio_record::{Recorder, RecorderOptions, Recording};
use eventfull_core::RunId;
use eventfull_store::{MemoryBound, RunOptions, Store, StoreOptions};

/// What the UMC202HD delivers at 96 kHz.
const FORMAT: Format = Format::int(96_000, 2, Container::bounded(32), 24).with_mask(0x3);

/// What a stream delivered, kept beside its recording.
#[derive(Debug, Default)]
struct Delivered {
    samples: Vec<u8>,
    marks: Vec<BlockMark>,
    events: Vec<EventOwned>,
}

fn memory() -> Store {
    Store::memory(StoreOptions::deterministic(), MemoryBound::default()).expect("a memory store")
}

/// An endpoint whose device goes away instead of delivering block `blocks`.
fn device(blocks: u64, steps: &[(u64, FakeStep)]) -> FakeEndpoint {
    let endpoint = steps.iter().fold(FakeEndpoint::umc202hd(), |e, (block, step)| e.with_step(*block, *step));
    endpoint.with_step(blocks, FakeStep::Gone)
}

/// Opens `endpoint` at `format`, with its source.
fn open(endpoint: FakeEndpoint, format: Format) -> (impl CaptureStream, SourceOwned) {
    let input = FakeInput::new(endpoint);
    let stream = input.open(UMC202HD_ID, format, Period::Default).expect("opens");
    let listed = input.endpoints().expect("lists").remove(0);
    let source = SourceOwned::new(stream.info().clone(), listed, input.state(UMC202HD_ID).expect("a state"), "gain at 12 o'clock");
    (stream, source)
}

/// Records `endpoint` at `format` until it goes away.
fn record(store: &Store, endpoint: FakeEndpoint, format: Format) -> (RunId, Delivered) {
    let (mut stream, source) = open(endpoint, format);
    let mut recorder = Recorder::begin(store, &source, RecorderOptions::new(RunOptions::deterministic(), 1)).expect("begins");
    let mut delivered = Delivered::default();
    stream.start().expect("starts");
    while !recorder.stopped() {
        let captured = stream.next(Duration::ZERO).expect("delivers").expect("the fake never waits");
        recorder.take(&captured).expect("records");
        match captured {
            Captured::Block(block) => {
                delivered.samples.extend_from_slice(block.samples.as_slice());
                delivered.marks.push(BlockMark::from(&block));
            }
            Captured::Event(event) => delivered.events.push(event),
        }
    }
    (recorder.finish().expect("closes").run, delivered)
}

/// The recording's samples, its chunks checked to follow one another.
fn samples(recording: &Recording) -> Vec<u8> {
    let mut out = Vec::new();
    let frame = recording.source().stream.format.frame_bytes();
    recording
        .samples(None, |first, bytes| {
            assert_eq!(first, (out.len() / frame) as u64, "chunks follow one another");
            out.extend_from_slice(bytes);
        })
        .expect("reads");
    out
}

/// Checks that everything `delivered` is in the recording, and nothing else.
fn assert_holds(recording: &Recording, delivered: &Delivered) {
    assert!(samples(recording) == delivered.samples, "the samples differ from the device's");
    let marks: Vec<BlockMark> = recording.blocks(None).expect("reads").into_iter().map(|b| b.item).collect();
    assert_eq!(marks, delivered.marks);
    let events: Vec<EventOwned> = recording.events(None).expect("reads").into_iter().map(|e| e.item).collect();
    assert_eq!(events, delivered.events);
}
