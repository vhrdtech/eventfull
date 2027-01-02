//! Tests only: a store's operations as data ([Op]), a naive model of what they leave ([Model]), and [check], which
//! applies them to a store kept in memory and to a store of a project file and compares what each reads with the
//! model.
//!
//! The property test (`tests/it/model.rs`) makes random operations; the fuzz target `store-ops` (`fuzz/`) makes them
//! from bytes with [decode], and its corpus (`seeds/`) replays in `tests/it/seeds.rs`.
//!
//! Unsaved runs (CORE-188) have their own: [UnsavedOp], [check_unsaved] against the same runs written saved, the
//! property test `tests/it/unsaved.rs`, the fuzz target `unsaved-ops` and its corpus `seeds-unsaved/`.
//!
//! Comments on the clocks of runs that go and come back (CORE-235) have [MarkOp] and [check_marks], the property test
//! `tests/it/marks.rs`, the fuzz target `mark-ops` and its corpus `seeds-marks/`.
//!
//! Puts prepared, shown and hidden by one entry (CORE-259) have [ShowOp] and [check_shows], the property test
//! `tests/it/shows.rs`, the fuzz target `show-ops` and its corpus `seeds-shows/`.
//!
//! A memory store that drops its oldest pieces and is then saved by a spill has [DroppingOp] and [check_dropping],
//! and the property test `tests/it/dropping.rs`.
//!
//! Keep rules of a track being written (CORE-277) have [KeepOp] and [check_keeps], and the property test
//! `tests/it/keeps.rs`; a rule at work on a track has [WindowOp] and [check_windows], and `tests/it/windows.rs`.
//!
//! The items of several lanes with a stamp each (CORE-288) have [LaneOp] and [check_lanes], and the property test
//! `tests/it/lanes.rs`; [check], [check_shows] and [check_windows] ask for them too.
//!
//! A bank of digital signals (CORE-284) has [BankOp] and [check_banks], and the property test `tests/it/banks.rs`.

mod banks;
mod drive;
mod dropping;
mod joined;
mod keeps;
mod lanes;
mod layers;
mod marks;
mod model;
mod ops;
mod shows;
mod unsaved;
mod windows;

pub use banks::{BANK_SIGNALS, BankOp, BanksMismatch, BanksSeen, Said, check_banks, check_banks_seen};
pub use drive::{Backing, Mismatch};
pub use dropping::{
    DROPPING_OPS_MAX, DROPPING_TRACKS, DroppingMismatch, DroppingOp, DroppingSeen, check_dropping, decode_dropping, encode_dropping,
};
pub use keeps::{HoleLook, KEEP_ITEMS, KEEP_OPS_MAX, KeepLook, KeepOp, KeepsMismatch, KeepsSeen, check_keeps, decode_keeps, encode_keeps};
pub use lanes::{LANE_OPS_MAX, LANE_RUNS_MAX, LANE_TRACKS, LaneOp, LanesMismatch, LanesSeen, check_lanes};
pub use layers::{LAYER_TRACKS, LayerOp, LayersDiffer, LayersMismatch, LayersSeen, check_layers};
pub use marks::{MARK_OPS_MAX, MARK_RUNS, MarkMoved, MarkOp, MarksMismatch, MarksSeen, Written, check_marks, decode_marks, encode_marks};
pub use model::{Applied, Item, Model, RunModel};
pub use ops::{OPS_MAX, Op, PAYLOAD_BYTES_MAX, RUNS_MAX, TRACKS_MAX, decode, encode};
pub use shows::{Change, Look, PutAs, SHOW_OPS_MAX, SHOW_RUNS, ShowOp, ShowsMismatch, ShowsSeen, check_shows, decode_shows, encode_shows};
pub use unsaved::{
    PUSH_ITEMS_MAX, UNSAVED_OPS_MAX, UNSAVED_RUNS_MAX, UNSAVED_TRACKS, UnsavedMismatch, UnsavedOp, UnsavedSeen, check_unsaved,
    decode_unsaved, encode_unsaved,
};
pub use windows::{JUDGES, KeptMax, WINDOW_PUSH_MAX, WaitMax, WindowMismatch, WindowOp, WindowsSeen, check_windows};

/// Apply `ops` to the model, a memory store and a file store in step, each operation to all three; the first read
/// or call where a store differs from the model.
pub fn check(ops: &[Op]) -> Result<(), Mismatch> {
    let mut model = Model::default();
    let mut memory = drive::Driver::new(Backing::Memory)?;
    let mut file = drive::Driver::new(Backing::File)?;
    for op in ops {
        let Some(applied) = model.apply(op) else { continue };
        file.apply(&applied, &model)?;
        memory.apply(&applied, &model)?;
    }
    // what the sequence left, read at its end as well
    memory.apply(&Applied::Read, &model)?;
    file.apply(&Applied::Read, &model)?;
    memory.check_state()?;
    file.check_state()
}
