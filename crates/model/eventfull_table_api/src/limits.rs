//! The largest table, block and answer either side takes. Lengths of texts are in bytes.
//!
//! A count over one message holds for all its tables together, so that every message stays below
//! [MESSAGE_MAX](eventfull_module_api::MESSAGE_MAX).

/// The name of a table, a column, a condition, an axis, a band or a mark, and a unit.
pub const NAME_MAX: usize = eventfull_module_api::NAME_MAX;
/// A sentence for the person: a note, a reason, the text of a condition.
pub const SENTENCE_MAX: usize = 1000;
/// What a module says about one of its steps or readers.
pub const ENTRY_ABOUT_MAX: usize = 300;
/// The steps or readers of one module.
pub const ENTRIES_MAX: usize = 64;
/// The tables of one message.
pub const TABLES_MAX: usize = 256;
/// The kinds of tables a step or a chart takes: its own input, a reference.
pub const INPUTS_MAX: usize = 16;
/// The kinds of columns one input needs.
pub const NEEDS_MAX: usize = 64;
/// The columns of one message.
pub const COLUMNS_MAX: usize = 4096;
/// The conditions of one message.
pub const CONDITIONS_MAX: usize = 4096;
/// The texts all columns of choices in one message choose from.
pub const CHOICES_MAX: usize = 4096;
/// The notes of one message.
pub const NOTES_MAX: usize = 1024;
/// All texts of one message together.
pub const TEXTS_BYTES_MAX: usize = 2 << 20;
/// The rows of one table, and the cells of one grid.
pub const ROWS_MAX: u64 = 1 << 32;
/// The bytes of a block's cells, each value in its own type.
pub const BLOCK_BYTES_MAX: usize = 1 << 20;
/// The places, regions or bands one drawn setting holds.
pub const DRAWN_MAX: usize = 1024;
/// The answers in a row that give nothing and get on by less than [PROGRESS_MIN_PPM].
pub const IDLE_STEPS_MAX: u32 = 10_000;
/// How much further a work must be for an answer without rows to count as progress, in millionths of the whole.
pub const PROGRESS_MIN_PPM: u32 = 1000;
