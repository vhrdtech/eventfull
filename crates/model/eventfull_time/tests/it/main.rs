//! Integration tests of eventfull_time: exact positions, properties of clock maps and, with feature `shrink_wrap`,
//! the wire forms. `just lint` checks their evolution (`eventfull_evolution`).

mod drift;
mod exact_positions;
mod map_props;
mod moments;
#[cfg(all(feature = "shrink_wrap", feature = "std"))]
mod wire;
