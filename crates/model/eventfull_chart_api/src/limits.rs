//! The most a drawing may have. Both sides check them.
//!
//! The times beside them are of one core of a desk PC, in release, from `examples/measure.rs` of `eventfull_chart_trial`.

/// Marks that are drawn one by one, of all layers together.
///
/// They are circles, arrows, boxes, names, points with errors and corners of outlines. Lines, points, bars and cells
/// are reduced to the pixels there are, so only [VALUES_MAX] bounds them.
///
/// Marks, circles and lines of equal value share their limits: half of one leaves half of the others.
///
/// So many boxes with a colour, an id, a card and a click take 20 ms to encode, check and convert.
pub const MARKS_MAX: u64 = 100_000;
/// Circles of all layers together. Each is a line of many corners, however small: 100 000 take 700 ms to lay out.
pub const CIRCLES_MAX: u64 = 4_000;
/// Values of all layers together, counted for each use: a column that two layers use counts twice, and one that is only
/// a start and a step counts as if it had been sent.
pub const VALUES_MAX: u64 = 4 * 1024 * 1024;
/// The bytes of all columns together, as they are stored.
pub const COLUMN_BYTES_MAX: u64 = 32 * 1024 * 1024;
/// The columns that a drawing sends.
pub const COLUMNS_MAX: usize = 1024;
/// The bytes of the values of one block.
pub const BLOCK_BYTES_MAX: usize = eventfull_table_api::BLOCK_BYTES_MAX;
/// The bytes of one block as it is sent: its values and what is around them.
pub const BLOCK_MESSAGE_MAX: usize = BLOCK_BYTES_MAX + 64;
/// The bytes of a [Drawing](crate::Drawing), without its columns: enough for every text at its longest.
pub const DRAWING_BYTES_MAX: usize = 1024 * 1024;

/// The panes of a chart.
pub const PANES_MAX: usize = 16;
/// The layers of all panes together.
pub const LAYERS_MAX: usize = 256;
/// The texts of a drawing: titles, names of axes, layers and marks, choices of a card. Numbers written into cells are among
/// them, units are not.
pub const TEXTS_MAX: usize = 2_000;
/// The bytes of one text.
pub const TEXT_MAX: usize = 200;
/// The bytes of a unit.
pub const UNIT_MAX: usize = 40;
/// The notes under a chart.
pub const NOTES_MAX: usize = 8;
/// The bytes of a note.
pub const NOTE_MAX: usize = eventfull_table_api::SENTENCE_MAX;
/// Rows of series that go back and forth along x, of all layers together.
///
/// A frame cannot find by a search which of them it shows. They are lines, points, sticks and areas, and all of these on
/// a plane without an x. One layer counts [SCATTERED_LAYER_MAX] at most, as a larger one is drawn as a summary.
///
/// So many in many layers take 25 ms to lay out.
pub const SCATTERED_MAX: u64 = 128 * 1024;
/// The most that one layer adds to [SCATTERED_MAX].
pub const SCATTERED_LAYER_MAX: u64 = 16 * 1024;
/// The stretches that are folded, of all axes together.
pub const FOLDS_MAX: usize = 1_000;
/// The gaps of all series together.
pub const GAPS_MAX: usize = 10_000;
/// The lines of equal value of one mark.
pub const LEVELS_MAX: usize = 32;
/// Cells times lines of equal value, of all layers together: each line is looked for in every cell.
///
/// So many of pure noise, which has long lines, take 50 ms to convert and lay out.
pub const LEVEL_CELLS_MAX: u64 = 64 * 1024;
/// Grids of cells of all layers together: each is a picture as large as its pane.
pub const GRIDS_MAX: u64 = 16;
/// The fields of a mark's card.
pub const FIELDS_MAX: usize = 8;

/// The tracks that a request names.
pub const TRACKS_MAX: usize = 4_096;
/// The properties of devices that a request names.
pub const PROPERTIES_MAX: usize = 256;
/// The widest and the highest picture, in points.
pub const VIEW_MAX: f32 = 16_384.0;

/// The farthest a number may be from 0. Sums, squares and margins of such numbers are finite.
pub const VALUE_MAX: f64 = 1e100;
/// The closest a number may be to 0 without being 0. Products and quotients of such numbers keep all their digits.
///
/// A closer number of a column is taken as 0; one in the drawing itself is refused.
pub const VALUE_MIN: f64 = 1e-100;
/// The farthest the start of a calendar axis may be from 1970, in seconds.
pub const EPOCH_MAX: i64 = 200_000_000_000;
/// The widest line, in points.
pub const WIDTH_MAX: f32 = 10.0;
/// The largest symbol, in points.
pub const SIZE_MAX: f32 = 40.0;
/// How many times larger than another a pane may be.
pub const SHARE_MAX: f32 = 100.0;

const _: () = {
    let max = eventfull_module_api::MESSAGE_MAX;
    assert!(BLOCK_MESSAGE_MAX < max, "a block fits into a message of a module");
    assert!(DRAWING_BYTES_MAX < max - 64, "a drawing and what is around it fit into a message of a module");
};
