//! Tables of `eventfull_dataset` as steps and readers send them, and back (DATA-12).
//!
//! `eventfull_table_api` has the types both contracts of modules share, `eventfull_dataset` those an app works with. They say
//! the same but for two things: a column of times belongs to a recording and is not sent, and numbers go into a step as
//! 64-bit floats, whatever they are stored as.
#![forbid(unsafe_code)]

mod received;
mod sent;

pub use received::{TableBuilder, columns, conditions, values};
pub use sent::{SentRows, sent_columns, sent_conditions, sent_input_columns, sent_values};
