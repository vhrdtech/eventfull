//! Marks that name their callsite by an id, the names in a track of their run (TL-90): the shape of a tracer whose
//! ids are per process, so two runs use the same id for other callsites.
//!
//! [write_run] writes a run of two tracks: [CALLSITES], an item per callsite ([callsite] reads it), and [MARKS],
//! marks of type [mark_type] whose payload is one byte, a callsite's id. [write_runs] writes two such runs, ids 1 and 2
//! named [NAMES] in each.

use eventfull_core::{ClockSpan, Ends, EventsDef, RunId};
use eventfull_store::describe::track_def_id;
use eventfull_store::{Aborted, CloseAs, RunOptions, Store};
use eventfull_time::{Tick, TickSpan};
use ww_tape::{DimensionOwned, ItemsOwned, TrackDefOwned, TrackKindOwned, TypeRefOwned};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::{HOST, SampleError, ns_clock, record};

/// The label of a run's track of callsite names.
pub const CALLSITES: &str = "trace.callsites";
/// The label of a run's track of marks.
pub const MARKS: &str = "trace.marks";
/// Ticks from one mark to the next.
pub const MARK_STEP: i64 = 10;
/// The callsite ids of a run's marks, in order.
pub const MARK_IDS: [u8; 3] = [1, 2, 1];
/// The names of callsite ids 1 and 2 in each run of [write_runs].
pub const NAMES: [[&str; 2]; 2] = [["connect", "send"], ["parse", "flush"]];
/// The tick of the second run's first mark in [write_runs]; the first run's is 0.
pub const SECOND_FROM: i64 = 100;

/// The type of a mark: one byte, its callsite's id.
pub fn mark_type() -> TypeRefOwned {
    TypeRefOwned {
        bundle: Vec::new(),
        krate: FullVersionOwned::new("trace".into(), VersionOwned::new(1, 0, 0)),
        path: "Mark".into(),
        wire: Some(ww_tape::WireVersion::new(1, 0)),
    }
}

/// A callsite's item: its id and its name; None for one without an id or whose name is not UTF-8.
pub fn callsite(payload: &[u8]) -> Option<(u8, &str)> {
    let (id, name) = payload.split_first()?;
    Some((*id, core::str::from_utf8(name).ok()?))
}

/// Events track number `number`, labelled `label`, on clock number `clock`, its items `items`.
fn track((number, label): (u32, &str), clock: u32, items: ItemsOwned) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(number),
        key: ww_tape::track_key(0x10c5, &[ww_tape::Segment::Name(label)]),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: vec![DimensionOwned { name: "track".into(), value: label.into() }],
        items,
        label: label.into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef { ends: Ends::Instants, flags: false }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// Writes a closed run of callsites and marks into `store`, put on the timeline from tick `from`.
///
/// The run is on the 1 ns clock. It names callsite ids 1 and up `names` at tick `from`, and holds marks of
/// [MARK_IDS] from `from`, [MARK_STEP] apart. It is put on the timeline over [SECOND_FROM] ticks. Its producer is
/// `trace` and its nonce `from`'s bits, so it differs from the samples' other runs and from runs of other ticks.
///
/// # Errors
///
/// The store refused the run.
pub fn write_run(store: &Store, names: &[&str], from: i64) -> Result<RunId, SampleError> {
    let options = RunOptions { nonce: from.cast_unsigned(), ..RunOptions::deterministic() };
    let mut trace = record();
    "trace".clone_into(&mut trace.producer.id);
    let mut w = store.begin_run(&trace, options)?;
    let clock = w.add_clock(&ns_clock()?)?;
    let defs = [
        track((1, CALLSITES), clock, ItemsOwned::RawBytes),
        track((2, MARKS), clock, ItemsOwned::ShrinkWrap(mark_type())),
    ];
    let mut sites = w.add_events_track(&defs[0])?;
    for (id, name) in (1u8..).zip(names) {
        let mut item = vec![id];
        item.extend_from_slice(name.as_bytes());
        sites.push(Tick(from), Tick(from), 0, &item)?;
    }
    drop(sites);
    let mut marks = w.add_events_track(&defs[1])?;
    let mut t = from;
    for id in MARK_IDS {
        marks.push(Tick(t), Tick(t), 0, &[id])?;
        t += MARK_STEP;
    }
    drop(marks);
    let run = w.close(CloseAs::Closed)?.id;
    let span = TickSpan::new(Tick(from), Tick(from + SECOND_FROM)).ok_or(SampleError::Empty)?;
    store.put(run, &defs.each_ref().map(track_def_id), Some(ClockSpan { clock: HOST, span }), Aborted::Refuse)?;
    Ok(run)
}

/// Writes the two runs of [SampleStore::with_callsites](crate::store::SampleStore::with_callsites) into `store`: the
/// first naming ids 1 and 2 `NAMES[0]` from tick 0, the second `NAMES[1]` from [SECOND_FROM].
///
/// # Errors
///
/// The store refused a run.
pub fn write_runs(store: &Store) -> Result<[RunId; 2], SampleError> {
    Ok([write_run(store, &NAMES[0], 0)?, write_run(store, &NAMES[1], SECOND_FROM)?])
}
