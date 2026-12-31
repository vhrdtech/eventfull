//! Tests only: an honest module that is called from a menu, one that breaks the contract, and the body of a fuzz target (MOD-31).
#![forbid(unsafe_code)]

mod honest;
mod hostile;
mod untrusted;

use eventfull_module_api::{Effect, EntryOwned, PlaceOwned, RunsOwned};

pub use honest::{EraseSettings, honest};
pub use hostile::{Hostile, run_hostile};
pub use untrusted::{Answers, answers};

/// A menu entry `name` at `place` that runs the call of the same name.
fn entry(name: &str, place: PlaceOwned, effect: Effect) -> EntryOwned {
    EntryOwned {
        id: name.into(),
        label: name.into(),
        help: "Does one thing for a test.".into(),
        places: vec![place],
        group: 0,
        runs: RunsOwned::Call { name: name.into(), effect },
    }
}
