//! A feed between stores: what arrives is what was written, and nobody waits for a feed.
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod attack;
mod bank;
mod copies;
mod feed;
mod made;
mod numbering;
mod numbers;
mod plain_key;
mod pruned;
mod reader;
mod runs;
mod sink;
mod source;
mod whole_way;
