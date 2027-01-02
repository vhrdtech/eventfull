//! What every source of a window promises, as tests over a made-up project in memory. For tests only: it panics where a
//! test should fail.
//!
//! A test writes a [Maker] for the source it checks and calls [source_promises!](crate::source_promises).
#![forbid(unsafe_code)]
#![expect(
    clippy::missing_panics_doc,
    clippy::indexing_slicing,
    clippy::cast_possible_wrap,
    reason = "each function here is a test or a helper of one: it panics where the test fails, and indexes what it made"
)]

mod asks;
mod made_link;
mod maker;
pub mod promises;
mod world;

pub use asks::{all_lists, answer, clocks, items, rows_of, runs, settled, tracks, user, user_rows};
pub use made_link::{LinkWays, MadeLink, Turn};
pub use maker::{Maker, Rig};
pub use world::{DEVICE, HOST, World, Writing, lane, marker, reply, track};

/// The promises of `ViewSource` as tests over the sources of a [Maker], each under its own name.
#[macro_export]
macro_rules! source_promises {
    ($maker:expr) => {
        $crate::source_promises! { @tests $maker,
            lists_have_what_the_project_has
            clocks_and_user_items_are_listed
            items_are_those_of_the_timeline
            an_answer_without_a_change_is_the_same_one
            only_the_lane_that_moved_is_read_again
            what_is_written_comes
            news_name_what_moved
            long_answers_come_whole
            a_cut_list_goes_on_after_its_last_row
            lanes_past_the_limit_of_items_are_cut
            heads_are_the_first_bytes
            what_is_not_there_is_said
            a_bad_ask_is_refused
            an_ask_that_no_view_wants_has_no_answer
            an_edit_shows_at_once_and_once
            an_edit_survives_a_slow_answer
            a_refused_edit_goes_with_what_was_made_on_it
            a_question_is_answered
            a_question_can_be_stopped
            calls_reach_the_application
            nothing_is_allowed_without_a_grant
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
