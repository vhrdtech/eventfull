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

## Dropped and superseded

- ❌ **eventfull_table**: a `cargo new --lib` stub (unimplemented, commented out of the old repo's own workspace)
  from the pre-IOWeaver prototype, reachable in git history (`crates/eventfull_table` at the `cde206f` graft
  point) but not carried forward as a current crate.
- 💡 **basic_timeline_view example**: the pre-IOWeaver prototype's `examples/basic_timeline_view`
  (`eframe` demo app) doesn't build against the current `Timeline`/`TimelineView` API (`try_push_track`,
  `TimelineOptions` as a separate argument and the `ui()` signature all changed since Apr 2025). Reachable in
  git history at the same graft point; porting it forward to a current example is an idea, not scheduled.
