//! eventfull runs on disk: a producer run written as a folder of ww_tape piece chains, read back and recovered.
//!
//! A run is a folder named by its [RunId](eventfull_core::RunId) ([layout]):
//!
//! ```text
//! <root>/<run id>/events/00000000.wwt    the shared chain: every events track and every slow series
//! <root>/<run id>/<track id>/00000000.wwt one high-rate series track
//! ```
//!
//! ww_tape owns every byte: this crate maps eventfull's model onto ww_tape's describe records, chunk blocks,
//! summary blocks and pieces ([describe], [write](mod@write)) and reads it back through ww_tape's positional reader
//! ([read](mod@read)), opening piece files only while it reads them ([sources]).
//! A piece is `<seq>.wwt` from its first byte; whether it is finished is read from its close and tail.

pub mod catalogue;
mod chain;
pub mod checkpoints;
pub mod claims;
pub mod describe;
mod error;
mod events;
pub mod facts;
pub mod follow;
pub mod gc;
pub mod holds;
pub mod input;
pub mod item_name;
pub mod journal;
pub mod layout;
pub mod lineage;
pub mod live;
pub mod livelog;
pub(crate) mod merge;
pub mod notify;
pub mod origin;
pub(crate) mod parts;
pub mod pointers;
pub mod project;
pub mod read;
pub mod read_times;
pub mod recover;
mod relations;
pub mod repeating;
mod series;
mod series_writer;
mod sink;
pub mod sources;
pub mod store;
pub mod straighten;
mod sync;
pub mod timeline;
pub mod timeline_series;
pub mod verdicts;
pub mod write;

pub use catalogue::{Catalogue, RelationFact, TrackFacts, TrackShape, Tracks, ValueType};
pub use chain::{ClosedPiece, MEMORY_BYTES_DEFAULT, MEMORY_BYTES_MIN, MEMORY_PIECE_BYTES_MAX, MemoryBound, MemoryHeld};
pub use checkpoints::{LineageCheck, ReaderCheck, SourceProofs, SpanCheck, SpanVerdict, StaleRead, check_lineage, check_span};
pub use claims::{AmbiguousRead, Claim, ReadBy};
pub use describe::{Described, TrackOwner};
pub use error::{BlockWriteError, CodecError, ItemRule, Neighbour, Refused, RepeatRefused, RunRefused, StoreError};
pub use events::EventsWriter;
pub use follow::RunFollower;
pub use gc::{GcReport, Kept};
pub use holds::Hold;
pub use input::{InputOptions, InputReader, InputRefused, InputSource, LineageOptions, ReaderLineage, ReadsAfter, RunLineage, lineage_now, run_lineage};
pub use item_name::{ItemName, ProvisionalItem, Resolved};
pub use journal::JournalRead;
pub use layout::RunDir;
pub use lineage::{JoinBatch, JoinCursor, Stale, StaleInput};
pub use live::{
    ChunkCache, ChunkList, ChunkLoc, Count, Dropped, ItemCounts, LiveRun, LiveTrack, MemoryHome, OpenChunk, PieceHome, PieceLoc,
    RunSnapshot, TrackSnapshot,
};
pub use livelog::{LiveClock, LiveLog, LogReader};
pub use merge::{READ_ALLOC_BYTES_MAX_DEFAULT, ReadStats};
pub use parts::RUN_READERS_MAX;
pub use pointers::Aborted;
pub use project::{ProjectFile, ProjectOptions};
pub use read::{
    Answered, BlockFacts, ChunkCodec, ChunkFacts, ChunkGroup, ChunksExplain, EXPLAIN_COLUMNS_MAX, EXPLAIN_STRETCHES_MAX, LevelBlocks,
    RAW_ITEM_BYTES, ReadCounters, Rung, Stretch, StretchKind,
};
pub use read::{
    CONTEXT, ChainReader, ChunkChecks, ChunkRef, ColumnStats, ContextAt, Damage, EventCount, EventItem, EventReads, EventSummary,
    ITEMS_BATCH, ITEMS_BATCH_FIRST, ItemTimes, ItemsRead, LEAF_ITEMS, LeafNode, NodeView, Ordinals, PARENT, PieceAt, Placed,
    RELATION_SCAN_CHUNKS_MAX, ReadMode, Refreshed, Related, Relations, Residency, ResidencyColumn, ResidencyRead, ResidencyVersion,
    RunReader, SERIES_BLOCKS_KEPT, SampleRun, SamplesRead, SamplesVisited, Scanned, Segment, Segments, SeriesColumns, SeriesReads, StateAt,
    SummaryNode, SummaryRead, TimesBatch, TimesIter, TreeNode, TreeRead, Verified, tree_node_items,
};
pub use read::{GROUP_SUMS_BYTES_MAX, GroupSumsStats};
pub use read_times::{Counting, OtherClock, ReadTimes, count_read_times, counts_read_times};
pub use repeating::{
    REPEAT_DEPTH_MAX, REPEAT_HISTORY_BYTES_MAX_DEFAULT, Repeat, RepeatEnd, RepeatFinder, RepeatOptions, find_repeats, write_repeats,
};
pub use series::default_codec;
pub use series_writer::SeriesWriter;
pub use sources::{ChainPlace, MemoryChain, OPEN_FILES_MAX, OpenFiles, PieceBytes, PieceFiles, PieceSources, Rescanned};
pub use store::{Change, FollowOthers, HeldRelations, HeldRun, Store, StoreOptions, StoreRoots, StoreSnapshot, StoreWriter, Subscription};
pub use straighten::Straightened;
pub use timeline::{
    Batch, Covered, Cursor, Hole, HoleWhy, LayerView, Missing, Owner, Timeline, TimelineItem, TimelineItems, TimelineTrack, TrackState,
};
pub use timeline_series::{LayerStretch, MergedColumns, SeriesMerge, SeriesPart, SeriesSource, TimelineSeries};
pub use verdicts::{Backing, ChunkVerdict, Verdict, VerdictTable};
pub use write::{CloseAs, EventsOptions, RunClosed, RunOptions, RunWriter, SeriesChain, WallClock, run_id, run_id_noted};
