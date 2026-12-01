//! Tests only: a store's operations as data ([Op]), a naive model of what they leave ([Model]), and [check], which
//! applies them to a store kept in memory and to a store of a project file and compares what each reads with the
//! model.
//!
//! The property test (`tests/it/model.rs`) makes random operations; the fuzz target `store-ops` (`fuzz/`) makes them
//! from bytes with [decode], and its corpus (`seeds/`) replays in `tests/it/seeds.rs`.

mod drive;
mod model;
mod ops;

pub use drive::{Backing, Mismatch};
pub use model::{Applied, Item, Model, RunModel};
pub use ops::{OPS_MAX, Op, PAYLOAD_BYTES_MAX, RUNS_MAX, TRACKS_MAX, decode, encode};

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
    file.apply(&Applied::Read, &model)
}
