//! A numeric field of a track's items read by its path, through the API bundle of their type, and a filter on it:
//! what the producers over events tracks share (AX-23).
//!
//! - [FilterOwned]: the field's path and the range it passes in, part of a producer's settings.
//! - [Field]: the filter over one track's items, their type decoded from the bundle the run holds.

mod field;
mod filter;

pub use field::{Field, FieldError};
pub use filter::{Filter, FilterError, FilterOwned, PATH_SEGMENTS_MAX};
