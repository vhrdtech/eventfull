//! The largest call and answer either side takes. Lengths are in bytes.

use eventfull_module_api::{MENU_ENTRIES_MAX, MESSAGE_MAX};

/// The calls of one module: as many as it has menu entries.
pub const CALLS_MAX: usize = MENU_ENTRIES_MAX;
/// The spans of one selection.
pub const SPANS_MAX: usize = 1024;
/// A whole call. Its parts have limits of their own, and all of them together would be more than a message holds.
pub const CALLED_MAX: usize = 3 << 20;
/// The sentence of an answer. A longer one is cut, not refused.
pub const ANSWER_TEXT_MAX: usize = 300;

const _: () = assert!(CALLED_MAX < MESSAGE_MAX, "a call and what the link adds fit one message");
