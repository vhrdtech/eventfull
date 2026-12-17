//! eventfull_store's tests: runs written to scratch folders and read back.
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod attach;
mod bytes;
mod catalogue;
mod chains;
mod checkpoints;
mod chunk_list;
mod claims;
mod clock_maps;
mod common;
mod compact;
mod contain;
mod covers_parts;
mod cut;
mod damage;
mod determinism;
mod digest;
mod event_reads;
mod events_stream;
mod explain;
mod fixed_rate;
mod follow;
mod format;
mod gaps;
mod grid;
mod grid_marks;
mod grid_tracks;
mod handles;
mod input;
mod keyed;
mod live;
mod live_series;
mod livelog;
mod lone;
mod memory;
mod memory_tracks;
mod overlay;
mod owners;
mod piece_files;
#[cfg(unix)]
mod procs;
mod project;
mod project_index;
mod prune;
mod read_id;
mod read_times;
mod recover;
mod references;
mod refresh;
mod relations;
mod reopen;
mod repeating;
mod residency;
mod round_trip;
mod run_file;
mod runs;
mod salvage;
mod segments;
mod series;
mod series_overlap;
mod series_verdicts;
mod state_ordinals;
mod store;
mod straighten;
mod threads;
mod through;
mod timeline;
mod timeline_series;
mod times_apart;
mod user_layer;
mod verdicts;
mod window;

use eventfull_testalloc as alloc;

#[global_allocator]
static ALLOCATOR: alloc::Counting = alloc::Counting;
