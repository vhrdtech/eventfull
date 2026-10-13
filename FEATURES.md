# eventfull features and roadmap

This file is the single source of truth for what eventfull does, what is broken and what is planned, for humans
and AI agents alike. [CHANGELOG.md](CHANGELOG.md) records what changed and when; this file records the current
state.

Split out of [IOWeaver](https://github.com/vhrdtech/io_weaver) on 7 Oct 2026, with git history
(`crates/eventfull_core`, `crates/eventfull_timeline`). This repo already existed (Aug 2024 - Apr 2025, as a
standalone prototype) before IOWeaver absorbed it by squashed `git subtree add`; that older history has been
grafted back on as real ancestry (`git replace --graft` + `git filter-repo`), so `git log` now traces continuously
from the original prototype through the IOWeaver years to today. Status below was set by reading the code at the
split commit, not by re-auditing every function; treat items without a bug marker as "believed working, used daily
by IOWeaver" rather than "verified here".

## How to use this file

- **Status** of each item:
  - ✅ done
  - 🚧 in progress or partially done (the note says what is missing)
  - 🐛 implemented, but with known bugs
  - 📋 planned
  - 💡 idea, not committed to
  - 🔍 probably done or obsolete, needs a check before closing
- **IDs** (`CORE-1`, `TL-1`) are stable: never renumber or reuse one. New items take the next free number of
  their area. Use the ID in commit messages, CHANGELOG entries and code `TODO`s (`// TODO(CORE-3): ...`).
- **Target**: no tag means not scheduled.
- Items are grouped by area. Each area lists what works first, then open items by priority.
- When finishing work, update the item in the same commit: mark it ✅, add a pointer (module, function) and move
  it up to the done items of its area. Don't delete done items. Items that turn out obsolete go to
  [Dropped and superseded](#dropped-and-superseded) with a one-line reason.
- A bug you find but don't fix gets an entry (🐛 on the feature, or a new item) with what triggers it.
- Small code-level gaps stay as `TODO` comments; only those that limit users or block a feature get an item.

## Crates

| Crate | Role |
|---|---|
| `eventfull_core` | Time-series event storage: tracks, timeline (a synced set of tracks), segmentation for fast zoomed-out iteration, repeating-sequence detection, a channel-based non-blocking sink. No UI dependency. |
| `eventfull_timeline` | egui widget (`TimelineView`) rendering `eventfull_core` tracks: panning, zooming, per-track rows, pluggable tooltip/event-paint/colorizer functions keyed by protocol. |

## Core storage (`CORE`)

- ✅ **CORE-1 Track**: append-only event storage keyed by time range (`insert`, `insert_std`/`_now_std`/`_till_now_std`
  helpers using `std::time::Instant`), typed by `Ty`, with user flags per event and optional `user_data`
  (`crates/eventfull_core/src/track.rs`).
- ✅ **CORE-2 Track queries**: `iter` over a time range, `get`/`first`/`last` by key, `len`, `range`, `stats`
  (`TrackStats`) (`track.rs`).
- ✅ **CORE-3 Track mutation**: `modify_last`, `drag_last_std` (extend the last event's end), `timeshift` (shift
  all or a tail of events), `set_active` (`track.rs`).
- ✅ **CORE-4 Segmentation**: `enable_segmentation` with a set of window sizes; `segmented_iter` groups nearby
  events so a zoomed-out view iterates a bounded number of segments instead of every raw event
  (`segmentation.rs`, `SegmentedTrackIter`). This is what keeps `eventfull_timeline` fast on large tracks; don't
  bypass it when rendering (see AGENTS.md).
- ✅ **CORE-5 SharedTrack / Timeline**: `Arc<RwLock<Track>>` wrapper (blocking and async read/write) and
  `Timeline`, a synced map of tracks shared between a producer task and the UI (`track.rs` `SharedTrack`,
  `timeline.rs`).
- ✅ **CORE-6 TrackSink / dispatcher**: channel-based handle (`sink_blocking()`) for submitting events to a track
  from another thread or from inside `catch_unwind`, without blocking on the lock; a dispatcher task drains the
  channel. Starts lazily, only when `sink_blocking()` is first called (`dispatcher.rs`).
- ✅ **CORE-7 Repeating sequence detection**: `repeating_sequences(src, dst, depth, propagate_flags)` finds
  repeated runs of events (by depth) in a track and writes grouped entries to another track
  (`repeating_sequences.rs`).
- ✅ **CORE-8 Event generator**: synthetic event generation for tests/demos (`event_generator.rs`).
- ✅ **CORE-9 Ty / value types and BinaryFormat**: the typed value model events are declared with, and the binary
  layout tag used to pick a decoder (`ty.rs`).
- ✅ **CORE-10 Instant/Duration**: serializable wrappers around `std::time` (`time.rs`).
- ✅ **CORE-11 Pre-existing clippy warnings** (`cargo clippy --workspace --all-targets -- -D warnings`, carried
  over from IOWeaver): fixed while bumping `egui` for TL-10, since clippy now gates that port too. Included a
  real bug, not just style: `Track::sink_blocking()`'s dispatcher future was constructed but never `.await`ed
  inside the spawned task, so the dispatcher never ran and `TrackSink` sends were silently dropped (`track.rs`
  `sink_blocking`). The rest were style-only (missing `Default` for `Timeline`, a double-dereference,
  `sort_unstable_by_key`, `Track::len` without `is_empty`, `same_item_push`, a `let...else` that could be `?`)
  (`timeline.rs`, `track.rs`).
- ✅ **CORE-18 fill-track generator**: `event_generator::fill_track` inserts N synthetic events synchronously
  (deterministic with `Delay::Constant`), sharing `next_events` with the async `event_generator` loop; used by the
  timeline tests (`event_generator.rs`, unit tests there).
- 🐛 **CORE-17 start-from-ignored**: the async `event_generator` always starts at `Instant(0)`, `Settings::start_from`
  is read by nothing there (`fill_track` does honor it). Left as is: IOWeaver may rely on the zero start
  (`event_generator.rs`, `// CORE-17`).
- 📋 **CORE-12 Count with `saturating_add`, warn on overflow** (`track.rs:123` TODO).
- 📋 **CORE-13 Lazy stats** if insert performance needs it (`track.rs:124` TODO).
- 📋 **CORE-14 `timeshift` `starting_from` doesn't update `active_ranges`** (`track.rs:416` TODO).
- 📋 **CORE-15 `repeating_sequences` ignores flags** when matching, could be a setting (`repeating_sequences.rs:29`
  TODO).
- 📋 **CORE-16 `recv_many` for the dispatcher channel**, to batch drains (`dispatcher.rs:50` TODO).

Collected on 13 Oct 2026 from the consumers' trackers (see
[Where the collected items come from](#where-the-collected-items-come-from)); none of it is started here unless
the note says so.

- 🐛 **CORE-40 events-vanish-briefly**: a track loses events for a second or two: in RockFace, connect with defmt,
  hover the DEFMT status-bar item, wait about 10 s; zoomed on the start, only the negative-time events disappear
  (RockFace BUG-1, RF NB#1). Not reproduced on 3 Oct 2026, and whether the storage, the timeshift or the widget
  drops them is not known. Related: `track.rs:382` TODO on indexing after an insert before the start.
- 📋 **CORE-19 save-load-file-format**: save a timeline to a file and load it back. Open questions from the
  tracker: the binary format (custom, rkyv in the `TrackPiece` enum, WireWeaver for some blocks), forward and
  backward compatibility, resilience to errors and corrupted files, reading recordings made elsewhere (IOWeaver
  TL-1, N#36; RockFace TL-10, RF N#66). Parquet was the other candidate (N#67 "Saving and loading with Parquet",
  see CORE-39).
- 📋 **CORE-20 track-compression**: compressed storage modes, float XOR, delta, delta-delta; live XOR-diff for
  analog tracks (IOWeaver TL-1 and TL-15, N#36, N#162).
- 📋 **CORE-21 runtime-user-types**: `Ty` defined by the user at run time, saved to and read from files, valid
  only on one `Timeline` so types of different timelines don't collide; WireWeaver is a candidate for describing
  them (N#66). Related: TL-4.
- 📋 **CORE-22 per-record-metadata**: a fixed number of bytes per record for metadata, such as the decoded
  message type; and metadata kept as a plain `Vec` instead of a `Track` (EF sub-tracker, N#66; `track.rs:221` and
  `track.rs:699` TODOs).
- 📋 **CORE-23 aggregate-operators**: generic min / max / avg / sum / count over a track or a time range (EF
  sub-tracker).
- 📋 **CORE-24 query-filter**: a generic filter operator over the data structure, expressions only (EF
  sub-tracker); a query language or syntax on top of it (N#110). Search by number, exact or in a range, trying
  the number kinds asked for (u8, u16, ...) and ignoring a set of known ids (IOWeaver ANA-4, N#96), filtered-only
  views (N#92) and click-to-filter-out (N#73) are its first users. CORE-46 is the search over sequences.
- 📋 **CORE-25 sql-query**: SQL query support (EF sub-tracker).
- 📋 **CORE-26 dynamic-segmentation**: when an iteration visits more than k × the view width in pixels, add a
  segmentation step at the nearest round window size, instead of only the windows given to
  `enable_segmentation` (N#36 "Performance"). Related: CORE-4.
- 📋 **CORE-27 sub-ns-timebase**: a picosecond time base and an initial offset for FPGA captures and RF samples,
  or processing that doesn't depend on the time base at all; several time bases per piece (IOWeaver TL-14, N#116,
  N#36; RockFace TL-13, RF N#199).
- 📋 **CORE-28 clock-domains**: tracks belong to a clock domain; domains shift relative to each other, and one
  track can be stretched to fit the start and stop points of another, with a warning when the stretch looks too
  large (N#36). Clock sync between devices without external wires feeds the same model (N#131, for CAN and
  rePort). The widget side is TL-23.
- 📋 **CORE-29 wall-clock-timestamps**: clock timestamps instead of `Instant`, and the time calculation in
  general; say so when time jumps after a clock change (RockFace TL-4, RF N#44). RockFace BUG-5 "timestamps drift
  over long periods" is probably the same ground (`time.rs:56`, `time.rs:71` TODOs).
- 📋 **CORE-30 track-clear-rewind**: clear all tracks and rewind to 0, keeping the last run when one is running
  (RockFace TL-12, RF N#186).
- 📋 **CORE-31 track-error-notes**: a place on a track for errors that are about the track and not one event
  (a decoder output that failed to serialize, a broken import row), so apps stop logging them and dropping them
  (IOWeaver `decoder_core/src/writer.rs:167` and `csv_importer/i2c.rs:469` TODOs).
- 📋 **CORE-32 timing-instrumentation**: time injection, segmentation and rendering, and graph the numbers (N#66).
  Feeds TL-34.
- 📋 **CORE-41 kind-statistics**: per kind of event (a CAN id, a higher-level protocol id, an I2C address): a
  running total since the start of the capture, since the last device reset or since a chosen time mark (N#87
  "Count of kind"), the count in the previous N seconds, the time of the previous and the next one, and the
  frequency, shown or graphed (N#89; journal 1 Jun 2024). Builds on CORE-23.
- 📋 **CORE-43 triggers**: trigger on some amount of events within a window (N#93) and on a sequence of events
  (N#94); "configurable triggers that catch rare events and show them clearly" was already in the 2024 log
  collector concept (tpm `ideas/P2405-logweaver/notes.md`).
- 📋 **CORE-45 state-tracks**: read a sequence of input signals as a state and inject it as events, such as
  power and sleep states from the power rails (N#53 "State decoder / observer"); a track kind for state
  transitions to hold them (N#36). Drawn by TL-39.
- 📋 **CORE-46 structural-search**: search for a sequence across the events of one or several tracks, such as
  `read(0x13) == 0x21; delay(1ms); write(0x14, 0x00)`. Extractors: register read / write with an optional address
  and value or bitmask, positive or negative pulse with an optional duration, positive or negative edge,
  sequences, OR / AND / XOR, and sources mixed (a write on I2C, then a transmit on USART, then an IRQ pulse). Open:
  a strict syntax that covers all cases, and whether it reads as expressions or as function calls (IOWeaver ANA-2,
  N#30). The extractors that know a protocol come from the app; the engine is here.
- 📋 **CORE-47 virtual-events**: events generated from configurable conditions or a structural search and written
  to a track, to look at them on the timeline (IOWeaver ANA-3, N#45). Needs CORE-46.
- 📋 **CORE-48 late-events-backfill**: after a lost connection, load everything the device recorded meanwhile and
  put it into the past of a live track (N#103 "Real time reload of missed events"); the same for a recording
  pulled from an SD card later, with the ranges that exist on the device but are not pulled yet shown on the
  timeline (IOWeaver DEV-17, N#71; TL-26 draws them).
- 📋 **CORE-49 import-export-formats**: export tracks to CSV, XLS, JSON, RON, Matlab (N#107) and import existing
  formats for analysis or to add to a capture (N#106), VCD / GTKWave among them (N#129). IOWeaver has importers
  for CSV (CAN, I2C) and MDF of its own; what is generic about them would move here. Not the native format, which
  is CORE-19.
- 📋 **CORE-50 bucket-downsampling**: min / avg / max per time bucket for f32 tracks, in tiers (1 s, 1 min, 15 min,
  1 h). Today segmentation only counts the events of a window (`Segment::Group` count), there is no numeric
  aggregation. Wanted by tpm_mesh_dash for its load history (APP-23 there; tpm P2555 `#7oct-1749`). Related:
  CORE-23, TL-20.
- 📋 **CORE-51 sync-track**: a `Track` usable from a plain thread, without the tokio `RwLock` and postage that
  `SharedTrack` brings (tpm P2555 `#7oct-1749`, same consumer as CORE-50).
- 💡 **CORE-42 time-density-index**: an index that keeps a time and the number of events around it, assuming
  lookups of a time window are cheap (journal 1 Jun 2024, written with Arrow in mind). Segmentation (CORE-4)
  already holds counts per window; check what this would add.
- 💡 **CORE-44 causality-analysis**: "probably caused by / probably causes", with a confidence where possible;
  use differences to tell going up from going down, and all permutations when the structure is unknown. With
  user events (TL-25) marked several times as positive and negative, let the system work out the most probable
  cause (N#90, N#95; journal 1 Jun 2024).
- 💡 **CORE-33 contiguous-array-iteration**: return contiguous arrays instead of one element at a time and compare
  the speed; vectorization should give a large gain (N#66).
- 💡 **CORE-34 parallel-segment-inject**: segment and inject data on several tracks at once (EF sub-tracker).
- 💡 **CORE-35 bit-tracks**: tracks of 1-bit and 2-bit values (EF sub-tracker).
- 💡 **CORE-36 periodic-data-tracks**: tracks for periodic data (EF sub-tracker).
- 💡 **CORE-37 expression-tracks**: for tracks that support it, a math expression that produces another track;
  compiled to wasm, a JIT-able scripting language or Python (N#36 "Expressions").
- 💡 **CORE-38 event-compacter**: group similar events, show the first few, then "… N similar", then the latest
  (P2555 backlog). `repeating_sequences` (CORE-7) is the existing piece; IOWeaver ANA-1 wants it wired to a view.
  The patterns to recognise, from N#147: polling (R→R→R→R, W→R→W→R or RS→RS→RS until a different value is read)
  and keep-alive (the same loop that ends in a different write: nothing new was read and something else was done).
- 🔍 **CORE-39 arrow-storage**: "refactor to Arrow" was planned for Oct 2024 (Roadmap v2) and never done; the
  storage went its own way since. Check whether it is still wanted before closing.

## Timeline widget (`TL`)

- ✅ **TL-1 TimelineView**: egui widget drawing a set of tracks against a shared time axis, with pan and zoom
  (`crates/eventfull_timeline/src/lib.rs`).
- ✅ **TL-2 Pluggable per-protocol rendering**: `TooltipDecoder`, `EventDecoder` and `Colorizer` function pointers
  registered by `BinaryFormat`, so a consuming app supplies protocol-specific tooltip text, event painting and
  colouring without this crate knowing about the protocol (`lib.rs`).
- ✅ **TL-3 Hover and tooltips for event groups**: segmented/grouped events show an aggregate tooltip instead of
  one per raw event (`lib.rs`, see CORE-4).
- 🚧 **TL-4 User-type-id based decoders**: a newer `colorizers_new: HashMap<&'static str, Colorizer>` keyed by
  `user_type_id` exists alongside the older `BinaryFormat`-keyed maps; the old ones are still used for
  tooltip/event decoders (`lib.rs:33` TODO "retire old decoders and use user type id").
- 📋 **TL-5 Skip painting tracks outside the visible rect** (`lib.rs:423` TODO).
- 📋 **TL-6 Un-hardcode row height** (`HEIGHT: f32 = 120.0`, `lib.rs:440` TODO).
- 🐛 **TL-7 Grid line spacing can overflow** multiplying `grid_spacing_ns * 100` (`lib.rs:746` TODO, marked
  "panics" in the source). Reproduced at a window of 1e20 ns by the ignored test `bugs.rs`
  `zooming_far_out_does_not_panic`.
- 📋 **TL-8 f16/f64 sample support in the float value renderer**, currently f32 only, silently falls back to 0.0 on
  a decode error instead of showing it (`lib.rs:448-450` TODO).
- 📋 **TL-9 Render delta events as a directional marker** instead of the current shape (`lib.rs:560` TODO).
- ✅ **TL-10 egui 0.33 -> 0.36**: bumped `egui` in `[workspace.dependencies]` (part of vhrd_egui PLT-1
  one-egui-version). Only API change needed was dropping `ui.visuals_mut().clip_rect_margin = 0.0` (the field
  was removed in 0.36; it's zero by default since 0.36's `Window` margin rework, so no visual change)
  (`lib.rs`). Also cleaned up the pre-existing clippy backlog in both crates since clippy now runs against this
  bump too (see CORE-11), including some `eventfull_timeline`-local warnings (too-many-arguments, a redundant
  closure, a collapsible `if`, an identity op, two more let-and-returns, a needless borrow, an unneeded `..`
  pattern) that weren't previously tracked here.

- ✅ **TL-11 kittest-suite**: headless egui_kittest tests drive `TimelineView` in a small example app of synthetic
  tracks (`fill_track`, CORE-18): pan (drag, scroll), zoom (in/out, point under the pointer stays), one row per
  track, tooltip, event-paint and colorizer hooks (by `BinaryFormat` and by `user_type_id`, with the standard-color
  fallback), segmented rendering on a 100k-event track, float plot, hover dimming, three image snapshots. They
  observe state, hook calls (the painter's shapes are not in the AccessKit tree), tooltip labels and pixels read
  back from a wgpu render; snapshots tolerate 40 pixels so they pass on a GPU and on lavapipe, and show a single
  track because of TL-13. `crates/eventfull_timeline/tests/ui/`. Known bugs are `#[ignore]`d tests in `bugs.rs` and
  `segmented.rs` (run: `cargo nextest run -p eventfull_timeline --run-ignored only`). Not covered: the grid and its
  time labels beyond the snapshots, click/double-click (nothing happens, TL-12), `TimelineView` in a real window.
- 🐛 **TL-12 double-click-reset-dead**: double-clicking the canvas sets `zoom_to_relative_ns_range` ("Reset view"),
  but nothing reads that field any more (the code that consumed it is commented out), so the view isn't reset
  (`lib.rs` `interact_with_canvas`).
- 🐛 **TL-13 random-row-order**: `TimelineView::ui` appends tracks in the order `Timeline::iter_random` yields them,
  so with several tracks present at the first frame the row order differs from run to run (after that it is stable).
  Test: `bugs.rs` `row_order_is_the_same_on_every_run` (ignored).
- 🐛 **TL-14 stacked-group-tooltips**: the hover area of a segment is widened to 8 px, so when zoomed out and the
  groups are narrower than that, several neighbours are hovered at once and each opens a tooltip (same pointer
  anchor): they stack. Test: `segmented.rs` `one_tooltip_while_hovering_narrow_groups` (ignored).

Collected on 13 Oct 2026 from the consumers' trackers (see
[Where the collected items come from](#where-the-collected-items-come-from)); none of it is started here unless
the note says so.

- 🚧 **TL-20 analog-track**: a quick plot of numeric tracks exists (Oct 2025, f32 only, see TL-8). Open: auto and
  manual limits, scaling, styling, a plot on a track or on a separate canvas, other plot kinds (enum states, angle
  arrows / 2D orientation, FFT), a "quick graph" button on any numeric value, several values on one chart
  (IOWeaver TL-4 and VIEW-8, N#161, N#50, N#36; RockFace TL-9, RF N#134, N#133, N#154, N#171, N#173, N#177; journal
  1 Jun 2024).
- 🐛 **TL-36 bottom-track-hidden**: the view can't scroll to the bottom track, it stays hidden (RockFace BUG-9,
  RF NB#12; not reproduced on 3 Oct 2026). Related: TL-5, TL-6.
- 📋 **TL-15 pan-zoom-controls**: drag, scroll and pointer-anchored zoom work (TL-1, tested by TL-11). Open:
  keyboard shortcuts, buttons, trackpad gestures and a proper time strip (IOWeaver TL-2, N#158, launch).
- 📋 **TL-16 resize-tracks**: the user resizes a row; plain scaling for most tracks, a changed layout for tracks
  with richer data (IOWeaver TL-3, N#159, launch). Needs TL-6.
- 📋 **TL-17 track-side-panel**: a side panel listing the tracks next to their rows (IOWeaver TL-1, N#36).
- 📋 **TL-18 reorder-tracks**: reorder rows by drag and drop (IOWeaver TL-1, N#36). Needs a stable order first,
  TL-13.
- 📋 **TL-19 track-groups**: collapsible groups of tracks (IOWeaver TL-1, N#36).
- 📋 **TL-21 overview-track**: a small track with handles over a longer time span, to see and move the visible
  window (IOWeaver TL-5, N#164).
- 📋 **TL-22 time-modes-indicator**: time shown as human-readable time, ms or ns; an indicator with T+hh:mm:ss.zzz
  since the capture start, M+ since a marker, and the clock since the last reboot (IOWeaver TL-1, N#36).
- 📋 **TL-23 clock-domain-ui**: a horizontal separator with drag handles between clock domains, no dragging a
  track out of its domain, show the time base of a track and highlight the tracks on the same clock (N#36). The
  storage side is CORE-28.
- 📋 **TL-24 comments-annotations**: a comment pinned to an instant or a range, colours on events, jump between
  comments, measurements, text boxes and arrows; overlays pick a position that doesn't collide with others
  (IOWeaver TL-7 and TL-8, N#78, N#127, N#66).
- 📋 **TL-25 user-event-injection**: the user drops an event on the timeline by click or key, to help find causes
  (IOWeaver TL-9, N#95).
- 📋 **TL-26 capture-ranges**: draw the active ranges of a track, capture / no-capture and error ranges, and
  connect / disconnect as cut ends of the track (N#66, N#36; RockFace SRC-1, RF N#181). The data is already there
  (`set_active`, CORE-3; see CORE-14).
- 📋 **TL-27 jump-navigation**: jump to the next / previous / first / last event by button and arrow keys, a
  short toast saying how far the jump went, jump here from a list view or a search, Go To (N#36 "Navigation";
  IOWeaver ANA-5, N#121). Also by kind: jump to a similar event (N#86), to the previous / next of the same kind
  (N#88), of the same transaction, the same id or length, the next error, the next event on a different track
  (N#64 "Buttons to go backwards/forwards").
- 📋 **TL-28 highlight-and-dim**: dim parts of a track or whole tracks, highlight single events, groups and time
  ranges, driven by search results or by a decoder's results in another track; blink on a search result (N#36
  "Highlight"; IOWeaver ANA-6, N#124). Hover dimming exists (TL-11 tests it).
- 📋 **TL-29 rollback-slider**: a handle that sets a virtual end of the capture and hides everything after it,
  with pause and resume, and a switch back to real time; needs the data processing behind it (N#36 "Rollback";
  IOWeaver TL-10, N#133, for CAN).
- 📋 **TL-30 density-view**: density of event clumps as a count, brightness, colour or a tiny histogram, and a
  density mode on the vertical axis like a chart (IOWeaver TL-13, N#97, N#36). Or encode it into the vertical
  line itself with dots or stripes, and spread the clump out when zoomed all the way in or when there is room;
  where decoded numbers exist, draw the clump as a candle like on a trading chart (N#97; journal 1 Jun 2024).
- 📋 **TL-31 transpose-waterfall**: tracks run from top to bottom (waterfall); a table mode that removes the gaps
  between events; sub-track columns with headers and resize handles (IOWeaver TL-11, N#160, N#36).
- 📋 **TL-32 striping**: alternating stripes in the timeline (IOWeaver TL-12, N#63).
- 📋 **TL-33 timing-overlay**: timing requirements drawn on top of the signals of a track (IOWeaver TL-1, N#36).
- 📋 **TL-34 debug-overlay**: piece ranges, data sizes, overlapping events in another colour and their count in
  the track stats, the segmentation level in use and the number of elements in view, stats of the hovered track
  (N#36 "Debug" and "Performance"; RockFace `main_window/status_bar.rs:27` TODO). Numbers from CORE-32.
- 📋 **TL-35 hover-snapping**: widen the hover window when nothing else is around, snap better to single events
  or raise their minimum width to 3-4 px, show some of the real data when hovering a group (in a scroll area),
  and no tooltips at all when more than a few events overlap (N#66, N#36; `lib.rs:558` TODO). TL-14 is the bug
  this would also fix.
- 📋 **TL-39 builtin-track-renderers**: ready-made rendering for the kinds every app has, so each app doesn't
  write its own: bytes of a stream (USART), text and log lines with level and module, state transitions (CORE-45),
  notes at a time. Protocol frames (CAN, I2C) stay with the app's decoders (N#36 list of track kinds; RockFace
  LOG-8 plain-text track, RF N#120).
- 📋 **TL-40 colour-by-event-type**: ask a track for the colour or the type of an event, so a track can be
  coloured by event kind and not only by flags (N#36 "Color coding"). Errors and warnings already propagate up
  through the flags of a group (CORE-4), and `Colorizer` is the hook (TL-2, TL-4).
- 💡 **TL-41 hdr-charts**: HDR output for charts and FFTs (N#143).
- 💡 **TL-37 phosphor-glow**: float tracks drawn like an oscilloscope's phosphor (IOWeaver TL-16, N#163; EF
  sub-tracker).
- 💡 **TL-38 media-tracks**: pictures, video frames, a 3D orientation view (a rotating model) and stack traces
  as track content (N#36).

## Build and CI (`BUILD`)

- ✅ **BUILD-1 test-and-ci-foundation**: `justfile` (`default` lists, `test` = `cargo nextest run` + doctests, `lint`
  = `cargo fmt --check` + `cargo clippy -D warnings`, checks only; `snapshots`, `install` = deploy-profile build,
  `deploy` = refuse on local changes, `pull --ff-only`, build, test; libraries are not installed anywhere),
  `split-debuginfo = "unpacked"` for dev and test, `[profile.deploy]`.
- 🚧 **BUILD-2 ci-workflow**: `.github/workflows/ci.yml` (one Linux job: `just lint`, `just test`, software wgpu
  renderer via mesa lavapipe, cached toolchain/target) is written but **`workflow_dispatch` only**: there is no paid
  GitHub plan to run Actions on this private repo (user, 13 Oct 2026). The checks run locally through
  `just lint` and `just test`, which cover everything the workflow does. Never run on GitHub, so untested there;
  to enable it add `push`/`pull_request` triggers.
- 📋 **BUILD-3 core-test-depth**: property tests for segmentation and range queries against a naive model,
  `TrackSink` / dispatcher under concurrency, criterion benches on millions of events with a regression check (tpm
  P2555 `#13oct-1537e`).
- 📋 **BUILD-4 cd-and-downstream-check**: rustdoc built and checked, and a check that IOWeaver and RockFace still
  build against this repo's `main` (tpm P2555 `#13oct-1537f`). Tagged releases already come from `tpm land`.

## Event table (`TBL`)

A second view of the same tracks: events as rows. The prototype's `eventfull_table` crate was an empty stub and
was dropped (see below); IOWeaver plans this view as VIEW-6 on egui_tabular. Whether it becomes a crate here or
stays in the apps is open; what it needs from `eventfull_core` is tracked here either way.

- 📋 **TBL-1 event-table-view**: events as a growing table with filters, sorting and search results (IOWeaver
  VIEW-6, N#64, for CAN and rePort, launch). From the tracker:
  - table decoders: per track, the number of columns and the type of each; getters into a variant with a standard
    cell UI for standard types, a user UI function for a custom type;
  - several track types in one table: common columns as usual and the rest in a one-cell representation
    (standard, or a custom single-cell UI); three modes: common plus single cell, single cell only, regular only;
  - colour follows the tracks, the flags, the source track, the kind, or is set by hand;
  - filters by standard column type, and a custom filter a track type provides; click-and-filter-out (N#73) and
    separate views of only the filtered events (N#92);
  - sort by time, up or down; stick to the end for live data (an open range);
  - buttons to go backwards and forwards (the list is in TL-27), and click a row to jump on the timeline;
  - "races": vertical lines in a tool column showing relations between rows (`races()` gives the races and their
    spans, `get_race_info()` per row the race id);
  - striping every n rows (N#63), a comment or colour on one event or on all of a kind (N#78), flag and count
    chosen events with given data or a range of it in a small custom table (journal 1 Jun 2024).
- 📋 **TBL-2 track-overview-table**: a table and tree of the tracks: sizes, counts, whether there are errors,
  whether a track is being saved to disk after some time or limit, a blink when new events arrive, and the
  relations: which data comes from where, through which decoders and hardware (IOWeaver VIEW-9, N#148, for CAN and
  rePort). `TrackStats` (CORE-2) has the counts.

## Where the collected items come from

On 13 Oct 2026 everything about the event storage and the timeline widget was collected here from the consumers'
trackers, which had carried it since before the split. Each collected item names its source:

- **IOWeaver `XX-n`**: [io_weaver](https://github.com/vhrdtech/io_weaver) `FEATURES.md`; **N#n**: its Notion
  tracker (tpm `prj/P2482-ioweaver/notion-tracker.md`; N#36 is the "Track / Timeline View" page, N#66 the
  "Real time data structures" item).
- **RockFace `XX-n`**: rockface `FEATURES.md`; **RF N#n** / **RF NB#n**: its Notion features and bugs (tpm
  `prj/P2536-rockface/notion-tracker.md`).
- **EF sub-tracker**, **Roadmap v2**, **P2555 backlog**: tpm `prj/P2555-eventfull/notion-tracker.md` and
  `notes.md`; **tpm P2555 `#id`**: a task in tpm `prj/P2555-eventfull/tasks.md`.
- **journal 1 Jun 2024**: `~/sync/db/Journals/2024/2024_06_01.md`, the first list of event-view and timeline
  ideas ("can weaver").

A second pass the same day read the whole IOWeaver tracker (144 features), not only its Timeline section, and
added what sits on the storage without being a timeline feature: search, triggers, statistics, import / export
and the event table. The Notion workspace itself was exported and curated on 3 Oct 2026 without keeping a raw
copy (tpm `notion-import.md`), so a page that isn't in those snapshots is not here either; the "DB bookmarks" that
N#36 points to for compression modes are one such gap.

The apps' own files still list these items; they were not edited. From here on the item here is the one to
update, and the app's line should become a pointer to it.

### Related items that stay in the apps

They use the timeline but know a protocol, a device or an app's UI, so they are not tracked here:

- Protocol decoders and what they put on tracks: IOWeaver DEC-1 (decoding core; its "yield before rendering"
  needs nothing from this repo yet), DEC-2 (I2C, CAN); RockFace TL-1 (target state, probe, RTT, defmt tracks), TL-2
  (defmt timestamps and timeshift), TL-7 (split the defmt track), TL-8 (tracks per MCU).
- Reset detection: IOWeaver TL-6; RockFace TL-3, TL-5, TL-6, TL-11.
- Other views fed from tracks: count view (IOWeaver VIEW-3, N#42), bus load (VIEW-5, N#98), register viewer
  (VIEW-7, N#29), widget grid, gauges and LEDs (N#41, N#99-N#102, N#134), hex and ASCII viewers (VIEW-11, VIEW-12),
  rerun for 3D data and pictures (N#51). The event table and the track overview are tracked here as TBL-1 and
  TBL-2, the plot as TL-20.
- Search and analysis: the engines are here (CORE-24, CORE-41, CORE-43, CORE-46, CORE-47, CORE-38); the app keeps
  what knows a protocol, such as register extractors for I2C, DBC for CAN (N#109) and the UI around them.
- Recording and replay: IOWeaver DEV-17 (recorded-but-not-pulled data on the timeline), TX-7 (replay onto the
  timeline).

### Consumer notes

- RockFace still takes both crates by path from `../io_weaver/crates/eventfull_*`, which no longer exist there
  since the split; it has to move to the git dependency on this repo (rockface `Cargo.toml`, seen 13 Oct 2026).
- IOWeaver `windows/mdf_importer.rs` calls `Timeline::try_push_track`, which this repo doesn't have (`insert`
  returns `Option<TrackId>`), so that file may be stale; IOWeaver FILE-2 tracks the panic there.

## Dropped and superseded

- ❌ **eventfull_table**: a `cargo new --lib` stub (unimplemented, commented out of the old repo's own workspace)
  from the pre-IOWeaver prototype, reachable in git history (`crates/eventfull_table` at the `cde206f` graft
  point) but not carried forward as a current crate.
- 💡 **basic_timeline_view example**: the pre-IOWeaver prototype's `examples/basic_timeline_view`
  (`eframe` demo app) doesn't build against the current `Timeline`/`TimelineView` API (`try_push_track`,
  `TimelineOptions` as a separate argument and the `ui()` signature all changed since Apr 2025). Reachable in
  git history at the same graft point; porting it forward to a current example is an idea, not scheduled.
