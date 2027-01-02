//! eventfull runs on disk: a producer run written into a project file of ww_tape pieces, read back and recovered.
//!
//! A project is a file `<name>.wwt` holding its runs ([layout]), with its bulk tracks in a folder beside it:
//!
//! ```text
//! <name>.wwt                              the project file: entries, runs, clocks, events tracks, slow series
//! <name>.files/<run id>-<track id>.wwt    a stream file: one track on a chain of its own
//! ```
//!
//! ww_tape owns every byte: this crate maps eventfull's model onto ww_tape's describe records, chunk blocks,
//! summary blocks and pieces ([describe], [write](mod@write)) and reads it back through ww_tape's positional reader
//! ([read](mod@read)), opening piece files only while it reads them ([sources]), each through one seam ([files]).
//! A piece is a stretch of its file from its first byte; whether it is finished is read from its close and tail.

mod apart;
mod attach;
pub mod attachments;
mod bank;
mod bank_cursor;
mod beside;
pub mod catalogue;
mod chain;
pub mod check;
pub mod checkpoints;
pub mod claims;
pub mod clock_graph;
pub mod clock_names;
mod close_waits;
mod compact;
mod contain;
pub mod describe;
mod error;
mod events;
mod file_bytes;
mod file_hold;
pub mod files;
mod folder_watch;
mod follow;
mod gaps;
mod gone_pieces;
mod grid_tiles;
mod grid_writer;
pub mod head;
mod held_bytes;
mod held_open;
mod held_pieces;
mod hidden;
pub mod input;
pub mod item_name;
mod join;
mod judge;
mod keep_around;
mod keep_hole;
mod kept;
mod kept_timeline;
mod kinds;
mod lane_items;
pub mod layout;
pub mod lineage;
pub mod live;
pub mod livelog;
pub mod map_track;
mod marks;
pub mod measure;
pub(crate) mod merge;
pub mod needs;
pub mod notify;
#[cfg(feature = "fakes")]
mod op_log;
mod open_series;
mod opened_runs;
mod opener;
pub mod origin;
pub(crate) mod outline;
mod overview;
mod parts;
pub mod paths;
mod piece_place;
mod pieces_writer;
mod placed;
pub mod project;
pub mod read;
pub mod read_times;
mod readers;
pub mod references;
mod relations;
pub mod repeating;
#[cfg(test)]
mod rounds_tests;
mod run_cursor;
mod run_ends;
mod sealed_chunk;
mod series;
mod series_writer;
mod short;
mod show;
mod sink;
pub mod sources;
mod spill;
mod spill_file;
mod staged;
pub mod store;
pub mod straighten;
mod stream_place;
mod sync;
mod syncs;
mod threads;
pub mod through;
pub mod timeline;
pub mod timeline_series;
mod track_folder;
mod undo_by;
mod unsaved;
pub mod verdicts;
mod walk;
pub mod write;

pub use apart::{Apart, LaneTrack};
pub use attach::Attached;
pub use attachments::{ATTACHMENT_BYTES_DEFAULT, ATTACHMENTS_BYTES_DEFAULT, AttachmentError, AttachmentLimits};
pub use bank::{BankChain, BankChunk, BankOptions, BankReader, BankReads, BankRefused, BankRun, BankWriter, Instants, OpenBank};
pub use bank_cursor::{BankCursor, BankGap, BankHeld};
pub use catalogue::{BankFacts, Catalogue, FieldFacts, RelationFact, SplitTrack, TrackFacts, TrackShape, Tracks, ValueType};
pub use chain::ClosedPiece;
pub use checkpoints::{LineageCheck, ReaderCheck, SourceProofs, SpanCheck, SpanVerdict, StaleRead, check_lineage, check_span};
pub use claims::{AmbiguousRead, Claim, ReadBy};
pub use clock_graph::{
    ClockGraph, Conversion, CurrentMap, Estimate, LeftOutWhy, MapConflict, MapFailure, MapFault, MapLeftOut, MapLoop, MapSource, MapUse,
    REFIT_TICKS_MAX, Route, RouteRefused,
};
pub use clock_names::{ClockConflict, ClockNames, ClockSaid, TakenItem};
pub use close_waits::{CloseWaits, LeftInMemory};
pub use compact::{CompactTold, Compacted};
pub use contain::Contained;
pub use describe::{Described, TrackOwner};
pub use error::{BlockWriteError, CodecError, ItemRule, KeyedRefused, Neighbour, Refused, RepeatRefused, RunRefused, StoreError};
pub use events::EventsWriter;
#[cfg(feature = "fakes")]
pub use files::MovedFiles;
pub use files::{
    BytesRead, FileId, FileKind, FileStat, FileSystem, FollowChain, Lacking, LinkError, Listing, Missed, NotHere, NotedFiles, OnArrival,
    OverHoles, ReadView, ReadWait, SourceView, StoreFile, StoreFiles, Volume,
};
#[cfg(any(unix, windows))]
pub use files::{MapChunk, MapTape};
pub use grid_tiles::GridTiles;
pub use grid_writer::{GridValue, GridWriter};
pub use input::{
    InputOptions, InputReader, InputRefused, InputSource, LineageOptions, ReaderLineage, ReadsAfter, RunLineage, lineage_now, run_lineage,
};
pub use item_name::{ItemName, ProvisionalItem, Resolved};
pub use judge::{
    JUDGE_OUTPUTS_MAX, Judge, JudgeNotice, JudgeNoticeWhat, KeepAsk, KeepNow, Kept, Undeleted, Unwritten, Waited, WriterWaits,
};
pub use keep_around::{AroundFlags, AroundItem, AroundItems, AroundJudge, AroundNow, JOINED_MAX};
pub use keep_hole::{KeepHole, KeepHoleWhy};
pub use kept::KeptSpanOf;
pub use lane_items::{
    ASK_CLOCKS_MAX, ASK_LANES_MAX, ASK_RANGES_MAX, ClockRanges, ItemsAsk, ItemsPage, ItemsRefused, LaneAsk, LaneEnd, LaneItems,
    LaneItemsLimits, LaneItemsStats, LanePart, LaneRanges, LaneStamp, PageToken,
};
pub use lineage::{JoinBatch, JoinCursor, RunProgress, Stale, StaleInput};
pub use live::{
    CHUNK_TIMES_BYTES_DEFAULT, ChunkCache, ChunkList, ChunkLoc, Count, Dropped, FolderPieces, ItemCounts, LiveRun, LiveTrack, MemoryHome,
    OpenChunk, PieceHome, PieceLoc, RunSnapshot, TrackSnapshot,
};
pub use livelog::{LiveClock, LiveLog, LogReader, LostLog};
pub use map_track::{MAP_TRACK_LABEL, MapTrackWriter, map_track_def};
pub use marks::Marks;
pub use measure::{FileEnd, MEASURE_OPEN_MAX_DEFAULT, Measure, Measured};
pub use merge::{READ_ALLOC_BYTES_MAX_DEFAULT, ReadStats};
pub use needs::{KnownNeeds, NeedsRefused};
#[cfg(feature = "fakes")]
pub use op_log::{FileOp, HeldDisk, Loses, OpLog};
pub use open_series::OpenSeries;
pub use opened_runs::{KeptRuns, OPENED_RUNS_BYTES_DEFAULT, RUN_FACTS_BYTES_DEFAULT};
pub use opener::{Came, OpenedRun, RunOpener};
pub use overview::{OverviewRead, OverviewSpan};
pub use paths::{
    PathChange, PathEntry, PathPage, PathReads, PathStep, PathTrail, PathType, PathTypeRefused, PathValueType, PathWatch, RootTypes,
    StoredPathVersion,
};
pub use placed::LayerPlace;
pub use project::blob_parts::{BLOB_PART_BYTES, BlobReader, BlobWriter};
pub use project::hook::{CallHook, HookVerdict};
pub use project::judges::{JudgeMark, NoJudge};
pub use project::keep_apply::{HeldPastRule, KeepRuleSet, KeptBy, NoKeepRule};
pub use project::memory::DroppedOf;
pub use project::runs_to_remove::RunNeeded;
pub use project::touched::TOUCHED_ENTRIES_MAX;
pub use project::{
    COMPACT_ADJUSTED, COPY_FIRST_PROCESS, CallMadeError, EntriesLost, GatherOptions, Gathered, LostEntry, MEMORY_BYTES_DEFAULT,
    MEMORY_BYTES_MIN, MEMORY_CHUNK_BYTES_MAX, MEMORY_PIECE_BYTES_MAX, MEMORY_TRACKS_BYTES_DEFAULT, MemoryBound, MemoryHeld, MemoryKept,
    Outlasts, PROJECT_CUT_BYTES_DEFAULT, PRUNE_ADJUSTED, PUT_TRACKS_MAX, PieceListed, ProjectClosed, ProjectFile, ProjectLayout,
    ProjectOptions, RunFile, RunHole, STATE_BYTES_CEILING, STATE_BYTES_DEFAULT, STATE_ENTRIES_DEFAULT, TrimLeft, TrimUnopened, Trimmed,
    WhenFull, is_store_clock,
};
pub use read::project_index::PROJECT_INDEXES_MAX;
pub use read::{
    Answered, BlockFacts, ChunkCodec, ChunkFacts, ChunkGroup, ChunksExplain, EXPLAIN_COLUMNS_MAX, EXPLAIN_STRETCHES_MAX, LevelBlocks,
    RAW_ITEM_BYTES, ReadCounters, Rung, Stretch, StretchKind,
};
pub use read::{
    BitsPart, CONTEXT, ChainReader, ChunkChecks, ChunkRef, ColumnStats, ContextAt, Damage, DamagedChunk, EventCount, EventItem, EventReads,
    EventSummary, GROUP_SHIFT_MAX, ITEMS_BATCH, ITEMS_BATCH_FIRST, ItemTimes, ItemsRead, LEAF_ITEMS, LackingTimes, LeafNode, NodeView,
    Ordinals, PARENT, PieceAt, Placed, RELATION_SCAN_CHUNKS_MAX, ReadMode, ReaderWork, Refreshed, Related, Relations, Residency,
    ResidencyColumn, ResidencyRead, ResidencyVersion, RunReader, SERIES_BLOCKS_KEPT, SampleRun, SamplesRead, SamplesVisited, Scanned,
    SealedEnd, Segment, Segments, SeriesColumns, SeriesReads, StateAt, StateValue, SummaryNode, SummaryRead, TimesBatch, TimesIter,
    TrackBytes, TreeNode, TreeRead, Verified, tree_node_items,
};
pub use read::{
    BytePlace, ColumnBytes, LAYOUT_BUCKETS_MAX, LAYOUT_SPANS_MAX, LayoutBucket, LayoutFold, LayoutPart, LayoutSpan, LayoutSpans, SpanKind,
    SpanOwner, SpanTicks,
};
pub use read::{GROUP_SUMS_BYTES_MAX, GroupSumsStats, INDEX_PAGES_BYTES_DEFAULT, KeyAt, KeyValue, KeysAt, NumberBufs, zero_of};
pub use read::{GridBlocks, GridCells, GridIndex, GridNode, GridShape, GridStretch, GridValues, GridVisit};
pub use read::{
    JoinedItems, JoinedReads, JoinedRun, JoinedSegments, JoinedTimes, LATE_INDEX_BYTES_DEFAULT, LATE_ITEMS_FRAME_MAX, LATE_ITEMS_MAX, Late,
    LateRead, LateSeen,
};
pub use read_times::{Counting, OtherClock, ReadTimes, count_read_times, counts_read_times};
pub use readers::{Behind, Pressure, ReaderStats, TrackLag};
pub use references::{Finder, Found, Held, Looked, MissingReferences, ReferenceError, ReferenceInfo, SourceStore};
pub use repeating::{
    REPEAT_DEPTH_MAX, REPEAT_HISTORY_BYTES_MAX_DEFAULT, Repeat, RepeatEnd, RepeatFinder, RepeatOptions, find_repeats, write_repeats,
};
pub use run_cursor::{CursorHeld, CursorItems, OpenItems, RunCursor, RunEnd};
pub use sealed_chunk::{ItemBytes, SealedChunk};
pub use series::default_codec;
pub use series_writer::SeriesWriter;
pub use show::PreparedPut;
pub use sources::{
    ChainPlace, FolderChain, MemoryChain, OPEN_FILES_MAX, OpenFiles, PieceBytes, PieceError, PieceFiles, PieceSources, ProjectPiece,
    ProjectPieces, Rescanned,
};
pub use spill_file::SpilledPiece;
pub use store::{
    Aborted, Change, Follow, HeldRefresh, HeldRelations, HeldRun, Store, StoreOptions, StoreSnapshot, StoreWriter, StreamChunks,
    Subscription,
};
pub use straighten::Straightened;
pub use threads::{
    AnchorState, Author, Edited, GoneWhy, Openness, Post, Resolution, ResolvedThread, Revision, Scope, Thread, ThreadFilter, ViewClock,
};
pub use through::{MappedHole, MappedItem, MappedItems};
pub use timeline::{
    Batch, Covered, Cursor, Hole, HoleWhy, LayerView, Missing, Owner, Timeline, TimelineItem, TimelineItems, TimelineTrack, TrackState,
};
pub use timeline_series::{LayerStretch, MergedColumns, SeriesMerge, SeriesPart, SeriesSource, TimelineSeries};
pub use track_folder::TrackFolder;
pub use undo_by::Undone;
pub use unsaved::{UNSAVED_TOTAL_BYTES_DEFAULT, UNSAVED_WARN_PERCENT_DEFAULT, UnsavedHeld, UnsavedRuns};
pub use verdicts::{Backing, ChunkVerdict, Verdict, VerdictTable};
pub use write::{
    CloseAs, EventsChain, EventsOptions, REPLACED_MAPS_BYTES_MAX_DEFAULT, RunClosed, RunOptions, RunWriter, SeriesChain, Storage,
    UNSAVED_BYTES_DEFAULT, WallClock, WallSource, run_id, run_id_noted,
};
pub use ww_tape::TrackHash;
/// Writes what the stores of a browser page hold queued: an app there calls it once per frame.
pub use ww_tape_mux::write_queued;
/// A series of bits' summaries per channel and node, as [NodeView::bits] holds them.
pub use ww_tape_summary::{BitState, BitStats};
