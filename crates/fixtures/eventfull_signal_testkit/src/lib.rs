//! What signals are tested with (CORE-274): a naive [Model], the promises of `SignalRead` as tests, and a comparison of
//! every answer with the model's. For tests only: it panics where a test should fail.
//!
//! A test writes a [Maker] for the signal it checks and calls [signal_promises!](crate::signal_promises).
#![forbid(unsafe_code)]
#![expect(
    clippy::indexing_slicing,
    clippy::cast_possible_wrap,
    reason = "a helper of a test indexes and counts what it built, a few dozen ticks; a wrong one is a failed test"
)]

mod check;
mod makers;
mod mapped;
mod model;
pub mod promises;
mod random;

pub use check::{check_growing, check_signal, steps_of};
pub use makers::{JoinedMaker, Maker, MemoryMaker, memory};
pub use mapped::map_model;
pub use model::{Event, Model, Slot, Value, value};
pub use random::{Random, Shape};

/// The promises of `SignalRead` as tests over the signals of a [Maker], each under its own name, and the comparison
/// with the model over random signals.
#[macro_export]
macro_rules! signal_promises {
    ($maker:expr) => {
        $crate::signal_promises! { @tests $maker,
            last_merges_one_tick_only
            level_before_a_tick_is_delivered
            start_and_gap_say_no_level_before
            level_after_gap_is_no_edge
            joined_gap_is_the_union
            joined_known_to_is_the_least
            joined_refuses_two_clocks
            pick_drops_other_wires
            samples_and_changes_read_alike
            random_signals_read_as_the_model
        }
    };
    (@tests $maker:expr, $($name:ident)*) => {
        $(
            #[test]
            fn $name() {
                $crate::promises::$name(&$maker);
            }
        )*
    };
}
