//! The largest batch and answer either side takes. Lengths of texts are in bytes.

/// The items of one batch.
pub const ITEMS_MAX: usize = 256;
/// The bytes of one item. A larger one is shown by its plain fields and never sent.
pub const ITEM_BYTES_MAX: usize = 64 << 10;
/// The bytes of all items of one batch.
pub const BATCH_BYTES_MAX: usize = 1 << 20;
/// A label, and the name and the value of a row.
pub const TEXT_MAX: usize = 512;
/// The name of a row in the lane.
pub const ROW_NAME_MAX: usize = 128;
/// A unit.
pub const UNIT_MAX: usize = 32;
/// The rows of the card of one item.
pub const DETAILS_MAX: usize = 32;
/// The rows of the summary of a group.
pub const SUMMARY_ROWS_MAX: usize = 8;
/// Why items cannot be shown.
pub const REASON_MAX: usize = 1000;
