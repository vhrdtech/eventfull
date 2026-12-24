//! The summaries of a grid a producer writes: a level-0 node of a tile holds a power of two of time steps, at least 16
//! and at least 256 cells, so tiles of few cells cost no more summary work per cell than tiles of many.

/// Cells a level-0 summary node of a tile holds at least: 16 time steps of tiles of 16 bins, 256 of tiles of one.
const LEAF_CELLS_MIN: u32 = 256;

/// Time steps a level-0 node of a tile holds at least, as a power of two.
const LEAF_SHIFT_MIN: u8 = 4;

/// The base shift of a grid's summaries in tiles of `tile_cells` cells: the fewest time steps, a power of two of at
/// least 16, whose cells make 256.
///
/// # Panics
///
/// When `tile_cells` is 0.
pub fn leaf_shift(tile_cells: u32) -> u8 {
    assert!(tile_cells > 0, "settings refuse tiles of no bins and an axis of none");
    let steps = LEAF_CELLS_MIN.div_ceil(tile_cells).next_power_of_two();
    u8::try_from(steps.trailing_zeros()).expect("a shift of a u32").max(LEAF_SHIFT_MIN)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_leaf_holds_at_least_256_cells_and_16_steps() {
        assert_eq!(leaf_shift(1), 8, "256 steps of one bin");
        assert_eq!(leaf_shift(3), 7, "128 steps of 3 bins: 384 cells");
        assert_eq!(leaf_shift(4), 6, "64 steps of 4 bins");
        assert_eq!(leaf_shift(16), 4, "16 steps of 16 bins");
        assert_eq!(leaf_shift(1024), 4, "never fewer than 16 steps");
    }
}
