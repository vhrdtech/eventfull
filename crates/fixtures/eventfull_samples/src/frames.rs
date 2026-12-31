//! An events track of [bundled] frames on the 1 ns host clock, for the producers over decoded frames.
//!
//! Standard IDs walk 0x0f0 to 0x12f; every seventh frame has an extended ID, every eleventh is a remote frame and every
//! 50th payload does not decode. The run carries the type's bundle.

use std::path::Path;

use eventfull_core::{Ends, EventsDef, RunId, TrackId};
use eventfull_store::{CloseAs, EventsWriter, ReadMode, RunOptions, RunReader, Store, StoreOptions, StoreWriter};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use ww_tape::{ClockNum, DimensionOwned, ItemsOwned, TrackDefOwned, TrackKey, TrackKindOwned, TrackNum, TrackRepeat};

use crate::SampleError;
use eventfull_datagen::bundled::{self, HASH, Id, Msg};

/// Frames [frames] makes.
pub const FRAMES: usize = 300;

/// A frame as written and read back: start, end, flags, payload.
pub type Frame = (i64, i64, u32, Vec<u8>);

/// The frames track on clock `clock` of its run: spans with flags, of [bundled::type_ref] items, on bus `can0`.
pub fn frames_def(clock: u32) -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(1),
        key: TrackKey(0xca),
        clock: ClockNum::new(clock),
        dimensions: vec![DimensionOwned { name: "bus".into(), value: "can0".into() }],
        items: ItemsOwned::ShrinkWrap(bundled::type_ref()),
        label: "can0 frames".into(),
        repeat: TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: true }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// The [FRAMES] frames, about 250 µs apart from 1 ms on.
///
/// # Panics
///
/// Never: the frames' indices and the IDs' parts fit their types.
pub fn frames() -> Result<Vec<Frame>, SampleError> {
    (0..FRAMES)
        .map(|i| {
            let n = u32::try_from(i).expect("FRAMES fits a u32");
            let id = match i {
                _ if i % 11 == 10 => Id::Remote { len: u8::try_from(n % 8).expect("under 8") },
                _ if i % 7 == 6 => Id::Extended(0x100 + n % 0x20),
                _ => Id::Standard(0x0f0 + u16::try_from(n * 13 % 0x40).expect("under 0x40")),
            };
            #[expect(clippy::cast_precision_loss, reason = "a level of a frame's index")]
            let payload = if i % 50 == 49 {
                vec![0xff]
            } else {
                Msg { id, level: n as f32 }.to_ww_bytes_owned().map_err(SampleError::Bytes)?
            };
            let start = 1_000_000 + i64::from(n) * 250_000 + i64::from(n * 7 % 13) * 1_000;
            Ok((start, start + 120_000, n % 4, payload))
        })
        .collect()
}

/// The input run of [frames].
pub struct FramesInput {
    /// Its run.
    pub id: RunId,
    /// Its frames track.
    pub track: TrackId,
    /// The frames it holds once written.
    pub frames: Vec<Frame>,
}

/// Begin the input run in `store`, carrying the type's bundle, with its frames track: the run, the track's writer,
/// and the input with the frames to push.
pub fn begin(store: &Store) -> Result<(StoreWriter, EventsWriter, FramesInput), SampleError> {
    begin_as(store, &crate::record(), "can0")
}

/// [begin] beside the runs of a [SampleStore](crate::store::SampleStore): another run, its frames those of the bus `bus`.
///
/// # Errors
///
/// The store refused.
pub fn begin_beside(store: &Store, bus: &str) -> Result<(StoreWriter, EventsWriter, FramesInput), SampleError> {
    let mut record = crate::record();
    record.producer.git_sha = bus.to_owned();
    begin_as(store, &record, bus)
}

fn begin_as(
    store: &Store,
    record: &eventfull_core::RunRecordOwned,
    bus: &str,
) -> Result<(StoreWriter, EventsWriter, FramesInput), SampleError> {
    let mut options = RunOptions::deterministic();
    options.bundles.push((HASH.to_vec(), bundled::bundle()));
    let mut w = store.begin_run(record, options)?;
    let c = w.add_clock(&crate::ns_clock()?)?;
    let mut def = frames_def(c);
    def.label = format!("{bus} frames");
    def.dimensions = vec![DimensionOwned { name: "bus".into(), value: bus.into() }];
    let e = w.add_events_track(&def)?;
    let input = FramesInput {
        id: w.id(),
        track: eventfull_store::describe::track_def_id(&def),
        frames: frames()?,
    };
    Ok((w, e, input))
}

/// Push `frames` to `e`.
pub fn push(e: &mut EventsWriter, frames: &[Frame]) -> Result<(), SampleError> {
    for (start, end, flags, payload) in frames {
        e.push(Tick(*start), Tick(*end), *flags, payload)?;
    }
    Ok(())
}

/// A deterministic store at `path` holding the closed input.
pub fn closed(path: &Path) -> Result<(Store, FramesInput), SampleError> {
    let store = Store::open(path, StoreOptions::deterministic())?;
    let (mut w, mut e, input) = begin(&store)?;
    push(&mut e, &input.frames)?;
    drop(e);
    w.close(CloseAs::Closed)?;
    Ok((store, input))
}

/// The items of events track `track` of run `run` in the project at `path`, read back.
pub fn read_back(path: &Path, run: RunId, track: TrackId) -> Result<Vec<Frame>, SampleError> {
    let reader = RunReader::open(path, run, ReadMode::Prefix)?;
    let chain = reader.chain_of(track);
    let end = chain.sealed_end(track)?.items;
    let reads = chain.event_reads(track)?;
    reads
        .iter_items(0..end)
        .map(|i| i.map(|i| (i.start, i.end, i.flags, i.payload)).map_err(SampleError::Store))
        .collect()
}
