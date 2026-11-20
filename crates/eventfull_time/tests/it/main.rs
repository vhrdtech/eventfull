//! Integration tests of eventfull_time: exact positions, properties of clock maps and, with feature `shrink_wrap`,
//! the wire forms and their evolution check.

#[cfg(feature = "shrink_wrap")]
mod evolution;
mod exact_positions;
mod map_props;
#[cfg(all(feature = "shrink_wrap", feature = "std"))]
mod wire;
