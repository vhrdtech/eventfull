//! Track heads: what stays of a track's chain when its data goes.
//!
//! A head keeps every byte of the chain's file but its chunks' payloads: the pieces' heads, the definitions, every
//! chunk's head, the summary blocks, the indexes and the closes with their content hashes. A reader opens the head as
//! it opens the file: the track's definition, its chunk directory, its summaries and its sealed end read as before,
//! and only its items and samples are gone. Runs of zeros (the padding before an aligned payload) are not kept: they
//! read as zeros.

use shrink_wrap::prelude::*;

use crate::ids::{RunId, TrackId};

/// The head of track `track` of run `run`: its stream file, `len` bytes long, without its chunks' payloads.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct TrackHead<'i> {
    pub run: RunId,
    pub track: TrackId,
    /// The file's length in bytes.
    pub len: u64,
    /// The bytes kept, in order of offset, none overlapping another or a pruned span.
    pub kept: RefVec<'i, HeadBytes<'i>>,
    /// The chunks' payloads removed, in order of offset.
    pub pruned: RefVec<'i, ByteSpan>,
}

/// Bytes of a file from `offset` on.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct HeadBytes<'i> {
    pub offset: u64,
    pub bytes: RefVec<'i, u8>,
}

/// `len` bytes of a file from `offset` on.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct ByteSpan {
    pub offset: u64,
    pub len: u64,
}
