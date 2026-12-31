//! A numeric field of a track's items read by its path, through the API bundle of their type, and a filter on it:
//! what the producers over events tracks share (AX-23).
//!
//! - [FilterOwned]: the field's path and the range it passes in, part of a producer's settings.
//! - [Field]: a field of one track's items by its path through structs and enum variants, their type decoded from the
//!   bundle the run holds, else from a known one that reads its wire version; [Reading] what an item holds there. A name
//!   a producer chose as it ran is found in a list of named values.
//! - [numbers_of]: every field of a track's items that reads as a number, with its unit ([FieldUnit]).
//! - [known_type]: that second choice, for any reader of stored types; [StoredAt] tells the fields the file may lack.
//! - [stream_item], [known_stream]: the same two choices for a stream or property whose track names no item type, by its
//!   path.

mod field;
mod filter;
mod known;
mod stream;
mod units;

pub use field::{ELEMENTS_LISTED_MAX, FIELDS_MAX, Field, FieldError, NumberAt, Reading, numbers_of};
pub use filter::{Filter, FilterError, FilterOwned, PATH_SEGMENTS_MAX, path_in_range};
pub use known::{StoredAt, find_stored, instantiate, known_type};
pub use stream::{StreamItem, known_stream, stream_item};
pub use units::{FieldUnit, counter_in, is_counter, named_prefix, named_unit, unit_symbol, without_ratios};
