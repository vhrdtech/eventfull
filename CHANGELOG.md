# Changelog

All notable changes to eventfull are recorded here, newest first. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

[FEATURES.md](FEATURES.md) holds the current status of
every feature; this file only records what changed. IDs in parentheses (`CORE-1`, `TL-1`) refer to FEATURES.md.

All crates share one version (`[workspace.package]`). History before the split is in
[IOWeaver](https://github.com/vhrdtech/io_weaver)'s own history (`crates/eventfull_core`,
`crates/eventfull_timeline`), carried over here with `git filter-repo`.

## [Unreleased]

### Added

- **Breaking:** `KeepNow` has `unsynced`, `behind` and `waits`, what the writer waited for (`WriterWaits`); literals add them (CORE-277).
- **Breaking:** `OpLog` tells the thread of each operation and holds syncs back; `FileOp` and `Loses` have new variants (CORE-277).
- **Breaking:** `StoreError::TrimUnopened`, for a trim refused as the pieces left would not open; exhaustive matches need it (CORE-292).
- `Refused::PieceHeadAboveMax`: a project file whose first block says it is longer than any head (CORE-139).
- Play goes slower than real time, down to 1 ns of data per second, at an exact ratio (TL-397).
- Shift+J (`transport.slower`) goes one step slower; the speed menu lists slow speeds, or why one is off (TL-397).
- `Transport::set_slow_play` says what a host's player does below real time; until it is called, slow speeds are refused (TL-397).
- `eventfull_player` shows the picture below real time without sound; `Player::place` is its exact playhead (TL-397).
- `ViewState::drive_by_moment` takes a host's playhead between two ticks (TL-397).
- `StoreOptions::opened_runs_bytes_max` bounds the runs a store keeps open by their bytes, 256 MiB by default (CORE-291).
- `StoreOptions::run_facts_bytes_max` bounds what a store knows of closed runs apart from their files, 128 MiB by default (CORE-291).
- `Store::kept_runs` tells the opened runs kept, their bytes, and how often a run was opened (CORE-291).
- `eventfull_marks_api`: what a window asks about a project and how it is answered, wire `w0.0` (SRC-2).
- `eventfull_source`: `ViewSource`, one trait for a project here or elsewhere; `Laid` shows own edits at once (SRC-3).
- `eventfull_home`: `LocalSource` answers a window from an open store, `Answerer` gives the pages (SRC-4).
- `Home` answers many windows over links, each with a `Grant` that can change while connected, within `HomeLimits` (SRC-4).
- `FarSource`: a `ViewSource` over a link that may be late, break, repeat and reorder (SRC-5).
- `ProjectFile::with_state` reads a project's state in place, without a copy (SRC-4).
- `Store::has_overview`: whether an overview is left of items that a keep rule dropped (SRC-4).
- The cursor, selection, snaps, jumps and play hold exact points between ticks; calls in whole ticks stay (TL-396).
- `ViewState`, `Selection`, `StepClock` and the jump and snap functions have exact calls, named with `_moment` (TL-396).
- `MomentSpan`, a stretch between two exact points; its whole ticks are those around it (TL-396).
- **Breaking:** `Shared::cursor_exact` and `skim_exact`; code that builds a `Shared` by all its fields adds them (TL-396).
- **Breaking:** `NextMatch`, `WindowResponse`, `Click`, `CursorMove` and `TimelineResponse` carry exact places; literals add them (TL-396).
- A click snaps to a track on another clock, and jumps and selections cross to it exactly (TL-396).
- `LaneView::jump_moments` and `CommandEnv::step_moment` let a host's own lanes give exact stops (TL-396).
- **Breaking:** `LaneActionGroup::Orientation` puts a host's entries in the Orientation group of a lane's menu; exhaustive matches add it (TL-389).
- A lane's menu says a mounting off right angles as roll, pitch and yaw in degrees (TL-389).
- `Turn::roll_pitch_yaw`, `Turn::words` and `AxisDirection::along` give a turn's angles, their words and a direction's axis (TL-389).
- `Moment`, an exact point between two ticks, and `ExactTicks`, the exact difference of two (CORE-62, CORE-27).
- Zoom reaches 1 fs; `clock_time` and `duration_exact` write exact points and differences (TL-201).
- `MapSegment::map_moment`, `unmap_moment`, `ClockMap::convert_moment` and `convert_moment_back` convert one and tell where they rounded (CORE-62).
- `MomentDef`, the wire form of a `Moment`; `eventfull_time` is on wire `w1.2` (CORE-62).
- The settings of seven producers are on wire `w1.1`, unchanged, as they name `eventfull_time`'s types (CORE-62).
- **Breaking:** `ConvertError::OneWay`; an exhaustive match adds it (CORE-62).
- The readout bar, ruler, cards and jump tips say exact cursor and selection places between ticks (TL-396).
- **Breaking:** `Pointed`, `QuickCard`, `LaneCard` and `ItemsCard` (their `cursor`), `CardLine::Distance` and `CardClock::distances` take a `Moment` (TL-396).
- **Breaking:** `Pointed::skim` is new; `CardClock::moment` and `stretch_moments` write exact places (TL-396).
- `Store::require_need` states for good what readers of a project must understand; `Store::project().needs()` lists it (CORE-290).
- `ProjectOptions::needs_known` lists the needs a host understands; a project with another is refused by `NeedsRefused` (CORE-290).
- A project with a need states core wire `w4.32`, so older builds refuse it; others stay as before (CORE-290).
- **Breaking:** New variants `Call::Need`, `SlotKey::Needs`, `Slot::Needs`, `UserRefusal::Need` and `StoreError::Needs`; exhaustive matches add them (CORE-290).
- `NotedFiles::of_writer` and `NotedFiles::bytes_read` count what a store opened to write reads (CORE-289).
- What a keep rule lets go of leaves a thin overview; `KeepRule::overview`, on by default, turns it off (CORE-277).
- `Store::overview` and `Store::overview_bytes` read the overview and its size; reads of data still answer the hole (CORE-277).
- `Dropped::overview` and `KeepRefusal::BadOverview`, core wire `w4.30`; literals and exhaustive matches add them (CORE-277).
- A lane draws the overview of dropped data pale under its hole; word and card say so (TL-395).
- `Timeline::set_keep_actor` names who keeps by hand, for a host without an editor (TL-395).
- `HoleMark::has_overview`, `EventLane::gone` and `SeriesLane::gone`; code that builds a `HoleMark` states it (TL-395).
- **Breaking:** `Change::Project` has `tracks`, those its calls touched; code that builds or compares one states them (CORE-286).
- **Breaking:** `Change` is no longer `Copy`: match on a reference or clone it (CORE-286).
- `TouchedTracks` names up to `TOUCHED_TRACKS_MAX` tracks, else all; `ProjectModel::touched` gives those of an entry (CORE-286).
- A subscription more than `TOUCHED_ENTRIES_MAX` calls behind is told that any track may have changed (CORE-286).
- Cursors, packet readers, lanes and the storage page read again only when a call touched their tracks (CORE-286).
- `Store::lane_items` answers items of many lanes over ranges at one version, with stamps that tell which changed (CORE-288).
- Keep rules in a project file: a track's pieces are files in a folder, the oldest deleted (CORE-277).
- A project with a track in `Pieces` needs core wire `w4.27`; an older build refuses it (CORE-277).
- A keep rule's window is in memory by default; kept pieces move to disk, a close writes the window (CORE-277).
- `KeepOnDisk::Window` writes the whole window to disk; `KeepRuleSet::writes_window` tells it (CORE-277).
- **Breaking:** A close that the disk refuses fails with `StoreError::CloseWaits` and loses nothing; call it again (CORE-277).
- **Breaking:** `Store::close` and `ProjectFile::close` stay open when they fail with `CloseWaits`, or a run's inputs don't read (CORE-277).
- **Breaking:** `ProjectFile::close` and `close_told` take `&self`; a function path to them becomes a closure (CORE-277).
- **Breaking:** `close_losing_unwritten` gives up what the disk refuses; `RunClosed::lost` tells it, and literals add it (CORE-277).
- `close_waits` of a writer, a store and a project tells what a waiting close has left, by track (CORE-277).
- A close writes what kept stretches name before the rest, over all runs of a store (CORE-277).
- `OpLog::give_room` bounds the bytes that pieces moved from memory may take, as a full disk does (CORE-277).
- A track's data that was in memory alone when its writer stopped is a hole that says so (CORE-277).
- **Breaking:** `KeepNow` has `in_memory`, `written` and `unwritten`, pieces the disk refused (`Unwritten`); literals add them (CORE-277).
- **Breaking:** `FileOp` of `OpLog` has `Rename` and `SyncFolder`; `OpLog::refuse_syncs_of` fails one file's syncs (CORE-277).
- **Breaking:** `Rescanned` has `came_between`, pieces that came behind newer ones; sources of pieces state it (CORE-277).
- `PieceSources::bytes_here` counts the bytes a source holds in memory (CORE-277).
- A keep rule's card tells what is only in memory and what was written; a refused write warns (CORE-277).
- `OverHoles` lets a `ChainFollower` go on past missing pieces; `StoreFiles::follow` of other files wraps theirs (CORE-277).
- `Judge::makes` names a track a judge writes: its mark is saved only after that data is on disk (CORE-277).
- Judges' marks outlast a restart; `Store::let_judge_go` lets go of a saved judge by its name (CORE-277).
- `NoJudge::TooManyOutputs`, `NoKeepRule::NothingOnDisk` and `Refused::TwoPlaces`; an exhaustive match adds them (CORE-277).
- `Store::keep_now` tells piece files whose delete failed, as `Undeleted` (CORE-277).
- `Store::hole_judges` names the judges that were behind when an item went unseen (TL-395).
- `Store::keep_rule`, `kept_spans`, `kept_stretch` and `rule_gone_to` read a track's keep rule without a copy of its state (TL-395).
- `Store::keep_by_hand` keeps stretches of several tracks as one; `Store::hold_kept` lets a stretch go, undoable (TL-395).
- `eventfull_view::keep` has the texts of a keep rule's sign, settings and kept stretches for an app's own dialog (TL-395).
- `Store::is_kept_full` tells that kept data of a track went, or was refused, at the limit of its rule (TL-395).
- `Store::newest_start` tells the newest item of a track, also while an earlier one may still come (TL-395).
- A lane shows kept stretches as bars; a click goes to the item, a right click lets one go (TL-395).
- A lane under a keep rule shows where its window ends; its head has a sign with the rule (TL-395).
- `keep.just_happened` (Shift+K) and `keep.selection` keep data by hand, also from the selection's menu (TL-395).
- `Timeline::keep_selection`, `keep_what_happened` and `let_kept_go` do it for a host; `TimelineResponse::edit` tells the entry (TL-395).
- The bench `remote-look` measures one track, 60 lanes, pans, a live tail, steps and memory (CORE-247).
- `Timeline::items_under_pointer` names the items under the pointer and says when a read is out (TL-364).
- `GpuLanes::set_track_model` names a model for one track, so tracks of one label can differ (TL-390).
- **Breaking:** `ModelAsk` has a `track` field; a host that builds one states it (TL-390).
- VCD export of banks of digital signals: format `vcd-signals` with scopes, buses, `x`, `z` (CORE-232).
- Export modules take banks as recorded blocks; exhaustive matches add `ShapeKind::SignalBlocks` and `Shape::SignalBlocks` arms (CORE-232).
- `KeepRule::around`: a keep rule keeps the data around errors or warnings, by margins; empty by default (CORE-277).
- `Store::around_judge` and `AroundItems` keep the data around a decoder's flagged items, by the margins of the rule (CORE-277).
- `KeepNow::around` counts stretches named, cut and refused, and items not looked at; literals add it (CORE-277).
- A pipeline job is a judge of its live inputs, over restarts: the data around its errors stays (CORE-277).
- `StoreRuns::with_judge_name` names a job as a judge; without it the name is that of its attachment (CORE-277).
- `Runs` has `for_job`, `worked` and `over`, with defaults; runs that wrap others pass them on (CORE-277).
- A feed carries banks of digital signals, live and after a restart, with every signal's level at the start (FEED-11).
- `Attached::wanted` lets a module ask for some signals of a bank only (FEED-11).
- A pipeline takes banks of digital signals with `takes_signals`, each signal as `SignalRead`, and gives banks with `gives_signals` (FEED-11).
- `Planning::only` picks signals of a bank, `Planning::bank` plans one; `Outputs::change` and `lose` write it (FEED-11).
- `check_pipeline` covers banks: `Tape::bank` makes one, and gaps are put into it (FEED-11).
- A reader module records banks of digital signals: `Recording::change`, `lose`, `advance`, and `gap` for a whole bank (DATA-10).
- `check_recordings` covers banks: `RecordedTrack::bank` tells what each signal did, however the feed was cut (DATA-10).
- The guide to modules tells how a reader writes digital signals (DATA-10).
- `BankCursor` of `eventfull_store` reads a bank from a tick on, sealed and open, and goes on as it grows (FEED-11).
- The bench `remote-look` takes `RUNS=`: a gathered project of many runs, each step measured apart (CORE-247).
- `ReadView::answered` and `SourceView::answered` tell whether something a view lacked came; an own `SourceView` adds it (CORE-247).
- `Store::read_joined` and `Store::late`: an events track of a run read with its late items in place (CORE-278).
- `StoreOptions::late_index_bytes_max`: most memory for the times of late items, 256 MiB by default; literals set it (CORE-278).
- `LaneState::LateLeft` and a lane's light say which late items are not shown and why; matches add it (TL-388).
- `EventsProducer::late_left`: late items a rate or histogram leaves out, also noted in its run; another producer adds it (CORE-279).
- `eventfull_packets_ffmpeg`: FFmpeg's demuxers, encoders and decoders over packet tracks, in a crate of its own (TL-124).
- `PacketReader` reads a run's packet tracks in decode order without FFmpeg: seek, gaps, a run still written (TL-124).
- `LiveTape::segment` of `eventfull_packets` takes packets that any source gives, through `LiveSegment::packet` (TL-384).
- `TrackFile::open_read` reads a packet track by whole chunks, without a mapping; a page reads every track so (TL-124).
- `SealedChunk::of_chain` reads one sealed chunk of a closed run whole (CORE-255).
- `eventfull_packets` builds for wasm32 (TL-124).
- `ToPacket`: `PacketWriter::push` takes the `PacketIn` of either crate (TL-124).
- `own_params`, `own_side_data`, `packet_bytes`, `ticks_of` and `REORDER_FRAMES_MAX` in `eventfull_packets` (TL-124).
- `eventfull_signal`: digital signals read as level changes with gaps, wires picked, signals joined over clocks (CORE-274).
- `eventfull_signal_store`: a series of bits of a run, live or closed, read as a digital signal (CORE-274).
- Tracks of ww_tape's levels chunks survive every read, recovery, compact, spill, copy and prune (CORE-284).
- `RunWriter::add_bank_track` writes a bank of digital signals: changes per signal, gaps, pauses, open changes seen live (CORE-284).
- `RunReader::bank` and `RunSignals::bank` read a bank, live or closed, its signals as `SignalRead` (CORE-284).
- `ColumnsFill` in `eventfull_signal` builds columns from a source's own overview; `FactBuf::new` and `ChangesBuf::clear` are public (CORE-284).
- A series of bits read as a signal answers columns and neighbouring changes from its bit summaries (CORE-276).
- `BankSignals::early` and `BankSignals::first_tick` say where a bank begins, live and closed (CORE-284).
- `BankSignals::def`: a bank's names, scopes and widths; its signals say how early a change may lie (CORE-284).
- `ColumnsFill::pass_end` and `take`, `columns_by_changes`, `next_change_by_changes`, `prev_change_by_changes` in `eventfull_signal` (CORE-276).
- `eventfull_signal_view`: digital signals laid out as lanes without egui: levels, buses with values, strips of many signals (TL-394).
- `LaneView::logic`: a view lane gives a signal lane it laid out; the widget and `GpuLanes` draw it (TL-394).
- `Texts::push_with` writes a text in place (TL-394).
- A bank of digital signals gets lanes by itself, in groups by scope; a folded scope is one strip (TL-394).
- `SignalLane` and `SignalSource`: an app's lane of signals it picks from banks and series of bits (TL-394).
- The card, the values beside the cursor and `[` / `]` name a signal's state and go from change to change (TL-394).
- `Tracks::banks` and `BankFacts`: the banks of digital signals a store shows, in each run (CORE-284).
- `eventfull_samples::logic`: a small design as a bank, closed or live, for tests and two gallery pages (TL-394).
- `ChainReader::visit_bits` gives a series' packed bits in place; `Store::may_grow` says whether a run may get more data (CORE-274).
- `eventfull_camera_in`: a camera input contract with cameras, formats, controls, marked frames, typed refusals and a fake camera (CAM-1).
- `eventfull_camera_v4l2`: cameras on 64-bit Linux through Video4Linux, not yet run on a real camera (CAM-2).
- `eventfull-camera-check` lists cameras, shows formats, sets controls and measures a stream; a real camera needs `--open-camera` (CAM-3).
- `Timeline::set_filter` dims what does not match in a lane of any kind; the layout stays (TL-387).
- `eventfull_view::filter`: which items or stretches of a lane match a filter, judged in pieces on a worker (TL-387).
- `eventfull_matches`: those results without the view, for a judge of its own; no_std (TL-387).
- `eventfull_filter::Judge` makes such a result of an events track by a field, also live, without writing a run (TL-387).
- `Timeline::jump_to_match`, `find_match` and `filter_state`: the next match, or why there is none, and the count (TL-387).
- Alt+`[` and Alt+`]`, `nav.previous_match` and `nav.next_match`, and buttons near a lane's ends step between matches (TL-387).
- `SmallLane::filter` and `SmallLaneAnswer::filter`: a small lane behind a filter (TL-387).
- `Shape::entries`: a module names menu entries for lanes, selections, tables and devices in its shape file (MOD-29).
- `menu_entries` in `eventfull_module_host` lists them, each with its known places or why it is off (MOD-29).
- `Module::entry` in every author's kit adds a menu entry; the guide to modules explains them (MOD-29).
- `Source` in `eventfull_pipeline`: a pipeline without inputs, whose items come from outside as they happen (MOD-30).
- `Openers`, `Opener` and `Job::with_openers`: the app opens what a source names, once the person agreed to its values (MOD-30).
- `PermissionKind::Opener` and `Grants::openers`: a module asks for what the app opens; off until granted (MOD-30).
- `GapCause::SourceLost` and `SourceLostUncounted`: what a live source lost, kept in the run as `LeftOutCause` (MOD-30).
- `SetKeepRule`, `KeptStretch` and `Dropped`: rules by which a track's old data goes; a memory store applies the window (CORE-277).
- `EventsChain::Pieces`, `SeriesChain::Pieces` and `BankChain::Pieces` give a memory store's track its own pieces, as keep rules need (CORE-277).
- A keep rule lets go of a bank's chunks without changes; `DroppedSpan` may hold ticks without items (CORE-277).
- `Store::set_keep_rule` sets a rule and says what keeps it from taking effect; `Store::held_past_rule` lists such tracks (CORE-277).
- `Store::dropped_by_rules` and `HoleWhy::Dropped` tell what a rule let go of, with the rule and the reason (CORE-277).
- `KeptStretch::instead_of` names the stretch that gives its place at 4096 of them; a late item keeps its own (CORE-277).
- `Holes`: a track's holes found by item number or by tick; holes of late items may overlap in time (CORE-277).
- `RunState::keep` tells a run's rules, kept stretches, holes with their reasons, and what was not kept (CORE-277).
- A keep rule lets go of pieces behind a kept stretch or behind data from before the rule too (CORE-277).
- `KeepRule::kept_max` is enforced: further stretches are not kept, or the oldest go, as the rule says (CORE-277).
- `dropped_between` of `ChainReader`, `EventReads`, `TrackSnapshot` and `EventCount` tells the holes between held items (CORE-277).
- `KeepState::held_by`: the ticks each kept stretch holds of a track, and what asked for it (CORE-277).
- `Store::add_judge`: data past a keep rule's window goes once every judge of its track passed it (CORE-277).
- A judge behind by `KeepRule::wait_max`: the oldest data goes as `Unjudged` or the run stops, by the rule (CORE-277).
- `Store::keep` keeps a stretch and tells what of it was gone; `Store::keep_now` tells what a track holds (CORE-277).
- `Store::take_judge_notices`: judges that hold data, let it go unseen or stopped a run, each told once (CORE-277).
- `Now::utc`, `Linked::with_opens`: a source built into the app gets the time of day and what was opened (MOD-30).
- A project on another PC fetches exact ranges, many in one request: its first look needs far fewer bytes (CORE-247).
- `StoreFile::bring_exact` asks for named ranges in one request; `StoreFile::is_here` says whether bytes are here (CORE-247).
- `EventReads::lacking_times` and `bring_times`: the item times that are still on another PC, and a request for them (CORE-247).
- `EventReads::bounds`, `segments_by_leaf` and `may_be_away`: reads that settle for summaries of 2048 items (CORE-247).
- Dense event lanes of another PC draw first from summaries, marked `coarse`, then become exact by themselves (TL-378).
- `TimelineOptions::refine_bytes` limits what a view fetches for that, 4 MiB by default; `LaneReader::set_refine_bytes` too (TL-378).
- `EventLane::coarse`, `Timeline::lane_coarse`, `Timeline::refining` and `SmallLaneAnswer::coarse` say what is not exact yet (TL-378).
- `JoinedReads` has `bounds`, `lacking_times`, `bring_times` and `segments_by_leaf`: late items count in blocks of another PC (CORE-278).
- `JoinedReads::unplaced` and `EventLayers::unplaced` name a late item whose place needs times of another PC (CORE-278).
- The bench `remote-look` measures bytes and round trips of a look at a project on another PC (CORE-247).
- `eventfull_orientation`: how a track's numbers say an orientation, saved at `settings/orientation/TRACK`, and its turn (TL-389).
- A filter's path names a place in an array or tuple (`q.0`); short arrays are listed too (TL-389).
- A lane's menu draws a series, a struct's items or several tracks as an orientation, kept with the track (TL-389).
- `Timeline::set_path_writer` and `PathWriter`: a host writes the menu's orientation choice itself, under its person's undo (TL-389).
- A track's info says its orientation's convention in words; a lane's head tells a wrong length (TL-389).
- `IconPainter::model` draws a named model turned; its default body draws three axes, so painters need no change (TL-389).
- `OrientationIcon` and `orientation_parts` in `eventfull_view::icons` draw orientations outside the timeline too (TL-389).
- `IconRenderer::fields` and `note`: a renderer reads an item's fields and tells what is wrong with a value (TL-389).
- `eventfull_call_api`: a menu entry calls its module, which answers with one sentence or an error (MOD-31).
- `eventfull_call_module` and `eventfull_call_program`: the author's kit for calls; the guide to modules has "Write a call" (MOD-31).
- `eventfull_call_host`: `Ready`, `PersonsYes` and `Caller` check a call, ask the person and make it once (MOD-31).
- `eventfull_call_testkit`: `check_calls`, `run_call` and `check_stops` test a module's calls (MOD-31).
- `Program::long_call` in `eventfull_module_client`: a call with reports and a cancel (MOD-31).
- An orientation's icons are shaded 3D models where `GpuLanes` draws; without a GPU the axes stay (TL-390).
- `GpuLanes::set_model` shows an app's own model for a track's label; `model_stats` and `model_bytes` count the work (TL-390).
- The card over an orientation shows its model large, following the pointer or the dragged playhead (TL-390).
- That card also shows a track on another clock: one mapped, or one in its own lane group (TL-390).
- `SurfaceProvider::models` and `ModelProvider`: a provider draws turned models; the default draws none, so providers need no change (TL-390).
- `IconLane::only`, `MODEL_EYE` and `paint_pose` in `eventfull_view::icons`: one icon at a tick, for a card (TL-390).
- Digital signals on a finer clock than the view's draw, jump and show values at their exact places (TL-394).
- `SignalRoute`: a signal's clock with its map to the view's; `LogicRow::set_route` places a row by it (TL-394).
- `neighbour_moments`, `span_on_view`, `LogicRow::state_at_moment` and `LogicLane::tell_cursor_moment` take exact places (TL-394).
- `SignalLane::with_signal_on` takes an app's own signal with its route; `with_signal` stays (TL-394).
- `StripSignal`: `ScopeStrip::lay_out` takes signals of several clocks; plain signals still go in as they are (TL-394).
- A free click lands on ticks of the digital signals shown, where the zoom tells them apart (TL-394, TL-396).
- **Breaking:** `ViewHit::span_moment`, the exact stretch a click selects; code that builds a `ViewHit` states it (TL-394).
- **Breaking:** `ViewCx::cursor_moment`, the cursor's exact place; code that builds a `ViewCx` states it (TL-394).
- `TimeAxis::moment_at`, `StepClock::mapped`, `stop_gap` and `gap_around`, for lanes that place by exact points (TL-396).

### Changed

- **Breaking:** ww_tape 38c14b07: `CutPolicy` has a new field `carry_multiple`; literals add it (CORE-296).
- A project file's piece grows past its cut size until it holds as much new data as it carries (CORE-296).
- Under a keep rule the thread that writes samples syncs and deletes nothing; others do, within bounds (CORE-277).
- A power failure may take up to 32 pieces or 512 MiB of a track, named by item numbers (CORE-277).
- **Breaking:** `Speed::times` is gone: `whole` gives whole speeds, `lossy` a factor, `Display` the text (TL-397).
- **Breaking:** `Speed::magnitude` is gone: `ratio` gives the exact size without the direction (TL-397).
- **Breaking:** `Command::PlaySlower`; exhaustive matches add it (TL-397).
- **Breaking:** `RUN_READERS_MAX` is gone: bytes bound the opened runs; a full `StoreOptions` literal adds two fields (CORE-291).
- The runs of one project file share its index page rows and one open file, which takes less memory (CORE-291).
- Closing and showing a run reads only what that run wrote, however many runs the project holds (CORE-289).
- After an entry only the layers of the tracks it touched are made again, so a timeline comes quickly (CORE-289).
- **Breaking:** `ProjectState::puts` is `Puts`, a map to read by put; only the model changes it (CORE-289).
- **Breaking:** `DropWhy`, `KeepHoleWhy` and `HoleKind` have `NotOnDisk`: data in memory alone that a crash or full disk lost (CORE-277).
- **Breaking:** `HoleKind` has `PastWindow`, `Unjudged`, `KeptFull` and `LetGo` in place of `Evicted` for keep rules (TL-395).
- **Breaking:** `holes::Lean` has `Crossed`, a hatch that leans both ways; an own painter draws it (TL-395).
- **Breaking:** `Command`, `HeadIcon`, `LaneHead` and `PaintedHead` grow for keep rules; exhaustive uses add it (TL-395).
- Each reason of a keep rule's hole has its own pattern; the card names limit and judges (TL-395).
- VCD export takes up to 1024 signals instead of 64 (CORE-232).
- Breaking: `ViewInfo` gains `path` and `own_group`, `ViewCx` gains `clock`, `own`, `cursor` and `signals`; literals set them (TL-394).
- Breaking: `surface::Body` has `Logic`, a signal lane; surface providers that match every body take it (TL-394).
- **Breaking:** `KeepRule`, `RuleSince` and `SetKeepRule` are no longer `Copy` or `Hash`; literals add `around` (CORE-277).
- **Breaking:** `OutputError` has the variant `Keep`; exhaustive matches add it (CORE-277).
- `eventfull_core` is at wire `w4.31`; only a project with data held or lost in memory states it (CORE-277).
- **Breaking:** `Next` and `Position` of `eventfull_feed_api` have `known_to`, `None` but for a bank; literals add it (FEED-11).
- **Breaking:** `Attached` and `Begin` have `wanted`; literals add an empty list, hosts pass `eventfull_feed::wanted` (FEED-11).
- **Breaking:** `GapCause::NotRecorded`, `News::Levels` and `TrackShape::Levels` are new; exhaustive matches add them (FEED-11).
- **Breaking:** a `Gap` of a bank has 0 items; code that counts items must not refuse it (FEED-11).
- **Breaking:** `WriteItems::push_levels` is new and required; a writer without banks returns an error (FEED-11).
- **Breaking:** `Source::taken` takes a `Next`; `SupplyBlock` has `known_to` (FEED-11).
- **Breaking:** `Receiver::take` returns `Taken`, an iterator of up to two news; take all of them (FEED-11).
- **Breaking:** `TrackBreach::Kind` and `Time` are new; `JobCheck::levels` takes what comes of a bank, `items` refuses one (DATA-10).
- **Breaking:** `Takes::Signals` and `Gives::Signals` are new; exhaustive matches add them (FEED-11).
- **Breaking:** `Work::levels` of `eventfull_pipeline` is new and required; `Pipeline::levels` does nothing by default (FEED-11).
- **Breaking:** `Held` of `eventfull_pipeline_testkit` has `signals` and `known_to`; literals add them (FEED-11).
- **Breaking:** `StoreTrack` has `known_to`, `SourceError` has `Levels`; literals and exhaustive matches add them (FEED-11).
- Takes ww_tape 81f8a5a1, which goes on past a lost older end and names tracks with unproven numbers (CORE-273).
- Takes ww_tape f927d24d: bytes of another PC that come while a read looks for them are fetched once (CORE-247).
- Opening a gathered project of many runs over a link fetches a third less, in half the round trips (CORE-248).
- A gather writes one describe item for each closed run, and says when its piece holds every definition (CORE-248).
- Opening a project of many runs gathered by this build fetches half the bytes over a link (CORE-248).
- `eventfull_core` is at wire `w4.26`: `DefinitionsGathered`, which older builds pass over (CORE-248).
- **Breaking:** `IconLaneInput::map` and `SeriesLaneError::OneWay` are new; `IconLane::layout_states` and `layout_events` return `EventLaneError` (TL-391).
- **Breaking:** event and packet lanes, icons and `TrackValues` of `eventfull_view` read `JoinedReads`; `JoinedReads::alone` wraps a run (TL-388).
- **Breaking:** `Timeline::selected` and `set_selected` name the item by an `ItemRef`, its run with it (TL-388).
- **Breaking:** `ItemPart::late`, `StoreFacts::late` and `HeadState::LateLeft` are new; literals and matches add them (TL-388).
- **Breaking:** `eventfull_chart_inputs` reads a `JoinedRun`; `Edges::items` and `Frame::item` are `ItemAt`s with their run (AX-44).
- `EdgesRead::edges` gives the edges by value, late ones in order (AX-45).
- `Counter::read_late` counts the late items of a run after its own; `Job` does it by itself (AX-37).
- **Breaking:** `FollowChain` gains `ended`: why nothing more comes, whatever is written (CORE-281).
- An icon lane drawn through a clock map says in its head that it has no icons (TL-391).
- **Breaking:** ww_tape 0.37.0, wire `w2.2`; matches over `TrackKind` and `BlockKind` need an arm for `Levels` (CORE-63).
- wire_weaver 0.33.2 (bd5c79be94), exact_units 0.3.4 and ww_base 818ca930: an app locks the same (CORE-63).
- **Breaking:** `Call`, `SlotKey`, `Slot` and `UserRefusal` have variants for keep rules, `RunState` a field; exhaustive matches add them (CORE-277).
- **Breaking:** `HoleWhy`, `EventsChain`, `SeriesChain` and `Refused` have variants for keep rules; exhaustive matches add them (CORE-277).
- A project states core wire `w4.25` once it had a bank of digital signals; older builds refuse it (CORE-284).
- `eventfull_orientation` is wire `w1.1`; its values state `WIRE_OF_CONVENTIONS`, so older builds read them (TL-389).
- **Breaking:** `Refused::Bank`, `CodecError::Levels` and `CodecError::LevelsRead` are new; exhaustive matches add them (CORE-284).
- A column of a signal may count changes within one tick, also where the tick ends as it began (CORE-274).
- A project states core wire `w4.24` once a track had a keep rule; older builds refuse it (CORE-277).
- **Breaking:** `Call`, `SlotKey` and `Slot` have a variant for judges' marks, `KeepState` a field; matches add them (CORE-277).
- **Breaking:** `PieceSources` has `held`, `Rescanned` and `EventCount` a field `dropped_between`: pieces may lack between others (CORE-277).
- **Breaking:** `Gone` has the variant `KeepRule`; exhaustive matches add it (CORE-277).
- **Breaking:** `StoreError::NoRoute`, `Refused::NoJudge` and `Refused::StoppedForJudge` are new; exhaustive matches add them (CORE-277).
- A chain read from a file counts what a keep rule let go of as dropped, not as lost (CORE-277).
- A spread counts samples and items that a keep rule let go of as dropped (AX-37, CORE-277).
- **Breaking:** `menu_entries` takes `AppRuns`: pass `AppRuns::default().with_calls()` with a host for calls, else the default (MOD-31).
- **Breaking:** a shape with `Runs::Call` is refused unless it serves `eventfull_call_api`: add it to `serves` (MOD-31).
- A button that is on is turned round: its ink becomes the ground, in both themes (TL-321).
- vhrd_egui moved to d517665e: an app pins the same; `SegmentLook` has `on` and `ink_on`, charts draw axes as arrows (TL-321).
- **Breaking:** `Surface::filter` holds a lane's shading: a painter draws by it, a literal sets it to `None` (TL-387).
- **Breaking:** `Theme::filter`, `Colors::lane_alpha`, `Icon::ordinals` and `CommandError::NoMatch` are new; literals and matches add them (TL-387).
- **Breaking:** `packets::paint_texts` takes the lane's shading as a third part, `None` without a filter (TL-387).
- **Breaking:** `eventfull_filter::Error::Judge` is new; an exhaustive match adds it (TL-387).
- `ShapeOwned` has the field `entries`: a caller that builds one by hand adds it (MOD-29).
- `Grants` is no longer `Copy`, as it holds the ids of openers (MOD-30).
- `Change` of `eventfull_pipeline_host` has `openers`; an app without sources sets `Openers::default()` (MOD-30).
- `PipelineModule` has the method `opened`, and `PlanOwned` and `StatusOwned` have fields for sources (MOD-30).
- **Breaking:** `IconStyle::axes`, `IconLaneInput::smooth`, `IconStates::numbers`, `IconTrack::id` and `IconValue::next` are new fields to set (TL-389).
- **Breaking:** `IconKey::Track` and `IconShape::Model` are new variants for a `match` (TL-389).
- **Breaking:** `IconLane::read_input_series`, `_states` and `_events` take a clock map after the cursor and end (TL-389).
- An app that limits `settings/` with `StoreOptions::with_path_types` allows `TrackOrientations` at `settings/orientation` (TL-389).
- **Breaking:** `eventfull_packets` links no FFmpeg; an app that uses FFmpeg adds `eventfull_packets_ffmpeg`. Stored tracks are unchanged (TL-124).
- **Breaking:** `eventfull_packets::PacketTape` is now `eventfull_packets_ffmpeg::PacketTape` (TL-124).
- **Breaking:** `eventfull_packets::EncodedTape` is now `eventfull_packets_ffmpeg::EncodedTape` (TL-124).
- **Breaking:** `eventfull_packets::TapePackets` is now `eventfull_packets_ffmpeg::TapePackets` (TL-124).
- **Breaking:** `eventfull_packets::PacketIn` is now `eventfull_packets_ffmpeg::PacketIn`; the old name holds `eventfull_core`'s stream parameters (TL-124).
- **Breaking:** `eventfull_packets::LiveTape` and `LiveReader` are now in `eventfull_packets_ffmpeg`; the old names take and give packets without FFmpeg (TL-384).
- **Breaking:** `From<PacketTrackError>` for `FfmpegError` is in `eventfull_ffmpeg`, feature `packets`; `eventfull_packets_ffmpeg` turns it on (TL-124).
- **Breaking:** `eventfull_packets::synth` stays, but takes `Ratio32` and gives `StreamParamsOwned` of `eventfull_core` (TL-125).
- **Breaking:** `eventfull_packets::to_tape`, `from_tape` and `frame_type` are now in `eventfull_packets_ffmpeg` (TL-124).
- **Breaking:** `PacketTrackError::Bytes` holds a boxed error in place of FFmpeg's `PacketBytesError` (TL-124).

### Fixed

- A project file with a cut size below what each piece carries no longer cuts at nearly each call (CORE-296).
- A selected lane on a mapped clock with data before the view's zero no longer hangs the app (TL-396).
- A drop under a keep rule no longer takes longer the longer the run is (CORE-277).
- A missing piece file reads as lost after a reopen to write, no longer as let go of (CORE-277).
- Pieces behind one that a power failure tore are read, and the run goes on behind them (CORE-277).
- A store that follows a folder looks at its path once per piece file, not at every block (CORE-295).
- A project past one piece of 64 MiB opens in time linear in its tracks: ww_tape a3cf787d (CORE-294).
- A folder of many pieces and runs opens faster: each piece's index is read once, not once per run (CORE-295).
- A trim that would leave a piece with a damaged head first is refused; the folder no longer opened (CORE-292).
- Pieces left without the project's track are refused as `StateNotHeld`, and no open begins a new project in them (CORE-292).
- A project whose oldest piece has a head above 64 KiB, after some 700 tracks, opens instead of `NotAProject` (CORE-139).
- `ViewState::set_span` takes a femtosecond width far from the window's anchor (TL-201).
- `Timeline::stale` and a catalogue no longer open every run again when a project has more than 256 (CORE-291).
- A run of a project written over many sessions opens without copying every index page of the file (CORE-293).
- Run records no longer stay in memory for good: `run_facts_bytes_max` bounds them with the definitions (CORE-293).
- Opening an unchanged run again no longer drops the kept tracks that read it (CORE-291).
- A mounting up to 2.5° off right angles is no longer called straight in a convention's words (TL-389).
- A view longer than a fine clock can count shows what the clock has, no more an empty lane (CORE-27).
- A run aborted while a handle is out keeps the items sealed in its last piece in memory (CORE-277).
- A read over a range that only touches a gap no longer tells an empty hole at its edge (CORE-288).
- A run whose writer went without a close shows its tracks to readers that come later (CORE-19).
- A follower goes on past pieces that a keep rule took from between others (CORE-277).
- A series being written shows what its keep rule let go of first as a hole (CORE-277).
- Each piece file that could not be deleted stays told in `Undeleted`, whatever other deletes do (CORE-277).
- A labelled copy of a piece file is never deleted in the piece's place (CORE-277).
- A run reopened right after its close no longer fails as its old piece files are deleted (CORE-277).
- A follower counts a piece file that somebody removed as lost, no longer as let go of (CORE-277).
- `Measure` tells a piece file until the project file has the entry that lets it go (CORE-277).
- A judge's mark never counts past an output run left without a close: its input stays for a successor (CORE-277).
- A word over a hole no longer lies under the label of items beside it (TL-230).
- A new stream file is synced before its run names it: a power failure no longer stops a reopen (CORE-277).
- A lane over another PC no longer stays on "loading" when its bytes came while it asked for them (CORE-247).
- An application that holds a `Store` or its handles compiles and documents at the default `recursion_limit` again (CORE-287).
- `gather` and `gather_at` gather once more a project an older build gathered, so its opening reads less (CORE-248).
- An open to write that is refused changes no byte of the project's files (CORE-273).
- A project file with an older end lost and its newest writer killed opens to write (CORE-273).
- Markdown export of a thread over a stretch of items lists the late items among them, marked (CORE-278).
- A bank's chunk for its own stream file is checked before it is written, never left there refused (CORE-284).
- A late item at the left edge of a view keeps its own number (CORE-278).
- An eframe app built with `eventfull_headless`'s harnesses gets the render state again (TL-75).
- A zoomed-out view no longer misses open items that reach into it where sealed ones end before it (CORE-81).
- A zoomed-out view no longer misses open items that reach into it beside one that starts in it (CORE-81).
- A zoomed-out view that starts inside items of a reopened run no longer misses those not yet sealed (CORE-81).
- A project or stream file whose older end was lost with a sector opens to write again (CORE-273).
- A run reopened after such a loss goes on where its item numbers are proven, else `RunRefused::EndLost` (CORE-273).
- An entry written after a lost sector no longer takes the place of a lost entry (CORE-19).
- An edit that the project's writer refuses is told as an error; it was called written (CORE-273).
- A run whose keys leave its close entry no room refuses to close; the entry was lost silently (CORE-163).
- A lane that waits for another PC asks for each missing range once, no more at every answer (CORE-247, TL-378).
- Bytes that come from another PC lay out only the lanes that lacked them, no longer every lane (TL-378).
- A value range read whole as bytes came no longer starts again from the first samples (TL-383).
- An events lane asks another PC for both ends of its window at once, not one after the other (TL-378).
- Lanes and rows of icons draw tracks on another clock through its map to the view's (TL-391).
- A keep rule no longer covers items still open as it is set, late ones or before a close (CORE-277).
- zbus 6.12 replaces 6.11, whose deadlock could stop the sound card reservation from answering other programs (AUD-10).
- Cards state times on an unmapped lane group's own clock; pins and flags land on the item there (TL-392).
- A test harness waits for its device when it drops: a test that ended mid-shader could crash its process (TL-75).
- A module's report that arrives together with the answer of its call is shown, not dropped (MOD-10).
- ww_tape 0.37.0: a file whose close or index a crash or lost sector damaged reads and resumes (CORE-63).
- Opening, following or measuring a project while another process compacts it always ends, and reads the compacted project whole (CORE-281).
- A store that follows a project skips no block after a failed read, as on an unplugged drive (CORE-281).
- After a failed read a follower reads on at the same block; it no longer reads the project anew (CORE-281).
- A clip without a colour has its track's, not the accent, so it looks selected only when it is (TL-163).
- Filter, rate and histogram take a closed track's late items; the filter a live one's too (CORE-279).
- The table's summary line, the counts of the inspector, charts and questions about a run have its late items (CORE-278).
- Lanes draw, count, filter and jump to the items that came later than the reorder window (TL-388).
- Over another PC the times of late items are asked for in one request; coarse blocks count them (TL-378).
- Orientation icons take late items, of other tracks too; a lane names a track that leaves some out (TL-388).
- A folded scope zoomed in until a tick is longer than a point no longer panics in debug builds (TL-394).

## [0.133.0] - 2026-12-31

### Added

- `ef check` and `Check::damaged_indexes` count a project's damaged indexes; no data is lost there (CORE-207).
- `Store::compact` writes damaged indexes again and names them in `Compacted::repaired` (CORE-134).
- `EntriesLost::indexes` and `ChainReader::index_damage` tell which indexes a scan stood in for (CORE-19).
- `Store::compact_runs` removes the bytes of the runs an app names; every other hidden run keeps its own (CORE-262).
- `Store::bytes_of_compact_runs` tells beforehand what that removes and how many bytes it frees at least (CORE-262).
- A memory store spilled to a file takes `compact`, `compact_runs` and `bytes_of_compact_runs`; one never spilled is refused as before (CORE-264).
- `ProjectOptions::memory_cut_bytes`: the piece size in memory; an app with small ones sets it in place of `cut.bytes` (CORE-198).
- `RunRefused::Needed` with `RunNeeded` says why a named run can't go; a `match` on `RunRefused` adds it (CORE-262).
- `Store::end_undo` ends undo; a compact after it, no longer after a cut, frees deleted attachments (CORE-268).
- `theme::compact` gives a `Ui` the timeline's compact spacing where the app leaves egui's defaults; popovers do it themselves (TL-10).
- `theme::field` draws a text field with the timeline's own padding, no longer egui's default (TL-10).
- `Fit::area_correlation` and `Fit::height_correlation`: how the errors of two bands of a fit go together (DATA-8).
- `band_pairs` in `eventfull_step_module` hands the correlations of a fit of `eventfull_curve` to the findings (DATA-9).
- `serve_readers_over` in `eventfull_table_program` serves readers over any two streams, without arguments, signals or sockets (MOD-28).
- `eventfull_module::serve_over` and `served::parts` do that for a module of any contract (MOD-28).
- `ReaderProgram::over` takes a process of the app's own program that the app started and confined itself (MOD-28).
- `OwnProcess`, `OwnEnd` and `over` in `eventfull_module_host`, `Program::over` in `eventfull_module_client` (MOD-28).
- `Ended::told` and `EndReason::OtherOwnShape`: how an app's own process ended, and that it is of another version (MOD-28).
- `StoreFiles::bring_grown` waits for a file's listed bytes; by default it does nothing (CORE-260).
- `StoreFiles::listed` and `stat_all`, with defaults: whether files were listed anew, and what many paths name (CORE-261).
- `Change::Run` also tells of a closed run on another PC that is to be read again (CORE-261).
- `eventfull_reader_api`: recordings in `Found`, their tracks over a block feed, `Next::Open` and `Next::Room` (DATA-10).
- `JobCheck` follows a reader's calls and the frames of its feed, on either side (DATA-10).
- `NoFeed` in `eventfull_feed_api`: the feed of a module that has none, with the sentence it refuses by (DATA-10).
- `eventfull_reader_module`: `Desk::open` gives a `Recording`, which takes samples, items and gaps of any size (DATA-10).
- `Module::attach` of `eventfull_reader_module` takes any carrier for a recording's feed; one job at a time reads recordings (DATA-10).
- A reader's small reads in a row are read ahead, so they cost few calls of the app (DATA-10).
- `ReaderProgram::attach` and `run_readers` carry the feed of recordings between an app and a program (DATA-10).
- `feed_client!` in `eventfull_module_client` gives a program of any contract with a feed its `attach` (DATA-10).
- `Item`, `items!` and `When` are in `eventfull_module_kit`, for readers too; `eventfull_pipeline` gives them on (DATA-10).
- `FeedWriter::sent`, `taken` and `has_finished`, and `Carrier` for a boxed carrier (DATA-10).
- `FoundClockOwned::definition` and `defined_clock`: a recording's clock as its feed defines it, and back (DATA-10).
- `eventfull_table_host`: `Reading::run` takes recordings into a `RecordingSink`, for a reader in the app and a program alike (DATA-10).
- `FeedLink` attaches the feed of each recording; an app keeps one for each reader module (DATA-10).
- `FeedLink::with_timer`: a person can stop a reader in the app also while the disk is stuck (DATA-10).
- `RecordingSink`, `BeginError`, `JobEnd` and `NoRecordings` in `eventfull_reader_api`, feature `sink` (DATA-10).
- `Opening::in_turns` reads in turns of a set time, so a page never stands still; `TURN` is 4 ms (DATA-10).
- `check_recordings` tests a reader of recordings: cut and damaged files, stops, refusals, frames of any size (DATA-10).
- `check_recordings` refuses items of a crate on wire `w0`, which no project keeps (DATA-10).
- The guide to modules tells how to set up, write and test a reader of recordings (DATA-10).
- `eventfull_benchmarks -- reader-tracks` measures an hour of sound read by a module, in the app and confined (DATA-10).
- `read_whole` in `eventfull_table_testkit` gives a file's rows and recordings as lists, for an author's tests (DATA-10).
- `feed_client!` takes `client:` too, which gives a client without its program the same `attach` (DATA-10).
- `eventfull_table_testkit` builds for wasm32, so a reader is checked where it runs; `just web-test` is an example (DATA-10).
- `StoreRecordings` writes recordings into marked runs that nothing shows, and finds those of an import cut off (DATA-10).
- `Progress::items_out` counts the items and samples of recordings (DATA-10).
- `queue` in `eventfull_feed`: a carrier in memory between two ends in one process (DATA-10).
- `Timer`, `Alarm` and `Sleeping` are in `eventfull_feed`, `TokioTimer` in `eventfull_module_host`; `eventfull_pipeline_host` gives `Timer` on (DATA-10).
- `Shower::check` tells whether bytes are one whole item of its type (DATA-10).
- `ShowPuts` shows and hides puts and edits items and paths as one entry and one step of undo (CORE-259).
- `Store::prepare_put` puts a run without showing it; `Store::never_shown` finds runs an import cut off left behind (CORE-259).
- Core wire `w4.22`: only projects with withheld puts state it, and older builds refuse those by name (CORE-259).
- **Breaking:** `PutOwned` gains `withheld`; exhaustive matches of `Call`, `SlotKey`, `Slot`, `UserRefusal` and `Limit` gain variants (CORE-259).
- `VideoOptions::node` (`NodeChoice`): a graphics chip by name, or first; a literal needs `..Default::default()` (TL-386).
- `VideoReader::decoded_by` and `decode_watch`, `Pumped::node`: which graphics chip decodes, or the CPU (TL-386).
- `Player::reopen_with` opens a lost or missing sound device again; its sound joins the picture at the playhead (TL-385).
- `eventfull_audio_out::opener` gives the player the PC's sound device each time one is needed (TL-385).
- `PlayerSettings` gains `device_retry` and `device_stall`: a literal of it needs `..Default::default()` (TL-385).
- `OpenError::Ended`: the sound device's thread ended without an answer; an exhaustive match must name it (TL-385).
- The gallery's Media page gets its sound back when an output is removed and returns (TL-385).
- `Store::drop_before` drops a run's oldest pieces before a tick from a store in memory (CORE-255).
- `SealedChunk` lends the bytes of a chunk's items, which outlive the drop of its piece (CORE-255).
- `LiveTape` keeps the last minutes of a live stream in memory, over jumps and wraps of its clock (TL-384).
- `Player::go_live`, `behind` and `lost`: play a set time behind a live edge, over what a store drops (TL-384).
- `PlayerSettings` gains `live_refill` and `front_margin`: a literal of it needs `..Default::default()` (TL-384).
- `FrameIndex::first`: the first frame still held, 0 by default (TL-384).
- `TrackFile` and `TapePackets` read packets of a run in memory, decoded in place (TL-384).
- The benchmark `live-stream` measures the first picture, memory and CPU of a stream held and played (TL-384).
- The store marks openings, reads, parses, seals, cache hits and misses, long lock waits and live-log writes for tracing (CORE-32).
- **Breaking:** `ProjectOptions::marks` turns a store's marks off: a full literal must name the new field (CORE-32).
- A store over another PC marks what it asks for, how long it waits, and that bytes came (CORE-32).
- The gallery's trace panel shows the store's work, but never that of the trace's own store (TL-382).
- `ef reads`: the blocks an opening reads, by step, file, track and kind; `NotedFiles` notes a store's reads (CORE-253).
- `Store::stream_chunks`: a stream track's sealed chunks, the run's other stream files left unopened (CORE-254).
- `Store::stated_end`: whether a stream track of a closed run holds items, and where it ends, its file unread (CORE-254).
- `SeriesTrack::read_range_on` and `is_range_whole`: a value range read in bounded steps; `RANGE_RAW_BYTES_MAX` is a step's most (TL-383).
- `SeriesLane::range_unread` and `IconLane::range_unread`: the lane's range is of a part of its samples (TL-383).
- `SeriesLane::range_waits` and `IconLane::range_waits`: the rest of the range is still on another PC (TL-383).
- `TracePanel` shows an app's own trace live as a second timeline beside its data (TL-382).
- The gallery's Trace switch records its own work and opens that panel, with the feature `trace` (TL-382).
- `TimelineOptions::untraced` keeps a timeline's own work out of a trace: a new public field (TL-382).
- The timeline, its GPU bodies and the gallery mark input, frames, layout, lanes and painters for tracing (TL-381).
- Player and FFmpeg mark decode, thumbnails, seeks and index scans, with queue gauges, for tracing (TL-380).
- `ProjectFile::gather_at` and `ProjectFile::gather` put what an opening needs in one place of a project file (CORE-248).
- `ProjectOptions::gather` says when a close does so: after 32 MiB, and 4 times what it writes (CORE-248).
- A gather writes scattered small events tracks of closed runs together, the newest run first at a close (CORE-252).
- `GatherOptions` gains `scatter_min`, `together_track_max`, `together_part` and `close_bytes_max`: a literal of it needs `..Default::default()` (CORE-252).
- `ProjectModel::starts_from_slots`, `is_before_slots`, `place_of` and `take_history` tell and fill in entries not held (CORE-248).
- A check lists logged items an older build lost in a recovery: `Check::lost_items`, `ef check` (CORE-249).
- `StoreOptions::lost_items`: a compact is refused where it would drop the only copy of lost items, unless told (CORE-249).
- `LogReader::lost` and `RunRefused::LoggedItemsLost` tell logged items in no chunk, past what a reader keeps (CORE-249).
- `StoreError::is_locked` tells that another writer has the project open (CORE-248).
- `EventReads::node_extent` and `LayerReads::extent`: where items start and end, whole chunks from their index entries (CORE-251).
- Core wire `w4.21`: `RunDescribe::ends`, where a closed run's tracks end; a series timeline is taken from it (CORE-251).
- A gather states the series ends of runs an older build closed; one asked for runs for them alone (CORE-251).
- A gather that is due writes the runs' clock map tracks together; an opening reads each of them (CORE-254).
- A gather states the ends of tracks in stream files where no close did; an opening leaves them unopened (CORE-254).
- `ProjectFile::close_told` and `Store::close_told` tell what the close's gather did, a failed one included (CORE-248).
- `Player::renew_sound`: a host's changed sound takes over while it plays, without a gap, a click or a stop (TL-104).
- `Player::renewal` and `wait_renewed`: whether the new sound is awaited or late, and a wait for it (TL-104).
- Small lanes: one measured value over time in a panel, drawn as the timeline draws it (TL-377).
- `SmallLane::reach`: the value a lane from zero goes to at least, so noise stays a flat line (TL-377).
- `SmallLane::words`: names for exact values, such as low and high, said in place of their numbers (TL-377).
- `Store::covered_of`: up to where one track of a run is written, whatever its other tracks do (TL-377).
- `SmallLane::about`: a line of help under the value in the card (TL-377).
- Small lanes share one reader per store: each run opens once, only changed lanes are laid out (TL-377).
- A small lane says a steady value once, in the middle, with the unit (TL-377).
- The gallery shows small lanes: every state, scale and size, and 64 live lanes over one reader (TL-377).
- The timeline draws a project on another PC without waiting: missing stretches say `loading` until their bytes come (TL-378).
- Every lane says that the other PC is not reached, and keeps what was read on screen (TL-378).
- `Timeline::lane_lacks`, `Timeline::missed` and `LaneReader::lacking` say what a lane lacks of another PC (TL-378).
- `Player::over` plays a project on another PC: it waits where bytes are missing and goes on by itself (TL-379).
- `Player::waiting` and `Transport::waiting` say what the player waits for; the transport bar shows it (TL-379).
- `eventfull_remote_store`: `RemoteStoreFiles` opens a project on another PC to read, through a block cache (CORE-247).
- `ReadView::read` makes the reads inside answer at once instead of waiting for another PC (CORE-247).
- `StoreError::NotHere` names bytes not here yet, `StoreError::Link` a link that gave nothing; neither is damage (CORE-247).
- `ReadView::take_missed`, `Store::arrivals` and `Store::link_error` say what reads lacked, and when to read again (CORE-247).
- `ReadWait::read` waits for another PC until `ReadWait::end` calls the read back, and tells when it lacks bytes (CORE-247).
- An opening asks another PC for all the blocks it knows it needs at once, not one after another (CORE-247).
- `StoreFiles::bring_soon` brings bytes of another PC before their use; a played packet track asks for 2 s ahead (CORE-247).
- `PacketTrackError::is_away` tells bytes of another PC not here yet from damage; `TapeFrames` reads such groups again (CORE-247).
- `Catalogue::refresh` reads a run again once its bytes came from another PC (CORE-247).
- `Catalogue::missed` says that tracks are not known yet: definitions are on another PC, or runs being opened (CORE-250).
- `Store::run_opener`: reads inside `RunOpener::read` leave opening runs to threads of the store, those in view first (CORE-250).
- `Store::opened_run` gives a run that all its readers share, with where its tracks end (CORE-250).
- `Store::came` says when a read that lacked something may read on; `Store::openings_of` counts a run's openings (CORE-250).
- `FakeHome::let_through` and `FakeHome::let_files_through` let single answers or files through its shut gate (CORE-250).
- `MovedFiles::panic_at`, a fake for tests, makes whoever opens a file of that name panic (CORE-250).
- `Store::is_file_system` says whether the files of a project are those of this PC (CORE-247).
- `eventfull_remote_store` feature `fakes`: `FakeHome`, another PC in memory, and `Bell`, which waits for its news (CORE-247).
- `StoreOptions::files` takes a `StoreFiles`: a store reads its project through it, the file system by default (CORE-246).
- `OpenFiles::over` and `Measure::over` take the same files; `Refused::NotWritable` refuses an open to write over others (CORE-246).
- `small::SmallLane` and `lane::LaneReader`: the types of a lane outside the timeline; it draws nothing yet (TL-377).
- `eventfull_export_video` writes frames and sound as an MP4 film in pure Rust, and `repair` finishes one after a crash (MOD-27).
- `Movie` reads single frames of a film; `copy_with_mix` copies a film with one sound, its index first (MOD-27).
- `Offscreen::next_frame`, `Offscreen::render_into` and `FrameRing` draw a film of a view, frame by frame (MOD-27).
- `Pixels::copy_to` gives the rows of a picture without gaps (MOD-27).
- A NumPy archive takes a table as an array a column, and says where whole numbers are missing (CORE-229).
- `Container`, `ContainedCommand`, `Contained` and `ContainedJob` start any program of an app confined on Windows (MOD-5).
- `grows_past` watches the memory of a program from outside; `EndReason::TooMuchMemory` ends a module by it on macOS (MOD-5).
- `OpenPart::PlainDrives` and `OpenPart::Desktop` name drives without permissions, and the clipboard and screen on Windows (MOD-5).
- Numbers in the items of an events track draw as graphs, each with its own unit and scale (TRK-9).
- A lane's menu has "Numbers as": the items, their graphs, or both; `Layout::numbers` sets it for every track (TRK-9).
- An index or a sequence number has no graph until "Counters too" in the lane's menu asks for it (TRK-9).
- `layout_items_into` lays out a graph of one field from items alone, held up to the live edge (TRK-9).
- "Zero in range" keeps zero in a lane's value range: `LaneDef::with_zero`, `lanes.with_zero` (TL-308).
- Play waiting at the end of a run still written fades out and in, without a click: `PlayerSettings::hole_fade` (TL-376).
- `eventfull_export_arrow` writes samples or events as an Arrow IPC file, with scale, unit, runs and gaps (CORE-244).
- `files_of` and `check_of` in `eventfull_export_testkit` take an export of several tracks (CORE-244).
- `eventfull_show_api`: the contract for showing a track's items in batches: label, colour, row, value, card rows, group summary (MOD-26).
- `Decoders::show_track` shows a track by a script, module or decoder behind `ShowHost`; drawing never waits (TL-375).
- `Timeline::settled` is false while such a host is asked, so a picture waits for its answer (TL-375).
- A lane whose host failed shows plain fields, and its head says why (TL-375).
- `ReadTimes::jumps` counts the reads far from the one before: seeks on a hard disk (CORE-225).
- `check_steps_but` checks a module whose steps need more than the fewest columns, such as three scans (DATA-9).
- `combine_scans` makes one curve of repeated scans, with an error at each point and without cosmic rays (DATA-9).
- `known_band` gives the height of a band at a known place, or the greatest height that can hide there (DATA-9).
- An export format may take samples as recorded blocks over the feed: `BlockFormat`, `Module::block_format`, `Exporter::over_blocks` (MOD-24).
- `eventfull_export_iq` writes raw IQ and real samples with a SigMF 1.2.6 description beside them (MOD-24).
- `check_blocks` tests a format over recorded blocks; `eventfull_benchmarks -- export-blocks` measures one (MOD-24).
- An export's file extension may have hyphens within, such as `sigmf-data` (MOD-24).
- A client of a module can keep waiting calls off it while a feed opens: `Program::waiting_call`, `opening_streams` (MOD-24).
- A pruned track no longer stops a feed: its items are one gap of cause `Removed` (FEED-4).
- Pipeline modules: take tracks and settings, give tracks, by `check`, `start`, `switch`, `status` and the block feed (MOD-17).
- `eventfull_pipeline`: a pipeline is one plain struct over items and samples in order of time, gaps told (MOD-18).
- `eventfull_pipeline_program` and `eventfull_pipeline_client`: the same pipeline as a program of its own (MOD-19).
- `eventfull_pipeline_host`: `Linked` runs a pipeline on a thread or in short turns, `Remote` in a program (MOD-20).
- `Runs` in `eventfull_feed` and `StoreRuns` in `eventfull_feed_store`: a job's input tracks and output run (MOD-20).
- `eventfull_look`: how items of a type are shown, as data that travels with a module (MOD-21).
- A run keeps the look of each output, so its file shows items without the module: `RunLook`, `RunWriter::typed_item` (MOD-21).
- `Decoders::for_run_def` and `for_described_def` show a track by its own output's look, after a registered decoder (MOD-21).
- `StoreSink` takes a look of its own run as a typed item; a feed still carries none (MOD-21).
- An output whose look has severities flags its items: lanes draw errors red, warnings amber, at any zoom (MOD-21).
- `FLAG_ERROR`, `FLAG_WARNING` and `find_stored` in `eventfull_look`; `TrackDecoder::flags` and `LayerDecoders::flags` in `eventfull_view` (MOD-21).
- `eventfull_look::Shower` shows an item by its look, or field by field, from its bytes and a bundle (MOD-21).
- `eventfull_pipeline_testkit::check_pipeline` compares a job linked, in turns and as a program, bit for bit (MOD-22).
- `check_pipeline` also runs over recordings with gaps and stops a job after each turn, up to 64 stops (MOD-22).
- `eventfull_pipeline_testkit::check_module` checks a pipeline program against the contract; `module_fault` names what it breaks (MOD-22).
- `eventfull_pipeline`: `Windows` cuts samples into windows of a fixed length, the same for every batch size (MOD-18).
- `Engine::wake_at` and `Linked::wake_at` say when items waited long enough for an input that says nothing (MOD-18).
- Outputs of a pipeline have the gaps of its inputs, with their number and cause (MOD-18).
- `ByTime::waits_since`, `give_waited` and `late`: how long items wait for a silent track, and what came too late (FEED-7).
- `Job` in `eventfull_pipeline_host` starts a dead or hung pipeline program again, by its `Policy` (MOD-20).
- `JobHandle` shows, stops and switches a pipeline job over all its starts (MOD-20).
- `Replacing` makes a result again after a change of module or settings; the old one stands until then (MOD-20).
- `eventfull_pipeline_host::lag` says how far a job is behind the newest item of its inputs (MOD-20).
- `StoreRuns` replaces, takes back and finds left-over outputs of an attachment, and asks for room before each write (MOD-20).
- `Store::newest_final` tells the start of a track's newest final item, also while the run is written (MOD-20).
- `docs/modules.md`: a chapter on pipeline modules, with three example pipelines (MOD-23).
- `eventfull_edges`: a series' crossings of a level, or its changes of a bit, as events finer than a tick (AX-43).
- `SeriesInput::of_numbers_or_bits` reads a series of bits too, and `at_full_scale` takes a value in the track's unit (AX-43).
- `Sink::stretch` tells a sink the stretch it reads next, with its scale (AX-43).
- `eventfull_chart_inputs`: edges, messages with their answers and frames on a bus, read for charts with their items (AX-44).
- `EdgesRead`, `ExchangeRead` and `BusRead` read a chart's items in steps, and go on as a run grows (AX-45).
- `Words::First` names a partner by the first of several fields that an item holds (AX-45).
- `Field::in_words` and `read_text` read a text, an enum's variant or a number of an item as words (AX-44).
- `PlotData::tables` gives the rows, values and errors that were read, for a painter that places them itself (DATA-3).
- `eventfull_chart_api`: the contract by which a module sends a chart as marks on scales, checked against limits (DATA-13).
- `eventfull_chart_draw`: a module's checked chart as a chart of `ve_chart`, or as layers over one of the app (DATA-14).
- `eventfull_chart_module`: the kit for authors of chart modules; `eventfull_chart_program` serves one as a program (DATA-13).
- `eventfull_chart_host`: tiles for charts from modules, which a hanging module never blocks; `eventfull_chart_client` starts programs (DATA-15).
- `eventfull_chart_testkit::check_charts`: the test every chart module passes (DATA-13).
- `docs/modules.md` shows how to write a chart, with a ladder of frames as the example (MOD-16).
- Chart axes have fine lines and numbers by their length, also inside a log axis' decade (AX-2, DATA-3).
- The histogram shows a card with the count, range and share of the bar under the pointer (AX-2).
- The histogram's value axis zooms and moves by the timeline's wheel preset; Show all resets it (AX-2, IX-23).
- `histogram::Settings::fine_lines` turns the fine lines of the histogram off; it has a button (AX-2).
- `card::value::ValueCard` and `input::ChartTurn`: the value card and the wheel for a host's own charts (AX-2, IX-23).
- `ChainReader::visit_flags`: a series' flags are kept in its chunks and read back as runs (CORE-242).
- `ChainReader::visit_flags` reads a grid's flags too, as runs of time steps (CORE-242).
- Sound recordings keep the flags of their samples: gaps, silence, padding and wrong device times (CORE-242).
- The block feed carries the flags of samples, so a copy of a run keeps them (CORE-242).
- The newest samples of a zoomed-out live series tell their flags, before their summaries are stored (CORE-242).
- `AllowList::others` tells which other files of a module may run, and `forget_others` takes them back (MOD-3).
- `Store::edit_paths` puts, moves and removes named values of a project by one entry, which one undo takes back (CORE-236).
- `Store::path_value`, `paths_below` and `path_versions` read a path, list a folder by pages and tell older versions (CORE-236).
- `StoreOptions::with_path_types` says which types go at which paths; an edit of another is refused, `StoreError::PathType` (CORE-238).
- `Store::path_entry` tells whether the application reads a value: known, newer or another type (CORE-238).
- `Store::watch_paths` tells each change of the paths below a folder once, in order (CORE-238).
- `Store::blob_writer` and `blob_reader` put and read files of any length a part at a time, in little memory (CORE-237).
- `Store::blob_at` reads a kept file from any byte on, without reading what lies before (CORE-237).
- `Store::drops_oldest` tells whether a memory store drops its oldest pieces at its bound now (CORE-236).
- `BlobWriter` borrows the store no more, so a file's parts may come call by call (CORE-237).
- `StoredBlob::lane` and `blob_track`: up to 16 attachments are put side by side, each on its own track (CORE-237).
- `Check::unnamed_bytes`: bytes of attachments no entry names, which the next compact frees (CORE-237).
- `Undecided::SlotsLost`: a check of a trimmed project tells how many state slots it could not read (CORE-236).
- `Refused::TooManyPaths` and `EntryTooLong` say how much one entry takes, in place of `Refused::TooMany` there (CORE-236).
- `Store::move_paths`, `restore_path`, `path_trail` and `paths_changed_by` (CORE-236).
- `ProjectOptions::state_bytes_max`: past it a call that adds is refused, `Refused::StateFull` (CORE-236).
- A compact or trim keeps the tables any version of a path names; `Store::store_of` reads another project's paths (CORE-236).
- `Store::memory_kept` tells which path keeps a memory project's oldest pieces, before data is refused (CORE-236).
- `Store::undo_by` and `redo_by` step over entries of chosen kinds and tell which (CORE-239).
- Tables and grids kept in a project open for reading, also while written (DATA-1).
- `ProjectModel::undo_kinds`, `undo_step` and `redo_step`: the kinds of an entry, and an undo that steps over some (CORE-239).
- `Clock::places`: a clock that counts places in an order, not time (CORE-236).
- `ef runs` and `ef run` list a table under its path with its rows and columns (DATA-2).
- A track of rows gets no lane; `Lanes::rows` lists those a layout names, `ROWS_NOT_TIME` says why (DATA-2).
- The timeline says in one line under its lanes that a layout names a table's tracks (DATA-2).
- `TrackFacts::counts_time` and `TrackInfo::counts_time`: whether a track's clock counts time (DATA-2).
- `eventfull_dataset::TableWriter` and `write_grid` write tables by rows and grids by tiles into a store (DATA-1).
- `RunWriter::add_grid_tiles`: a grid track of one time step written a tile at a time (DATA-1).
- `TableDraft` and `list_tables`: tables of one import are listed by one entry once all are whole, or hidden (DATA-1).
- `NewTable::replace` and `NewGrid::replace`: a path in use is refused without it, `WriteError::Taken` (DATA-1).
- `StoredTable::limits`: what the columns of a table may hold, on wire `w1.1` (DATA-1).
- `unlisted_runs`: tables and grids whose cells a project holds and no path names, such as a killed import left (DATA-1).
- `Store::runs_of_paths`: the runs whose data a path or an older version of one needs (CORE-236).
- `READ_BYTES_MAX`: one read of several rows gives at most 64 MiB of texts, else `DatasetError::TooLong` (DATA-1).
- Core wire `w4.20`: `Missing::EntriesBefore` and `Missing::Inverse` (CORE-236).
- `StoreWriter::hide` hides a closed run that nothing names (DATA-1).
- `StoreWriter::edit_paths_made_as`: a run's writer changes paths by what the project holds then (CORE-236).
- `eventfull_dataset::stored`: the saved description of a table or grid at a path under `data/` (DATA-1).
- A feed that brings a clock of places is refused, `ClockRefused::Places` (CORE-236).
- Wire `w4.19` of `eventfull_core`: `Call::EditPaths`; older builds refuse a file with a path (CORE-236).
- A guide for authors of step and reader modules, with an example of each (`docs/modules.md`, MOD-16).
- `eventfull_step_module`: a step as one async function that takes rows, gives rows and says how far it is (DATA-9).
- `eventfull_reader_module`: a reader as one async function that asks for bytes and gives rows (DATA-10).
- `eventfull_table_host` runs steps and readers, checks every answer and limits what comes out (DATA-9, DATA-10).
- `eventfull_table_program` and `eventfull_table_client`: steps and readers as programs of their own (DATA-9, DATA-10).
- `eventfull_table_testkit`: `check_steps` and `check_readers`, the test every such module passes (DATA-9, DATA-10).
- `eventfull_dataset_blocks` carries tables of `eventfull_dataset` to steps and back from steps and readers (DATA-12).
- `eventfull_module_kit` and `eventfull_module_client`: what the kits and clients of every contract share (MOD-14).
- `eventfull_step_api`: the contract of modules that make tables, bands, marks, figures and notes from a table (DATA-9).
- `eventfull_reader_api`: the contract of modules that read files of other programs into tables and grids (DATA-10).
- `eventfull_table_api`: blocks of table cells, conditions, notes and drawn settings, shared by both contracts (DATA-11).
- `Shape::Grid`: values over time and one more axis, such as a spectrogram; `GridTable` makes a table (CORE-230).
- `Verdict::about`: what an export's files will be, said before: length, rate, shape, type and size (CORE-230).
- `Preview::Sound`, `Preview::Arrays` and `Preview::None` tell how a format is shown before the export (CORE-230).
- A NumPy archive takes a grid as an array of time and frequency, with the places of both axes (CORE-229).
- `Timeline::set_alone` shows one lane by itself, for a picture of it (TL-61).
- `Pixels::image` gives a drawn picture to egui, such as for a preview (TL-61).
- `eventfull_field::Field` reads a value by the name its producer gave it, from a list of named values (AX-23).
- `eventfull_dataset`: tables and grids without time, their columns, units, roles and conditions, read through `TableSource` and `GridSource` (DATA-1).
- `eventfull_dataset_view`: plots of any column against any other, as plain values and a layout without egui (DATA-3).
- `eventfull_dataset_view`: maps and cuts of a grid (DATA-4), families and differences (DATA-5), limits and masks (DATA-6).
- `PlotData::zoomed` and `read_range` read the rows a range of the axis across shows, with those just outside (DATA-3).
- `ColumnFacts::order` says whether a column rises or falls; `TableSource::picked` reads rows wherever they are (DATA-1).
- `MapData` puts a large grid together to about the points shown, keeping the greatest and least of each block (DATA-4).
- `MapSpec` takes a range per axis, and `ColourFit::Quantiles` leaves outliers out of the colours (DATA-4).
- `eventfull_curve`: steps on curves: spikes, baseline, smoothing, ripple, normalising, cutting and resampling, each with what it took away (DATA-7).
- `eventfull_curve`: finds bands and fits Lorentz, Gauss, pseudo-Voigt and Voigt shapes, with errors, correlations and ratios (DATA-8).
- `eventfull_curve`: every long step also runs in short turns, tells how far it is and can be stopped (DATA-7, DATA-8).
- `VideoReader::on_skipped` and `SoundReader::on_skipped` tell the caller of each `SkippedPacket` (TL-372).
- `RecorderOptions::tracks_of` puts a take on the tracks its device had on another port; `endpoint_of_tracks` reads which (AUD-13).
- `eventfull_module_api`: what a module says about itself, read and checked without starting it, and a contract's limits (MOD-1).
- `Contract::check`: whether a host can start a module for a contract, asked by host and kit (MOD-1).
- `eventfull_module`: the kit of a module's author, a contract served on standard input and output (MOD-2).
- `eventfull_module_host`: finds, allows, confines, starts and ends modules, and merges their settings (MOD-3 to MOD-6).
- On Linux a module is refused the calls Landlock can't close, and gets nothing the app has open (MOD-8).
- A module asks for memory, temporary files, the GPU or the network; the person grants each (MOD-9).
- `start` refuses a module where the system can't protect the person's files, unless the person accepted that (MOD-9).
- A long call of a module reports its progress, and its time limit counts from the last report (MOD-10).
- A module that goes on with its work after a cancel is ended, with a reason of its own (MOD-10).
- Listing modules reads at most 16 programs per folder, 4 GiB of programs and 64 MiB of shapes (MOD-3).
- An exporter gives a module a long gap in parts, each no longer than one block (CORE-222).
- `AllowList::take_back` takes back one permission; `Standing::Overlapping` and `Standing::Lacking` tell two more cases (MOD-9).
- A setting's name has at most 128 bytes, a group's settings 64 KiB, one merge 16 MiB (MOD-6).
- `start` asks the allow list itself; `StartError::NotAllowed` and `TooLittle` are new (MOD-9).
- A module can't listen for connections, see the screens' serial numbers or keep the rights of root (MOD-8, MOD-9).
- `clear_work`: removes the module folders a killed app left, called at the app's start (MOD-4).
- A module's contract may have credit sinks, buffered as `Contract::credit` says; its link holds no message back (MOD-12).
- `eventfull_feed_api`: the contract of a block feed, tracks of a run from one program to another as tape blocks (FEED-1).
- `eventfull_feed`: both ends of a block feed; every frame is checked, a broken feed resumes (FEED-2, FEED-3).
- `eventfull_feed_store`: tracks of a store's runs as the source of a feed, a run as its sink (FEED-5, FEED-6).
- `RunCursor` reads tracks of a run by item number and goes on as the run grows (FEED-4).
- `RunWriter::add_feed_numbers_track` keeps which numbers items had in their feed and what was left out; hidden, as origin tracks (FEED-6).
- `Store::own_tracks`: the tracks of a run that eventfull wrote about its other tracks (FEED-5).
- `eventfull_feed_api`: each side says how many frames it has taken, and `Attach` carries a number (FEED-8).
- `Store::readers` lists the cursors that read a store's runs and how far each is behind (FEED-4).
- `Store::clock_names`: which clock a key means for each run, and the keys that runs define differently (CORE-235).
- `ViewState::follow_names`: a view keeps its clock when clocks' names change; the timeline widget calls it each frame (CORE-235).
- `ClockNames::taken_item` and `Clipboard::taken` take items over from another project and name the clocks it lacks (CORE-235).
- A module's run defines at most 256 clocks (`MODULE_CLOCKS_MAX`), else `ClockRefused::TooMany` (CORE-235).
- `ef check` names runs of older builds whose shared clock or map was defined again (CORE-235).
- Core wire `w4.18`: `StoreNote::FeedNumbers` and `StoreNote::ByModule`; older readers see an unknown note (FEED-6, FEED-7).
- `StoreSink::stored_item` says which stored item a feed's number is after a gap; `FeedNumbers` reads it from the run (FEED-6).
- Each track of a `StoreSink` states its origin: what the app gives and the feed's inputs (FEED-6).
- `StoreSource` marks where a track is complete, counts late items, skips items for a slow reader (FEED-5).
- `FeedWriter` writes items over a carrier and keeps them until the other side took them (FEED-7).
- `ByTime` gives the items of several tracks in order of time, within a limit of bytes (FEED-7).
- `StoreReader` reads tracks of a store in the same program as a feed gives them, without blocks (FEED-7).
- `eventfull_feed::go_on` reads where a source goes on from the answer of an attach (FEED-5).
- `WriteItems::begin_track` says the number a track begins at; `start_samples` takes the source's time grid (FEED-7).
- `News::Restart` and `WriteItems::restart` say that a track's run is over (FEED-3, FEED-7).
- `StoreSink` refuses another run of a track it holds (FEED-6).
- `StoreSink` refuses a second, different map between equal clocks (FEED-6).
- `StoreSink::for_module` marks its run as a module's; `for_app` does not, unless a module made what it copies (FEED-6).
- A track is refused whose owner is neither the run of a `StoreSink` nor among its inputs (FEED-6).
- `RunWriter::mark_by_module` and `Described::by_module`: a run and all made of it say that a module made it (FEED-6).
- A copy of a copy through a feed keeps the item numbers of the first run (FEED-5).
- `StoreSink::with_bytes_max` limits the size of a module's run, 64 GiB by default (FEED-6).
- A fed track's origin says how many items were left out; their causes are kept from its first item (FEED-6).
- A module's clock that contradicts one of the project, and that no input defines, is refused by name (FEED-6).
- `ClockGraph::left_out` names maps of modules that would move recordings and are not used; the inspector shows them (FEED-6).
- `RunWriter::memory_newest_piece` is the number of the newest piece a run in memory holds (FEED-6).
- `RunWriter::cover_track_to` and `end_track`: how far one track is complete, apart from others on its clock (FEED-4).
- `StoreSource` made after a restart gives clocks the numbers they had, so a reader can go on (FEED-5).
- A feed refuses more than 16 MiB of maps that replace others in one run (FEED-3).
- `GapCause::TooLarge` names an item that the other side cannot take (FEED-1).
- An attach whose limits are too small for a block is refused (FEED-1).
- `StoreSink::close` is told how the feed ended (FEED-6).
- `RunWriter::add_map` between the same two clocks replaces the map before (FEED-5).
- `HostCarrier` and `ModuleCarrier`: a block feed over the link to a confined module (FEED-8).
- `eventfull_benchmarks -- block-feed` measures a feed into a module, calls beside it and a stuck reader (FEED-10).
- `eventfull_export_api`: one contract for every export format, in the app or as a program of its own (CORE-230).
- `eventfull_export_module`: write an export format as two small traits; requests, blocks and output steps are checked for it (CORE-230).
- `eventfull_export_testkit`: `check_module` checks that a module keeps the export contract (CORE-230).
- `eventfull_export_program`: the formats of an export module as a program of its own, with one line in `main` (CORE-230).
- `eventfull_export_client`: an app uses an export program like a module built in, each call with a limit (CORE-230).
- `eventfull_export_testkit`: `check_program` checks an export program over its input and output (CORE-230).
- `eventfull_export_host`: exports go through a module of the contract, whose answers are checked; a preview of the first rows (CORE-222).
- The shared settings groups of exports carry their model, so an app can build their form (CORE-230).
- NumPy export: samples as `.npz` with rate, gaps, scale and facts (CORE-229).
- WAV and FLAC export of samples as they are stored; WAV past 4 GiB, FLAC up to 24 bits (CORE-227).
- Export of digital levels as VCD (CORE-232).
- Export to ASAM MDF 4: tables, samples and CAN frames in one file, by a program of its own (CORE-233).
- Export of CAN frames as a candump log, Vector ASC or pcapng for Wireshark (CORE-231).
- Export of a table as JSON (CORE-226).
- The event table is a source of an export, its rows and columns as shown (AX-42).
- `decode::Cell` keeps a cut or rounded value in full for exports; mixed units get a column each (AX-42).
- `eventfull_export_picture`: a view laid out without a window and written as PNG or SVG (TL-61).
- A boxed `Source` is a `Source` (CORE-222).
- An export of samples whose scale does not fit exact numbers writes doubles and says so before (CORE-222).
- An export ends when its module writes far more bytes than its rows can need (CORE-222).
- Exports refuse disk images and old macro document formats (CORE-230).
- Exports leave free 1 % of the disk, at most 2 GiB (CORE-222).
- Exported files can be marked on Windows as files from outside (CORE-222).
- `Timeline::path_shape` gives the shape a path in window points draws on the lanes, or the part on them (TL-365).
- `ToolButtons` draws the selection tools without a timeline, the time range off with the host's reason (TL-365).
- `Timeline::set_own_tools(false)` leaves the tool buttons and their keys to the host (TL-365).
- `Timeline::set_comment_entries` puts a host's entries in place of the selection menu's Comment (TL-365).
- `Timeline::comment_on_selection` opens the composer on the selection (TL-365).
- `Timeline::set_ghost_pin` shows a pin at a time; `Timeline::pick_time` makes the next click pick one (TL-365).
- `EventTableView::under_path` names the rows and columns a path touches (TBL-7).
- `Timeline::set_spotlight(false)` keeps lanes from dimming around the item under the pointer (TL-206).
- `Sizes::torch_px` sets the torch's width, 8 to 200 points; `Motion::eased` eases the light over a time (TL-55, TL-206).
- `RunningPlay` in the shared `ViewContext`: a linked view moves the playhead at its own frames, whoever plays (API-1).
- The XY view plays on at its window's rate while the timeline is hidden; `XyView::cursor` tells its playhead (TL-150).
- `ViewState::pause`, `watches_play` and `drive_by`, for hosts that play a view themselves (IX-15).
- Transport: Shift+click and Ctrl+Shift+[ ] jump to any one lane's start or end; Ctrl+click rewinds (TL-359).
- An XY view says how much of a long path is drawn, and when it is thinned (TL-374).
- `XyRead::read_step` reads a long path over several frames; `XyView::set_reading` shows how far it is (TL-374).
- **Breaking:** `LaneState::Waiting`: a light of its own for a lane whose recording waits for its device (TL-243).
- Benchmark `xy-film`: the XY view's CPU time at 60 frames a second for 40 s of 192 kHz stereo (TL-374).
- An audio endpoint tells the modes it offers, `Exclusive` and `Shared`; `AudioInput::open_shared` opens it beside other programs (AUD-17).
- `AudioInputServer::listen_shared` listens without taking the device; an exclusive recording ends that stream and gives it back (AUD-17).
- Shared capture on Linux through PipeWire or PulseAudio, and on Windows through the audio engine (AUD-17).
- Inputs a Linux sound server has without a card, such as a filtered microphone, are endpoints for shared use (AUD-17).
- A shared recording starts without a probe, so also while another program uses the card (AUD-17).
- A first probe works while only the program itself listens: its listeners step aside for it (AUD-17).
- `eventfull_pulse`: a small client of PulseAudio's native protocol, every length from the server bounded (AUD-17).
- `eventfull-audio-check shared` prints an endpoint's levels without taking it from other programs (AUD-17).
- `in_use` names the programs that record through the sound server, not the server (AUD-16).
- `search` takes `gap`, the least time between two rows: a click that rings around the level is one row (QRY-2).
- `TimelineTrack::extent` gives the span of the items or samples a track shows, also while a run is recorded (QRY-2).

### Changed

- Takes wire_weaver 0.30.0 and ww_tape 5acdd169; files stay as before (CORE-63).
- **Breaking:** `RunRefused::EndLost`, `EntriesLost::indexes` and `Compacted::repaired` are new; exhaustive matches and literals add them (CORE-19).
- `Check::verdict` calls a project with a damaged index damaged and repairable, no longer whole (CORE-207).
- An import of 2 GiB of sound into one project file peaks at 83 MB of memory, not 599 (CORE-272).
- A zoomed-out lane over a live series in a stream file no longer stops short of the newest samples (CORE-272).
- `SeriesLane::samples_folded` counts the newest samples a lane folds for later frames; `samples_read` leaves them out (CORE-272).
- **Breaking:** apps move to egui 0.38.1 with eventfull: `egui_app_skill/references/egui-0.38.md` in vhrd_egui (TL-10).
- **Breaking:** signatures carry the types of egui 0.38; `WidgetInfo` takes an `egui::Role`, not a `WidgetType` (TL-10).
- eventfull turns on egui's `default_fonts` and `monochrome_emoji_fonts` itself (TL-10).
- **Breaking:** `Findings` of a step has `band_pairs`: how the errors of two bands of one fit correlate (DATA-9).
- **Breaking:** `Opening::read` of `eventfull_table_host` takes a `WantedOwned`, parts and recordings, instead of the parts (DATA-10).
- **Breaking:** `Reading::run` takes a `RecordingSink` after the rows: `&mut NoRecordings` for tables only (DATA-10).
- **Breaking:** `Progress` of `eventfull_table_host` gains `items_out`: a literal must name it (DATA-10).
- **Breaking:** `ReaderModule::read` and `JobCheck::read` take `Wanted`, parts and recordings, instead of the parts (DATA-10).
- **Breaking:** `ReaderModule` mounts a block feed: a module without recordings names `NoFeed` as its `Feed` (DATA-10).
- **Breaking:** `Found` gains `recordings`: a literal of `FoundOwned` needs `..FoundOwned::default()` (DATA-10).
- **Breaking:** `Rest` gains `short`: a literal of `RestOwned` needs `..RestOwned::default()` (DATA-10).
- **Breaking:** `Next` gains `Open` and `Room`: an exhaustive match must name them (DATA-10).
- **Breaking:** `Desk::choose` gives `WantedOwned`: a reader of tables goes through its `parts` (DATA-10).
- **Breaking:** `Bundle`, `BUNDLES_MAX` and `BUNDLES_BYTES_MAX` move from `eventfull_pipeline_api` to `eventfull_feed_api` (DATA-10).
- Breaking: `PacketItem::bytes` is a `HeldBytes`, over a mapped file or memory; it derefs to the bytes as before (TL-384).
- A closed run lists its tracks in the order they were added; those in stream files came last (CORE-257).
- Breaking: a reopened run numbers tracks in stream files as `Store::described` lists them, not as they were added (CORE-257).
- A run open for its definitions is opened further by its missing stream files alone, as one opening (CORE-254).
- Breaking: hosts of `SeriesTrack` call `read_range_on` after a layout until `is_range_whole`; an open may read a part (TL-383).
- **Breaking:** `rust-version` is 1.100, which `logweaver_marks` needs (TL-380).
- **Breaking:** `StoreError::Opening`, `Missed::Opening` and `Missing::Away` are new: a `match` over all variants needs them (CORE-250).
- `StoreError::is_away` is true for a run still being opened too: it is no damage (CORE-250).
- A large project of closed runs opens from few blocks, after its next close that wrote (CORE-248).
- An event lane over many small chunks reads only the chunks its window shows, no longer the whole track (CORE-251).
- A series timeline takes a piece's stated stretches where other runs share the track's id but not the piece (CORE-251).
- **Breaking:** `ProjectOptions` has a field `gather`: a literal without `..` needs it (CORE-248).
- An undo in a project file reaches entries from before its newest slots; a folder of pieces still refuses (CORE-248).
- A series chunk whose head does not read stays in its layer's reach in a run still written too (CORE-248).
- **Breaking:** `TimelineTrack::series_merge_with` takes the readers of the runs read on, not their stretches (CORE-248).
- Damaged entries and definitions before a project file's newest piece are told by their first read or the check (CORE-248).
- Takes wire_weaver 0.26.0 and shrink_wrap 8081630, as ww_tape and vhrd_egui do; files stay as before (CORE-63).
- **Breaking:** takes exact_units 0.3.1; a crate that names exact_units needs 0.3 too (CORE-63).
- Takes wire_weaver 0.27.0 and ww_tape 0.35.0; files stay as before (CORE-63).
- Takes wire_weaver 1d62a70fbb: `MountPresenceOwned::Up` states `load`, None for a served endpoint; files stay as before (AUD-15).
- **Breaking:** `SeriesLook::unit` and `IconTrack::unit` are a `LaneUnit` with the kind; `NumberField::symbol` is a method (TL-377).
- A lane parses its unit once, not in each layout: small lanes take far less time per frame (TL-377).
- Small lanes that only time moved on take turns: few are laid out per frame, the longest waiting first (TL-377).
- `StoreFiles::follow` and `StoreFiles::map` give a `FollowChain` and a `MapTape`, so other files can implement them (CORE-247).
- `ItemNumbers::unknown`: the gaps of a graph from items; a caller without gaps gives `&[]` (TRK-9).
- **Breaking:** `PlayerSettings` has the new field `renew_fade` (10 ms); a literal without `..Default` needs it (TL-104).
- On Windows a module needs no `unprotected` grant any more, and `closes_files` is true there (MOD-5).
- Breaking: `KeyOf` and `LaneDecoder::key` answer `Keyed` in place of `bool`; use `Keyed::from(bool)` (TL-375).
- Breaking: `Group` has `summary` and `waits`, `GroupCard` has `summary`; literals without `..Default` need them (TL-375).
- **Breaking:** `SavedType::entry` is None for a built-in type; `SavedType::of_items` finds a type by name or path (TL-93).
- **Breaking:** `ReadTimes` has a field `jumps` and counts ww_tape's reads in an open to write (CORE-225).
- Closed runs open from the project index: 4,464 reads to search 700 runs, not 528,500 (CORE-225).
- An open to write reads each place once: 1,049 reads for 700 closed runs, not 22,853 (CORE-225).
- `Runs::replace` takes lists of runs; `Ended::runs` and `View::runs` replace `run` (MOD-20).
- `StoreRuns` writes with `StoreOutput` instead of `StoreSink`; name the outputs' store by `with_output` where it is another (MOD-20).
- A pipeline program's status counts an item as done only once its output arrived (MOD-20).
- A flag bit without a name draws as "errors" alone: `FlagTable::error_names` leaves it out (TL-42).
- **Breaking:** `Findings` of a step has `limits`: the most a number not shown can be, with its confidence (DATA-9).
- `ExportModule` has a feed and the call `give`; `Shape` and `ShapeKind` have `SampleBlocks`: a match needs an arm (MOD-24).
- `CursorHeld::Pruned` is new: a match on `CursorHeld` needs an arm for it (FEED-4).
- The lock takes vhrd_egui at `c8bf7fd`, whose `ve_chart` has bars on bars, boxes, shaded marks and notes (DATA-14).
- The lock takes vhrd_egui at `0e2da98`, whose `ve_chart` has bars on bars, boxes, shaded marks and notes (DATA-14).
- **Breaking:** `input::chart_turn`, `strip_turn` and `move_by_strip` replace `ChartTurn::take`, `StripTurn::take` and `StripTurn::apply` (IX-23).
- `WheelKeys`, `StripKeys`, `WheelPreset` and `strip_wheel` are `ve_chart`'s, `WheelTurn` is `ve_chart_ui`'s, under the same names here (IX-23).
- The lock takes vhrd_egui at `b35e1fa`, whose `ve_chart` has bars on bars, boxes, shaded marks and notes (DATA-14).
- A plot of a new table puts a frequency on a log axis (DATA-3).
- `histogram::Axis::ticks` takes the axis' direction and unit, and gives fine lines too; `tick_texts` is gone (AX-2).
- Numbers on chart axes share one prefix, with the unit at the highest: "1.0 MHz", never "1e6" (AX-2, DATA-3).
- `histogram::Settings` has two new fields, `shown` and `fine_lines`; `PlotAxis` has `fine` (AX-2, DATA-3).
- An undo or redo that names a run whose data was pruned or dropped since is refused (CORE-236).
- A value under `data/` that does not name the run of its cells is refused as damaged (DATA-1).
- A regular axis whose neighbouring places are the same number is refused (DATA-1).
- The state of a memory project takes at most a quarter of its `MemoryBound`; past it edits are refused (CORE-236).
- A compact, a trim and a prune are refused while the open left out state slots, `Refused::SlotsLeftOut` (CORE-236).
- A check names objects an older build made differently, without damage; a cut redone there may read as undone (CORE-243).
- Breaking: `WriteItems::push_flagged` replaces `push_samples` as the method to implement; `SampleBatch` has `flags` (CORE-242).
- Breaking: `Cutter::values` takes the samples' flags beside the values (CORE-242).
- `Compacted` has `kept`, `Trimmed` has `held_by`; a trim may stop early (CORE-236).
- `prune_track` refuses a run that any version of a path names; copies take such runs of referenced projects (CORE-236).
- Breaking: `BLOB_BYTES_MAX` is gone. An attachment has no length limit unless a host sets `AttachmentLimits` (CORE-237).
- A file with an attachment above 64 MiB states wire `w4.19`; older builds refuse it (CORE-237).
- Breaking: `Clock::rate`, `resolution` and `ticks_per_second` are `None` for a clock that counts places (CORE-236).
- Breaking: `Clock::to_def` and `ClockDefOwned` from a clock are refused for one that counts places (CORE-236).
- Breaking: `sample_rate` of `eventfull_view` and `time::seconds` of `eventfull_export` give an `Option` (CORE-236).
- A map from or to a clock that counts places is refused as `Refused::MapOfPlaces` (CORE-236).
- Breaking: `CallOwned::wire` tells the oldest wire a file taking the call may state, in place of `needs_newest_wire` (CORE-236).
- Results of two inputs are named by the input's dimension, `(file=ice.wav)`, its key only where needed (CORE-111).
- `eventfull_export_module::Module` answers the module level by its `module()`, no longer by itself (MOD-14).
- Core wire `w4.18`, stated by files whose runs own their clocks: older builds refuse those (CORE-235).
- ww_tape is at 0.34.1; a clock that counts rows and no time is refused as `Refused::UnknownOrigin` (CORE-235).
- Breaking: `Anchor`, `ClipSource`, `PutMapSegment` and `DropMapSegment` name a run beside a clock's key (CORE-235).
- Breaking: `Compact` keeps the clocks of the runs it removes; it and `Prune` name kept clocks to let go (CORE-235).
- Breaking: `Entry::clocks` keeps each run's clock that a mark names, so the mark outlives the run (CORE-235).
- A run keeps at most 4096 clocks for marks (`KEPT_CLOCKS_MAX`); one more is refused as `Limit::KeptClocks` (CORE-235).
- `EntriesLost::kept_clocks` counts a file's kept clocks past that limit; the file opens without them (CORE-235).
- A run that a compact removes keeps at most 4096 clocks too; `EntriesLost::kept_clocks` counts the rest (CORE-235).
- A chain of undos, redos and reverts, each of the one before, has at most 1024 (`UNDO_DEPTH_MAX`) (CORE-241).
- A mark on a clock that its run defined otherwise before is refused as `Refused::ClockDefinedAgain` (CORE-235).
- A clock that a run defines is saved with that run, never by its key alone (CORE-235).
- A call on a clock's name that no clock has any more is refused as `Refused::NoClock` (CORE-235).
- A run whose inputs are all of modules counts as a module's (FEED-7).
- Breaking: view `ClockRef` and `GroupKey::User` have `run`; hosts call `save_clocks` and `load_clocks` around a saved layout (CORE-235).
- Breaking: views find clocks by name: `Lineage::spans`, `ClockFacts::of` and `Maps::read` take or give names (CORE-235).
- Breaking: a run's data is converted with `ClockGraph::route_for` and `convert_for`, by its own maps first (CORE-235).
- Breaking: `clock_differs` asks the inputs alone; `ClockRefused::OtherInProject` is `OtherInInput` (CORE-235).
- Layouts are `w5.35`; `Layout::clocks` keeps each clock's rate and origin, to find it in another project (CORE-235).
- The JSON export of threads has each anchor's `run`, null where no run defines the clock (CORE-235).
- Breaking: a bundle given to a run under a hash that is not its ApiHash is refused, `Refused::BundleHash` (FEED-6).
- Breaking: new variant `Change::Covered`: a run covers more time, or has a new clock, bundle or map (FEED-5).
- Breaking: pushes to a track after its `StoreWriter` was dropped are refused as closed (FEED-4).
- Breaking: `notices` takes the recording's `Mode`; `Endpoint`, `State` and `StreamInfo` have new fields, wire `w2.7` (AUD-17).
- CSV and tab-separated text are previewed as a table (CORE-222).
- A workbook refuses a table of more rows than its sheets hold before the start (CORE-222).
- **Breaking:** a packet FFmpeg refuses as invalid data is skipped: `FrameSink::skipped` tells of it, `Pumped::skipped` counts it (TL-372).
- While recording, a heat map's colours open at once to a louder sound and otherwise move slowly (TL-369).
- A heat map in decibels spans 60 dB at least, so noise alone stays dark; `set_least_level_span` sets another (TL-368).
- `HeatmapFloor` has a new field, `least`: the least span of a heat map's colours (TL-368).
- The light, the dimming and the hover card show in the frame the pointer reaches an item (TL-206, TL-182).
- During a drag, of a button or a file, no hover card shows and no lane dims (TL-206, TL-182).
- The hover card's numbers change up to five times a second, before four (TL-182).
- Breaking: `Motion` has the new field `still`, `Sizes` has `torch_px` (TL-206, TL-55).
- Breaking: `EventLane::torch` takes the width; `TORCH_RANGE_PX` replaces `TORCH_PX` (TL-55).
- Breaking: the command `eventfull-project` is now `ef`; `just install` puts it on PATH (QRY-1).
- Over a wide group the hover card tells the items within 24 points of the pointer, lit (TL-55).
- Breaking: `Spotlight` has the new field `torch`, `GroupCard` the new fields `whole` and `far` (TL-55).
- Layouts are `w5.34`: the core types they hold are at `w4.17` (MRK-14).
- Breaking: `WindowInput` has the new fields `tool_buttons` and `pin` (TL-365).
- A tool set during a drag takes effect with the next drag (TL-365).
- `Store::put_attachment` and `Store::attachment`: bytes such as a comment's picture, stored once by hash in the project file (MRK-14).
- `UserItem::attachments` names them; they stay while an item or an undo needs them, then go at a compact (MRK-14).
- `ProjectOptions::attachments` limits each attachment (64 MiB) and all of a project (no limit by default) (MRK-14).
- Editing a base comment copies its pictures into the overlay, so they stay when the base drops them (MRK-14).
- XY lines of more than 16 384 points are drawn whole on the GPU, over several frames (TL-374).
- Breaking: `BeamProvider::kept` is required, `BeamFrame` has `line_px`, `XyReadOn` has `left`, `XyCost` more fields (TL-374).
- Breaking: `BeamInput` takes the path itself, `Beam::segments` holds one update's, `TraceChange` is gone (TL-374).
- `Timeline::set_thread_part`: a host draws what it knows of a thread in the thread's card (MRK-5).
- Breaking: `FrameIndex::keys_len` is now `poll_keys_len`: pending while keys are read, none where that failed (TL-125).
- Breaking: Zyablik's `PlacedFrames` and the test index of `zyablik_review_ui_benchmarks` must implement `poll_keys_len` (TL-125).
- `FrameIndex::poll_key` and `poll_key_at` may be pending for any key, not only the first (TL-125).
- `TapeFrames` gives a frame after a few chunks of keys, not all: 2 network blocks, not 181 (TL-125).
- A `TapePackets` seek reads only the chunks of keys about its tick (TL-127).
- Undecodable or disagreeing keys no longer refuse `TapeFrames::open` unless it reads them: `TapeFrames::fault` tells them (TL-125).
- A picture lane tiles by frames zoomed in, and waits zoomed out, while keys are read (TL-130).

### Changed

- Core wire `w4.17`, stated only by files with attachments: older readers refuse those and read all others (MRK-14).
- `UserItemOwned` has the new field `attachments`: write an empty list for an item without any (MRK-14).
- Density bars keep their shape while zooming; `GroupMark::bin_px` and packets' `Group::bar_px` are their width (TL-30).
- `eventfull_export_base` is `eventfull_export_host`; `Format`, options, losses and text moved to `eventfull_export_module` (CORE-222).
- CSV and tab-separated text live in `eventfull_export_text`; `Csv`, `Tsv` and `Xlsx` are formats of an export module (CORE-222).
- **Breaking:** `ViewState::advance` takes an `Arc<dyn PlayClock>`, and a `PlayClock` is `Debug` (IX-15).
- A loop keeps the time past its end, so it stays in step with the clock (TL-212).
- **Breaking:** `ViewState::stretch_edge` and `jump_stretch` take `EdgesOf`: all lanes together or any one (TL-359).

### Removed

- `SampleFormat` and `export_samples`: a format takes samples through the contract, like tables (CORE-222).

### Fixed

- A backfill run whose stream file is gone no longer hides its run's own items in the timeline (CORE-278).
- A check, a compact and an open now agree on an index lost with the close behind it (CORE-207).
- `Check::damaged_data` also counts a chunk whose head reads and whose data is damaged (CORE-207).
- A compact keeps both copies of a definition 4 KiB apart; one lost sector could take both (CORE-134).
- An open reads the bundle of the core's types once, no longer up to eight times (CORE-225).
- Known: where a lost sector took the end of an older writer, a project opens to read only (CORE-273).
- `state_at` is not `whole` while a file ends in blank bytes, where a newer value may be lost (CORE-19).
- `Store::prune_track` refuses a stream file with a damaged index (`NotWhole`) and keeps the file (CORE-133).
- A run reopened behind damage gives no item a used number, or is refused with `EndLost` (CORE-19).
- A project whose close was lost keeps its whole state over later cuts and trims (CORE-165).
- A trim is refused with `StateNotHeld`, nothing removed, when the project could not open from the pieces left (CORE-165).
- `Store::open_read` shows the runs that lie behind a damaged block of definitions, and tells of the damage (CORE-165).
- A project moved or closed while the app starts a program is no longer refused as locked (LOC-5, CORE-121).
- A spilled store's file is cut as `ProjectOptions::cut` says, no longer in small pieces, after a compact too (CORE-198).
- A spilled store writes each definition twice from then on, against a lost sector, as a project file does (CORE-198).
- One lost sector no longer costs both records of a long definition, such as a bundle, in new files (CORE-198).
- One lost sector no longer costs all samples of a new stream file of one long chunk (CORE-254).
- The chunks and puts of a damaged index page now read, by a scan; the damage is still told (CORE-254).
- A compact keeps the last summary blocks of runs closed since the last cut; their newest samples had none (CORE-265).
- A transfer, `self_contain`, `copy_runs` and a killed writer no longer lose those summary blocks either (CORE-269).
- A project trimmed after a kill behind a cut opens again; its state went with the removed pieces (CORE-165).
- A compact on a disk too full for its first cut fails, and the store goes on writing (CORE-269).
- So does a spilled store, and any one-file store after a failed `Store::cut` with no run open (CORE-269).
- `Store::spill` to a disk without room fails and removes its file; the store and open runs write on (CORE-271).
- ww_tape b06ff883: a cut after resuming a closed piece carries the newest state item, no longer an older one (CORE-19).
- ww_tape 190aaf2e: items written after a crash inside the end of a piece are never summarised twice (CORE-19).
- zbus 6.11 replaces 6.9: a D-Bus message could end the sound card reservation's connection or fill memory (AUD-10).
- A compact joins the small pieces of a file that began in memory and never makes a file larger (CORE-208).
- An undo or redo that needs a removed run is stepped over, named in `stepped_over`; it blocked older steps (CORE-262).
- No undo or redo brings back a comment without its picture or its clock; it is stepped over instead (CORE-267).
- `Store::cut` keeps undo and redo in a one-file project, and in a memory project kept whole or spilled (CORE-268).
- The scenarios window marks passed and failed steps with signs its fonts have, not with boxes (SCN-2).
- A module whose link the client let go is always told as `LinkLost`, never as ended by itself (MOD-28).
- `Timeline::settled` is false while runs are still being opened: their lanes are to come (CORE-250).
- A closed run opened from an outdated file list opens again once its files are listed longer (CORE-261).
- A run closed on another PC opens with the last bytes of its stream files; it could lack them (CORE-260).
- A fit of bands goes on when a band falls to height 0 or bounds turn a step uphill (DATA-8).
- A live-logged run with tracks in stream files reopens after a stop; it was refused, so the recording ended (CORE-257).
- Of several graphics chips the one that takes a video's codec, profile and size decodes it (TL-386).
- `VideoInfo::decode` says `Software` where the device opened and did not take the stream (TL-386).
- `FakeInput` lists an unplugged endpoint as not present, as a system does; it stayed active in the list (AUD-1).
- Hovering live or moving marks no longer blinks the lane; `Surface::focus` is an `Option<Spotlight>` with a strength (TL-206).
- A gather that states the ends of many runs no longer reads the project index once a run (CORE-251).
- `Store::reopen` takes a run whose stream file numbers its track as the project file numbers another (CORE-257).
- A store in memory that drops its oldest pieces takes little more memory than it holds, not twice that (CORE-256).
- `Player::wait_ready` no longer answers too early after an index grew, nor stands before a full queue (TL-104).
- Run records and the catalogue open no stream file that the project file defines and states the length of (CORE-254).
- An open reads one of equal copies of a definition; damage in another shows in `ChainReader::verify_pieces` (CORE-254).
- An opening leaves the index pages of older pieces' live logs unread (CORE-254).
- A packet track of a closed run opens its own stream file alone, shared by all its readers (CORE-254).
- A series lane's value range never reads a whole track in one frame; it widens while reading (TL-383).
- A lane is drawn while the rest of its value range is on another PC (TL-383).
- Value ranges over samples with NaN come from summaries, not from every sample (TL-383).
- The lanes stay at their start while runs open, whichever run opens first (TL-383).
- They also stay there from the first frame on, and while a group slides in on top (TL-383).
- A gather asked for no longer cuts a piece for a scattered track whose chunks do not read (CORE-252).
- `buckets`, `compare` with `align` and times such as `+1s` work on a track that is being recorded (QRY-2).
- A query `Source` lists the tracks that came after its first question; before, it refused them as unknown (QRY-1).
- A closed piece's live log of over 131,072 items reads and recovers whole; broken since 0.80.0 (CORE-249).
- A run opened again keeps the items only its live log holds, instead of numbering others over them (CORE-249).
- Late items logged before a cut outlast a stopped writer, each once; broken since 0.80.0 (CORE-249).
- Runs of a project with 1,000 runs open in 0.8 s in all, before 6.2 s (CORE-250).
- A project with many runs no longer freezes the window: runs open beside the frames, their stretches say `loading` (CORE-250).
- Over another PC each run is opened once, not again at every block that comes (CORE-250).
- A run whose opening panics is said not to read; its lanes no longer say `loading` for ever (CORE-250).
- A closed run of 43 tracks takes 35 KB less memory in an open store and its catalogue (CORE-250).
- The index kept of a local project file takes 50 KB less memory for each run of 43 tracks (CORE-250).
- A scenario `Worker` refuses commands after `wait` returns None also when its thread panicked (SCN-1).
- A bounded store in memory drops a state track's old values, live too; the value in force stays (CORE-98).
- A flush of a memory project drops past its bound; few state values wait uncounted (CORE-98).
- A failed seek of `TapePackets` leaves it where it was; stream parameters not given yet are not lost (TL-124).
- A small lane keeps a value that stays the same live, up to where its own track is written (TL-377).
- A small lane pinned to one run holds its last value to the live edge and marks its gaps (TL-377).
- A state told again unchanged after a gap goes on there, in its lane and its graphs (TRK-9).
- A graph from items ends where its source was lost, not held over the gap to the live edge (TRK-9).
- A line of steps shorter than about a pixel is connected, no longer a row of dashes (TRK-9).
- A module on Windows starts in an app container without files or network, and in its job (MOD-5).
- A module on Windows gets no handle of the app but its three pipes (MOD-5).
- `clear_work` ends a module on Linux that outlived a crashed app (MOD-4).
- The track of an observed property shows its values with their unit, not as bytes, in old projects too (TL-93).
- The inspector shows a type told by the track's path, on both tabs (TL-93).
- `Field` and `numbers_of` read the items of a track whose type is told by its path (TL-93).
- `Store::read_relations` gives a run's late items after the project was opened again; they were left out unsaid (CORE-245).
- `items!` names a type by its public path, so items of a private module show by look and fields (MOD-18).
- `stop` ends a pipeline program's job that waits for a silent input (MOD-20).
- A pipeline program cannot put out a track it did not plan, or hang a job before its feed (MOD-20).
- A track whose output states no look no longer takes the look of another output of its type (MOD-21).
- A linked job whose looks cannot be kept leaves no empty run behind (MOD-21).
- A run holds the looks of every description an app takes: 1 MiB and 64 KiB (MOD-21).
- The reason with which a step or reader denies a call is cleaned before it is shown (DATA-9).
- A clip holds up to 4096 effects, no longer 32 (TL-163).
- A project past about 60 000 versions of paths is cut again, with every version carried (CORE-236).
- A state slot other than its entries say no longer stands over a later value; it is told (CORE-236).
- Places and counts of a file that no project reaches are told as lost, and the rest opens (CORE-236).
- What undoes the entries of a file takes bounded memory, whatever the file leaves out (CORE-236).
- Records in a coded block are told as damage, never passed over in silence (CORE-121).
- A grid tile whose head differs from the index is refused before memory is taken for it (DATA-1).
- A grid with a tile told twice and one missing is refused, not read as whole (DATA-1).
- A grid beside a rerun with other axes reads its own cells, no longer as empty (DATA-1).
- A table has no more rows than its cells stand for, so reading it ends (DATA-1).
- A memory project keeps the cells of a table being imported until it is listed (DATA-1).
- A read of one row is held to 64 MiB of texts too (DATA-1).
- Giving up an import is no edit of the person: their undo takes back their own edit (DATA-1).
- A regular axis whose rounded places are the same number is refused (DATA-1).
- A path naming a run with removed rows is refused; the run of its clock may lose data (CORE-236).
- An edit past the last place a project has is refused, never lost at the next open (CORE-236).
- A call too long for its entry is refused before it is applied, and the project stays open (CORE-236).
- A damaged state slot in a trimmed project is left out and counted, `EntriesLost::slots` (CORE-236).
- The undo of a keep joins its cut again; undoing the cut then brings everything back (CORE-243).
- An undo or redo that needs a trimmed run is refused (CORE-239).
- An undo after a redo takes a cut or value back; a refused undo of several items changes nothing (CORE-239).
- A crafted entry that repeats runs, tracks or stretches no longer takes seconds or gigabytes to read (CORE-241).
- The last report of a long call always arrives before its answer, also from a busy PC (MOD-15).
- `clear_work` no longer fails on Windows when another app uses a module folder at that moment (MOD-4).
- A module stayed busy for good after 16 jobs whose code had panicked (MOD-14).
- A run no longer reads the clock or map that a later run defined under the same key (CORE-235).
- A put of a referenced project's run that is refused leaves the run unknown to the project (CORE-160).
- A map added to a reopened run without a new track is in the file once the run closes (CORE-121).
- Clocks' names are made when a project opens, reads on or closes a run, not while drawing (CORE-235).
- The note on one key's many clocks lists 8 and counts the rest (CORE-235).
- An unsaved run takes no clock's plain key from a recording (CORE-235).
- While recording, a loud moment no longer blackens a heat map's quieter parts (TL-371).
- A track that stopped no longer says "live: being recorded" while its run is still written (TL-370).
- A heat map's colours no longer start hundreds of decibels too low where digital silence lies between the sound (TL-367).
- A group's card on a mapped clock names the item nearest the pointer, no longer the first (TL-55).
- An event at a clock's last tick no longer breaks its timeline; samples past it are refused (FEED-4).
- A track that cannot be finished no longer keeps its run from closing (FEED-4).
- Subscribers and readers of a run hear when its writer is dropped without closing it (FEED-4).
- "Not recording" marks, held values, folds and jumps agree: a recording ends at Stop, not at its last item (TL-277).
- An XY view draws a path of thousands of pictures right, not as one dot or nothing (TL-374).
- A picture of a view whose light takes many passes has all of it (TL-61, TL-374).
- A head's facts go under a host's widgets where they would break inside a word beside them (TL-312).

## [0.132.0] - 2026-12-24

### Added

- `Timeline::under_area` tells the time, tracks, items and values under an area or a shape of the screen (TL-364).
- `eventfull_export_base`: tables exported in pieces with exact values, progress, stop and no half file; CSV (CORE-222).
- `eventfull_export_xlsx`: the same tables as Excel workbooks, numbers as numbers, parameters on a second sheet (CORE-222).
- `SampleFormat` and `export_samples` in `eventfull_export_base`: samples written in the type they were recorded in (CORE-222).
- `eventfull_export_testkit`: a table with every kind of value and samples of every type, for tests of export formats (CORE-222).
- XY view: a Screen menu draws the path on black, the theme's ground or a real tube's face (TL-361).
- XY view: Glass rounds the screen's corners, darkens it towards them and spreads the beam's light (TL-361).
- XY view: a Selection switch hides the outline of the selected stretch; the selection stays (TL-361).
- `xy::XyScreen`, and `screen`, `glass` and `selection` in `XyLook` and `XyDef`; layouts are `w5.33` (TL-361).
- `phosphor::GlassFrame`, `BeamFrame::spread` and `BeamProvider::glass`, which every provider now implements (TL-361).
- `eventfull-project` answers questions about a project or tape: `summary`, `tracks`, `track`, `type`, `runs`, `run` and more (QRY-1).
- `eventfull-project made-from` says which results are stale, which input changed, where and why (QRY-1).
- `eventfull-project items` and `stats` print a range's items and figures; `--json` writes any answer as JSON (QRY-1).
- `eventfull-project mcp PATH...` answers agents over MCP, only for the projects and folders named (QRY-1).
- `eventfull_query`: the questions and answers as types, over a file or an open store; `eventfull_query_mcp` serves them (QRY-1).
- `eventfull-project buckets`, `histogram` and `spectrum` show a range's shape, values, and strongest frequencies (QRY-2).
- `eventfull-project search` finds items or stretches of samples by level, value or text (QRY-2).
- `eventfull-project compare` puts two tracks, runs or ranges side by side (QRY-2).
- `--clock` reads and shows times on another clock; `stats` adds rate, RMS and deviation (QRY-2).
- `Source::ask_within` takes a `Budget` with read limits and a cancel flag; `eventfull_query_mcp::answer` cuts replies (QRY-2).
- `Source::on_clock` reads and tells times on the asking program's own clock where a question names none (QRY-2).
- `eventfull_view`: run settings, hole reasons, clock map rows and storage names are public, no longer the widget's own (QRY-1).
- Jumps to the previous and next start or end of a recorded stretch, Shift+[ and Shift+] (TL-359).
- Sound inputs can be listened to before a recording: `AudioInputApi::listen` sends levels, `activity` says what runs (AUD-15).
- `AudioInputApi::in_use` names the other programs with a sound input; `listen` takes the device only with `take_over` (AUD-15).
- `AudioInputApi::clear` starts one listener's held peaks and clipped samples anew (AUD-15).
- `eventfull-audio-check listen` checks listening, a recording joined without a reopen, its stop and an unplug (AUD-15).
- `FakePace`, `FakeInput::release`, `unplug`, `plug` and `set_sessions`: a fake sound card driven step by step (AUD-15).
- `eventfull_gpu` builds for wasm32; its feature `webgl` adds WebGL2 beside WebGPU (TL-360).
- Space and the first play button stop at a recorded stretch's end; Shift+Space and the second play on (TL-359).
- `ViewState::play_stretch`, `toggle_play`, `toggle_through`, `jump_stretch`, `stretch_edge` and `set_stretches`; `Player::set_until` stops a player there (TL-359).
- `Timeline::moved(ctx)`: a timeline taken to a window on another thread keeps its view, selection, folds and undo (TL-362).
- `Store::write_file_bytes` and `Store::from_file_bytes`: a memory store saved as and opened from a project file's bytes (CORE-224).
- `eventfull_store`, `_view` and `_timeline` run in a browser page, without threads; `write_queued` once per frame (TL-360).
- A lane computed over a span is marked "not computed" outside it; its card offers the host's entries (TL-363).
- `Timeline::set_computed_over` says which lanes are; `LaneAction::on_empty` puts an entry on that card (TL-363).

### Changed

- Breaking: the bar's rewind is the jump back; `REWIND_LABEL` is `BACK_LABEL`. Shift-click rewinds at once (TL-359).
- Follow eases the window to its place when it takes over during play, not in one frame (TL-197).
- Breaking: `AudioInputServer::open` returns a `RecordStream`, which joins a listened stream; `I::Stream` must be `Send` (AUD-15).
- Audio input types are on wire `w2.6`, additions only (AUD-15).
- A sound input's gain, mute and probe work while listened to; the stream may close for a moment (AUD-15).
- A Windows program using a sound card is named by its file when its session has no name (AUD-15).
- **Breaking:** `TransportAsk` has `Stretch`, `Through` and `Pause` in place of `PlayPause`; `transport.play_pause` is Shift+Space (TL-359).
- Breaking: `LaneView`, `CommentWriter` and `ClipWriter` need `Send`; hosts replace `Rc` and `RefCell` in theirs (TL-362).
- Breaking: the closures of `LaneNotes`, `LaneActions` and `SelectionActions` need `Send` (TL-362).
- **Breaking:** `unrecorded::marks` takes the spans with their `Absence`, and `UnrecordedMark` has it as `absence` (TL-363).
- Opening a project reads each place once, in file order: 45 reads for 800 closed runs, not 18,808 (CORE-225).
- Damaged data in a closed project is told by its first read or `eventfull-project check`, not at open (CORE-225).
- `PieceSources` has `file` and `path`, with defaults: readers of the same piece files share their indexes (CORE-225).

### Fixed

- A run's reader refuses a project file holding another run's types on an unreadable wire, as a folder's did (CORE-225).
- The question `check` works on a memory project saved to a file; `Source::path` returns a `PathBuf` (QRY-1).
- An API bundle stored with its generic types already instantiated decodes, instead of showing bytes (TL-90).
- An item that is a quantity itself is labelled with it, 605 mA, instead of with nothing (TL-90).
- An item that is a quantity itself keeps its unit in table cells: 100 mA reads 0.1 A (TL-160).
- A result stays current when a later recording brings a clock of its own to the track it read (CORE-104).
- Timelines in windows with their own egui contexts no longer take the lead from each other every frame (TL-362).

## [0.131.0] - 2026-12-23

### Added

- A type a file only names is shown as the program knows it; the inspector says where from (TL-358).
- `known_types::KnownTypes` and `Decoders::set_known_types`: the definitions a program embeds, used after the file's (TL-358).
- `RunWriter::add_bundle` gives an open run the definitions of a device found while it is written (CORE-221).
- A double click on the overview strip fits all the data; a right click opens the width button's menu (TL-21).
- `arrange::OverviewScale`: where the run and the window lie on an overview strip (TL-21).
- A stale lane's light says which input or setting changed and offers to compute again (TL-338).
- A line under the last lane lists the hidden tracks and shows them again; hiding one offers Undo (TL-339).
- `IconRenderers::fit` and `Decoders::icons_fit`: whether an icon says anything of a track's values (TL-341).
- Phosphor switch and persistence on the XY view: its path as a CRT's light, drawn on the GPU (TL-329).
- `phosphor::BeamProvider`, which `GpuLanes` implements, `xy::Beam`, `Colors::beam` and `beam_hot` (TL-329).
- `Layout::xy`, `LayoutOwned::xy_look` and `set_xy_look`: an XY view's look, kept by name; layouts are `w5.31` (TL-329).
- `card::CardClock` words a card's time line and its distances; `Row::decimal_mark` says where a number aligns (TL-55).
- `card::quick` and `card::no_data` draw a card in one order of lines, 320 points wide at most (TL-55).
- `Timeline::inspect` opens a track's inspector as a window inside the app, with a rail of six sections (TL-345).
- The inspector's Type section: an item's fields with units and texts, and its `ww_self` record (TL-345).
- Gallery page "Inspector": a track's window opened on events, a series and spans (TL-345).
- `amount::sample_rate`, `group_digits` and `type_tree::no_resolve` in `eventfull_view` are public (TL-345).
- `Store::follow_definitions`: how many definitions the followed runs of a store open to read took (CORE-212).
- `inspect::made_from::MadeFrom`: a track's chain of producers, their settings by name, and stale or lost inputs (TL-344).
- `inspect::time::TimeFacts`: a track's clock, maps with their error, layers and holes (TL-346).
- The inspector's Made from section: the chain as boxes that open their tracks, settings, inputs and results (TL-344).
- The inspector's Time section: a strip per layer, gaps, clock maps; a click moves the cursor there (TL-346).
- `SampleStore::analysed`: a sample track made by a real producer, with its settings and input (TL-344).
- `Timeline::run_extent` and `TrackShape::of` are public (TL-346).
- `inspect::overview`: a track's state, three numbers, a line per section and its picture's axis, as data (TL-328).
- The info window shows a track's picture, numbers and a line per section; a click opens the inspector there (TL-328).
- `Timeline::overview`: what a track's open info window says (TL-328).
- The inspector's Contents section: a whole track counted in the background and drawn, with Cancel (TL-348).
- `eventfull_view::inspect::contents` lays out what a whole track holds: fields, samples or cells as figures (TL-348).
- `eventfull_field` reads quantities of any stored type without a resolver; `numbers_of` lists a type's numeric fields (AX-37).
- `inspect::storage::StorageReader` in `eventfull_view`: a track's file, chunks, summaries and compression, bounded at any length (TL-349).
- The inspector's Overview section: the info window's picture, numbers and lines; a line opens its section (TL-345).
- The inspector's Storage section: a track's file, chunks along time and compression; a click moves the cursor (TL-349).
- `amount::sample_rate`, `group_digits`, `type_tree::no_resolve` and `heatmap::round_step` in `eventfull_view` are public (TL-345, TL-349).
- `inspect::words::plain_words`: a doc comment without its marks; the inspector's Type and Made from show docs so (TL-344).
- `Decoder::severity` and `level`: how bad and how strong an item is; `LaneDecoder::group` counts a group by them (TL-55).
- `card::GroupCard`: what a dense group's card says of its kinds, gaps or levels (TL-55).
- `amount::item_rate`: how often items come, in hertz (TL-55).
- `card::PairCard`: a value against the expected one, two runs compared, an item and its answer (TL-55).
- `Timeline::set_pair_card` shows a host's card in place of an item's or a lane's own (TL-55).
- Heads, groups, the cursor, playhead, selection, markers and project's ends have the lanes' card (TL-55).
- `Timeline::thing_popup` says where the card over a head, group or marker lies (TL-55).
- The inspector's Type section draws, beside each field, the values it takes in this track (TL-345, TL-348).
- P pins the card under the pointer with every field; a line leads to its item (TL-352).
- Cards over series, bits, heat maps and histograms: value, time, distances, and the spread of samples zoomed out (TL-350).
- The ruler shows the pointer's time, its distance from the cursor and the time on a second clock (TL-350).
- The inspector's Overview section: the info window's parts over the page's width; a line opens its section (TL-345).
- P pins the card under the pointer with every field, a line to its item, plain-text Copy (TL-352).
- `SeriesLane::scale_ends`: the lower and upper value ticked on the row at a point (TL-55).
- The XY view's light in the colours and decay times of real phosphors, P1 to P39 (TL-355).
- Grids under an XY view's path: lines, dots, scope graticule, polar and constellation, each with a strength (TL-355).
- `XyView::set_units`, `set_controls` and `screen_theme`; `XyDef` keeps tube and grid, layouts are `w5.32` (TL-355).
- `ChunkRef::end_item` in `eventfull_store` is public: past a chunk's last item (TL-349).
- `eventfull_store::is_store_clock`: whether a clock is the store's own, not a producer's (TL-346).
- `SampleStore::damaged_chunks` and `damaged_placed`: tracks with several damaged chunks, or on another clock (TL-346).
- A card says why a lane is empty: not recording, a gap, no events, or the nearest events' distance (TL-325).
- A pinned group lists every item, scrolling in a bounded height; Copy takes up to 10 000 of them (TL-352).
- `eventfull_follow::{carry, carry_units, undefined_types}` and `eventfull_field::unit_symbol`: a run defines the types it names (AX-41).
- `RunWriter::add_events_tracks` defines several event tracks in one step, with one entry in the project (CORE-218).
- `Outlasts::Process`: a run and its project close without waiting for the disk, for programs of one log line (CORE-219).
- `ProjectFile::sync` waits until the disk holds what was written (CORE-219).
- `ProjectFile::piece_written` tells of the newest piece and reads none before it (CORE-220).
- `ProjectFile::runs_len` counts a project's runs; `StoreError::is_damaged_end` tells an end that takes no more (CORE-220).

### Changed

- `SavedType::read` takes the program's `KnownTypes`; `FoundIn::Known` replaces `Build` and `LaterBuild` (TL-358).
- Breaking: `Rung::Overview` names a grid's space overview levels; an exhaustive match on `Rung` needs an arm (CORE-214).
- The track information lists each run of a grid with its steps, chunks and bytes (CORE-214).
- **Breaking:** `RulerLayout` has fields `offset_shared` and `wall_unit` (TL-332).
- An events track without events says "no events" in its head, not "none" (TL-337).
- Each kind of missing data has one word, from `absence::Absence`; "evicted" is now "dropped" (TL-337).
- **Breaking:** `EventLane` has a field `empty` (TL-337).
- **Breaking:** `Stale` has a variant `Grew`: the input was written on after the result ended (CORE-104).
- **Breaking:** `LaneState::Stale` holds `causes`, `StoreFacts::stale` the `StaleCause`s; `LaneAction` has a field `recompute` (TL-338).
- **Breaking:** `arrange::Input` has a field `hidden` and `Arrangement` one for its place (TL-339).
- A series of plain numbers no longer offers Icons, saying why, until an icon is registered for it (TL-341).
- A lane's automatic value range eases to a new one; a live peak stays inside throughout (TL-340).
- **Breaking:** `theme::Motion` has a field `range` (TL-340).
- Buttons that stand together have one size: the corner's, and those of the lane menu's rows (TL-333).
- The follow button stands below the three ruler styles, as large as the settings button (TL-334).
- A slider of fixed steps moves by its handle only; its number opens the list of steps (TL-335).
- The keyboard focus ring is thin and neutral, no longer red, and never shows after a click (TL-336).
- **Breaking:** `XyView::new` takes the paths' `Clock`; `show` takes `(theme, beams)`, `None` for lines alone (TL-329).
- **Breaking:** `XyResponse` has `look_changed`, `theme::Colors` has `beam` and `beam_hot` (TL-329).
- Breaking: `eventfull_follow::record` takes a `ProducerCrate` and the run's options, to give them the settings' bundle (CORE-216).
- Breaking: `producer_crate!` takes `crate` and a commit; the function `producer_crate` is `crate_version` (CORE-216).
- The typed items a run's reader describes include the settings of the project's derived runs (CORE-216).
- `ChainReader::explain_grid`: a grid's chunks, bytes and summary levels over a range of time steps (CORE-214).
- `GridIndex::chunk_count`: the chunks of a grid's cells (CORE-214).
- `GridPart::shown`: the time steps and ticks a part of a grid shows (CORE-214).
- A lone item's card shows its key value, distances and three fields; its foot names what it leaves out (TL-55).
- A card's numbers align on their decimal mark, units in a column of their own (TL-144).
- The card over a hole has its state's light, the stretch with its length, and why (TL-325, TL-230).
- A drop's card names its limit, no longer the wall time it happened (TL-230).
- **Breaking:** `ItemsCard` has a field `cursor`, which a lone item's distance is measured from (TL-55).
- **Breaking:** `holes::card`, `HoleCard` and `HoleKind::title` are gone: `NoDataCard::hole` words a hole (TL-325).
- `Store::timeline` keeps its layers and closed runs' tracks until the project changes; asking again is near free (CORE-215).
- A run carries API bundles longer than 65,535 bytes; `eventfull_core`'s own may grow past that too (CORE-63).
- **Breaking:** `sheet`'s `RunFigures` moved to `inspect::overview`; `kind_name`, `item_type_name`, `facts_line`, `origin_line` to `inspect::words` (TL-328).
- **Breaking:** `eventfull_view::sheet`, `card::sheet` and `Timeline::sheet` are gone; `Timeline::overview` takes their place (TL-328).
- Table columns write their numbers in one prefix, aligned on the decimal mark; decoded integers group their thousands (AX-1).
- The width button and the selection's chip keep their width while a zoom or a count changes them (TL-139).
- Transport and bottom bar cards: name, key, what a click does now, or why it is off (TL-237).
- Breaking: `card::Mark` has a variant `Lane`, a swatch in a lane's colour (TL-55).
- A dense group's card counts its items by kind and names the nearest one, not the first items (TL-55).
- **Breaking:** `card::ItemsCard` has `group` and `near` in place of `before` (TL-55).
- A click on a stale lane's light computes it again; the button in its tooltip is gone (TL-338).
- **Breaking:** `HeadFacts` has `title`, `rows` of `HeadFact` and `note` in place of `hover` (TL-319).
- **Breaking:** `card::summary` is gone (TL-55).
- **Breaking:** `card::values` is gone, `card::lane::lane` draws a `LaneCard`; `RulerLayout` has a field `pointer` (TL-350).
- A lane's head says "no events" only for a track that holds none, not at a cursor between events (TL-337).
- **Breaking:** `HeadChip` has a field `keeps_room`: the chips hold still where the cursor finds no event (TL-337).
- **Breaking:** `Stale` has a variant `Grew`: the input took more items after the result ended (CORE-104).
- **Breaking:** `StoreNote` has a variant `ReadUpTo`: how much of an input a result read (CORE-104).
- **Breaking:** `RunOptions` and `RunSnapshot` have a field `kept_back`: a run being written stays off the timeline until put (CORE-111).
- Core wire `w4.16` (`StoreNote::ReadUpTo`): older readers refuse such files; older files read as before (CORE-104).
- The XY view's Phosphor, persistence and Fit are one segmented control; a switch that is on is not blue (TL-329).
- `EventsProducer::track` replaces the producers' own `track`: a rate's and a histogram's is a `TrackId`, no `Option` (AX-33).
- **Breaking:** `XyLook` has `tube` and `grid` and is no longer `Eq`; `BeamFrame` has `exposure` (TL-355).
- A lane's head counts the first event of a run at the cursor, where the stretch not recorded ends (TL-337).
- **Breaking:** `series::Cut` has the gap's `span`, `Pointed` a field `no_events`, `NoData` a variant `NoEvents` (TL-325).
- **Breaking:** `ProjectOptions` and `RunOptions` have a field `outlasts`; `Refused` has a variant `Hole` (CORE-219).
- **Breaking:** eventfull up to 0.130 reads a project opened again since only up to a short close (CORE-219).

### Fixed

- Spectrograms and series made from a series hold the definitions of their units, not only the names (AX-41).
- `track_bytes` counts a grid track's blocks; it reported 0 B in memory and on disk (CORE-214).
- The overview strip shows how a window past the project's ends and the project lie to each other (TL-21).
- The ruler's label step no longer changes from frame to frame while the window follows a live edge (TL-330).
- Offset labels far from the cursor differ and are exact; the head says the part they share (TL-332).
- The ruler's head names the unit of the wall labels' last digits: "12:03:14.750 094 500 ns" (TL-332).
- A selection's length on the ruler keeps its fraction above a minute: "1 min 03.450 s" (TL-332).
- The compact ruler writes offsets of minutes as "+1:05", so none is left out (TL-332).
- At a live edge, an event lane's head drops its count and labels no longer flicker (TL-330).
- "Not recording" is written once per lane, never cut or under another text (TL-337).
- The cursor's values no longer show beside "not recording", nor in rows too thin for them (TL-337).
- A result kept in RAM, or computed while its input is recorded, is no longer shown stale (CORE-104).
- A result over a range not recorded yet is no longer stale for the part to come (CORE-104).
- A lane of plain numbers saved with icons draws its lines and says so, no longer blank (TL-341).
- Crate `eventfull_spread`: a whole track's fields, samples or cells in bins with quantiles, on a cancellable thread (AX-37).
- `eventfull_view::inspect::type_tree`: an item type as a tree with units and sizes, and its `ww_self` entry (TL-343).
- A derived run saves its settings' type, wire version and bundle: names, texts and units read from the file (CORE-216).
- A derived run names the producer's commit in builds that take the crates by git (CORE-216).
- `ProducerCrate` and `COMMIT` in `eventfull_follow`: a producer's crate as its runs name it (CORE-216).
- The settings of the producers are on wire `w1.0`, their snapshots checked by `just lint` (CORE-216).
- `ChainReader::layout_spans` and `fold_layout`: each block's owner, kind, place, bytes per column and codec, no payload read (CORE-217).
- A compact keeps only the newest put of each state slot a piece: smaller file, faster opens (CORE-212).
- Opening a project to read, and its first catalogue, no longer copy every shared definition per closed run (CORE-212).
- A track's layers and coverage grow near linearly with its puts: 1 ms at 400, from 527 ms (CORE-213).
- `eventfull_spread::Detail`: the same along time, lengths and pauses of items, the largest sample, a grid along its axes (AX-37).
- A producer's field reads a bool as 0 or 1, and an optional number where the item holds one (AX-37).
- `ChainReader::fold_layout_with` gives each span as it is counted; `GridIndex::cell_chunks` lists a grid's chunks by tile (CORE-217).
- A histogram's axis writes its ticks with the same decimals, and counts have their thousands apart (TL-350).
- A result is no longer stale because its input is still open or closed later with nothing more (CORE-104).
- A result over a capture still being recorded no longer says its input is no longer shown (CORE-104).
- A rate and a histogram add their track at begin, so results over them can follow at once (AX-23, AX-34).
- A track's overview lasts to its items' latest end, also where an end chunk is damaged (TL-328).
- A track's overview names damage in a grid, and damage that only its mean length finds (TL-328).
- An overview's quiet level is no longer "0.000"; it names at most 12 inputs, readers or fields (TL-328).
- An overview's wide numbers stay in their columns; its state, picture and storage bar have tooltips (TL-328).
- The card of a lane's scale names its lower end first, and the ends of the row pointed at (TL-55).
- The playhead's card changes four times a second at most (TL-55).
- A pinned card keeps its width while the cursor moves (TL-352).
- A long title by a pinned card's arrow is cut, its distance whole and in the window (TL-352).
- A group's pinned card and a selection's card group the digits of their counts (TL-55, TL-352).
- A card of bits has a dash for another line that is both low and high under the point (TL-350).
- A value's distance from the cursor that shows only zeros has no sign (TL-350).
- A track's count no longer takes the items after a lost chunk twice, and says the lost ones (AX-37).
- The Contents section says damaged items of a track without number fields; items lost no longer count as quiet (TL-348).
- A live track's count makes a new report only once the last one was taken, not at every write (AX-37).
- The Contents section's time axis holds the last sample, one start time has no rate, infinite samples are gaps (TL-348).
- The Contents section redraws a new count's heat maps, finds tracks a live run adds, cuts wide numbers (TL-348).
- The Type section no longer calls a track of damaged items empty (TL-345).
- The card of a scale names its row where the lane has several (TL-55).
- The card of lanes drawn together keeps their rows in order; the one nearest the pointer is only marked (TL-350).
- The card over a series has the unit by the value at every zoom, never by the title (TL-350).
- The inspector's Time page and Overview show where a grid is damaged, once a read found it (CORE-214, TL-346).
- `explain_grid` tells a grid's read, unread and damaged chunks apart; it gave a file's as unread (CORE-214).
- The inspector's Overview and Time say one length: a last sample lasts one period, an instant none (TL-328, TL-346).
- A project whose newest piece lost a page of its index reads up to there; it was refused (CORE-220).

## [0.130.0] - 2026-12-23

### Added

- `reads_wire` in `eventfull_core`: whether a definition reads a value stored on a wire version (CORE-211).
- `known_type` and `StoredAt` in `eventfull_field`: a type found in a known bundle, and the fields its file holds (CORE-211).
- `stream_item` and `known_stream` in `eventfull_field`: the item type of a stream, found by its path (TL-93).
- `Decoders::for_described_track`: a track's decoder by the bundle its run carries (TL-93).
- `LaneSources::groups` and `SourceGroup`: a lane's layers by the project holding their data (TL-327).
- `ChunkedLane` in `eventfull_samples` and the gallery page "Layers by project": a lane written in 42 runs (TL-327).

### Changed

- `Field::new` reads `eventfull_core` types of earlier builds by wire version; fields the file may lack are `Absent` (CORE-211).
- `Decoders` reads a type without its bundle by wire version, not package version, and hides fields it may lack (CORE-211).
- Breaking: `Decoders` shows text or hex for a type without its bundle and of no or a newer wire (CORE-211).
- `card::QuickCard` and `TooltipItem::quick`: a tooltip's lines in one order, as data; the painter follows (TL-55).
- `RowMut::key`, `outcome`, `in_title` and `text`: a decoder says where a row stands on the card (TL-55).
- `card_place::place`: where a card lies by its lane, head or button, for either orientation (TL-55).
- `Decoder::item_kind`: an item's kind; a lone item's `QuickCard` has the last one of that kind before it (TL-55).
- `RowMut::main`: a decoder's main fields come first on the card; CAN signals, a burst's and a packet's do (TL-55).
- `value_place::value_place`: where a lane's value stands while the pointer is on the ruler (TL-323).
- `no_data`: the reason a point of a lane shows no data, and its card, as data (TL-325).

### Changed

- The card over the lanes lies under its lane beside the pointer's column, off the lane's data (TL-55, TL-182).
- That card goes at once on the wheel, a press or a key that moves the view (TL-182).
- Under a resting pointer that card changes at most four times a second and keeps its item during scrolling (TL-182).
- `TOOLTIP_DELAY` is 0.5 s, for heads and buttons; the lanes' card rests for `Motion::card_rest`, 0.2 s (TL-55).
- **Breaking:** `Motion` has fields `card_rest` and `card_update` (TL-182).
### Changed

- **Breaking:** `theme::Colors::accent_wash` is `wash`, a neutral ground under what is picked or on (TL-321).
- Toolbar toggles, tools and the time selection stand on a neutral ground with a thin red edge (TL-321).
- An open comment thread, tags, the histogram's picked range and the ruler's span are no longer red (TL-321).
- vhrd_egui 0.80.0: the consumers follow it.
### Changed

- Lanes decode by the bundle their run carries; the host need not pass it (TL-93).
- A stream track without an item type shows its values by its path, no longer as hex (TL-93).
- The layers list has one row per project, its runs in a fold, and scrolls inside the window (TL-327).
- A layer's row says how long it covers, "over 40 s", no longer "over a span" (TL-327).
- **Breaking:** `Decoders::per_run` takes the run's `Described` as well (TL-93).
- A lane's value at the cursor keeps its digits, sign and unit in place at every width (TL-157).
- The lane menu's "Width" offers spaces or zeros in the unused digits; the natural width is gone (TL-157).
- A lane changes its prefix up from 1 200 and down under 0.8, not at 1 000 (TL-45).
- A value lane without a value at the cursor shows a dash with its unit, no longer "no data" (TRK-2).
- A heat map writes its axis in one prefix and its pointed coordinate and level at one width (TL-157).
- Thousands are grouped by a thin space (U+2009) in counts and values alike (TL-45).
- **Breaking:** `LaneDigits::plain`, `exponent`, `decimals` and `series::value_text` are gone: `value_shown` writes the number (TL-45).
- exact_units with `format::Field`, taken by the lockfile.
- The selection's Δ, its rate, the view's width and a held sample's age keep digits and unit in place (TL-201).
- The readout bar's Δ has every decimal of its clock's tick, the ruler's three, the rate two (TL-201).
- Durations from a minute up read "3 min 20 s", no longer "3:20 min" (TL-201).
- **Breaking:** `ruler::{fmt_dur, fmt_dur_exact, fmt_off, fmt_hz, delta}` are gone: `time_text::duration_of` writes them (TL-201).
- **Breaking:** `RulerInput::extent` takes what the view holds of its Δ: `ViewState::held_extent()` (TL-201).
- Sizes round to three digits, a card's with "~": "~12.3 kB", never "1000.0 kB" or rounded down (TL-324).
- A drive's free space and a move's copied bytes keep the unit and width of the whole (TL-324).
- **Breaking:** `card::Size`, `SizeValue` and `overlay::bytes` are gone: `amount::Size` writes sizes (TL-324).
- `decode`'s `RowMut::unit` takes any `Display`; `Sheet`'s `measure` any `Into<String>` for the unit (TL-324).

## [0.129.1] - 2026-12-23

### Added

- `ReaderWork::indexed`: the definitions, index entries and pages a reader walked to take its pieces (CORE-209).
- `StoreError::State`: a rewrite refused for its project's state, naming the calls lacking (CORE-210).
- `StoreOptions::unsure_state`: refuse a rewrite when the state can't be told whole; by default it goes on (CORE-210).
- A state track takes a gap (`EventsWriter::gap_from`, `gap`, `gap_over`): its state is unknown until the next write (CORE-136).
- `Store::open_gap` and `Timeline::run_holes`: a gap still open, and the holes of a run no put shows (CORE-136).
- A state lane shows a gap; its card says since when the value is unknown (TL-46).
- `SampleStore::state_losses` and `begin_states`: a state track with gaps, and one being written (TL-46).

### Changed

- A compact reads the whole file once more: 1.1 s for 1.4 GB with 1000 runs (CORE-210).
- **Breaking:** `Compacted` and `Contained` have a field `unsure`: why the state can't be told whole (CORE-210).
- **Breaking:** `StoreOptions` has a field `unsure_state` (CORE-210).
- Core wire `w4.15` (`Call::GapFrom`), view `w5.30`: older readers refuse such files; older files read as before (CORE-136).
- `StateAt` has `unknown_since`: inside a gap it is set and `item` is none; callers fill the field (CORE-136).
- `StateLaneInput` and `IconStates` take `unknown`, the gaps to leave out; `holes::card` takes whether the track holds states (TL-46).

### Fixed

- Opening a run of a project file costs the same however many runs the file holds (CORE-209).
- A compact, self-contain, transfer or trim no longer loses data for good when the state lacks calls (CORE-210).
- A lane being computed whose writer said no edge shows its progress as not known, not as 0 % (TL-243).
- A closed run being reopened or pruned stays shown as closed; snapshots and reads no longer miss it (CORE-105).
- `eventfull_core`'s types bundle, a part of every file, is 3 KB shorter: at its limit no file could be written (CORE-136).

## [0.128.0] - 2026-12-22

### Added

- `eventfull-project check`: whether a project's state holds every call its entries make; exits 0, 1, 2 or 3 (CORE-207).
- `eventfull_store::check`: the same check for a program; it only reads, also a project being written (CORE-207).
- `ProjectModel::pass_over`: a model passes over an ordinal of a track whose entry it can't take (CORE-207).
- `eventfull_export::utc_of_wall`: a wall time as a UTC date and time (CORE-207).
- The transport has Rewind: the playhead goes to the run's start (`ViewState::rewind`) (TL-310).
- `docs/design/mockups/tooltips`: mockups and rules of one tooltip for lanes, heads and ruler (TL-55).
- `ProjectFile::wall_of`: the wall time an entry was written at (CORE-167).
- A reader in the writer's process sees a grid's time steps as they are pushed, before a seal (CORE-206).
- `ChainReader::visit_numbers` and `SeriesInput::visit` read a series of any numeric element as numbers (AX-36).
- A series lane's value range can follow the window, to its min and max or to round values (TL-308).
- A series lane's value range can keep zero in its middle (TL-308).
- `SampleStore::with_swell`: a series whose amplitude grows along the run (TL-308).
- Rows of channels each centre a range that follows the window on their own channel, all of one span (TL-308).
- A row whose range leaves zero out shows "0" with an arrow on zero's side (TL-308).
- `SampleStore::with_offset_channel`: a series of three channels, the second at an offset (TL-308).
- Every lane ends where the project does, in a torn edge, with a quiet outside past it (TL-311).
- `Timeline::tape`, `eventfull_view::tape`: where the project starts and ends on the view's clock (TL-311).
- `Colors::outside`, `SampleStore::short`, `SampleStore::imported_sound` (TL-311).
- `LaneActionGroup`, `LaneActionControl`, `LaneInput`, `LanePicture`: how a host's lane entry is grouped and drawn (TL-317).
- `eventfull_timeline::active`: which of several timelines is active; a host asks and sets it (TL-316).
- `ViewState::set_own_place`: linked views keep their own window, cursor and transport; `link_windows` joins the windows (TL-316).
- `Timeline::lane_scroll`, `set_lane_scroll`, `id`, `set_id`, `kept` (TL-316).
- Every lane's head is one grid: icon, name, buttons, light and scale in the same places on each kind (TL-312).
- `eventfull_timeline::head`: the grid and the painter of a head; `Timeline::head_icon`; `sheet::facts_line` (TL-312).
- A gallery page shows every head kind in every state (TL-312).
- A lane folds to one line by its head's arrow or a drag of its edge, sliding (TL-313).
- A folded group's row shows its lanes in little; a click on an open group's row folds it (TL-313).
- `Layout::lanes_stay_open`, `folded_px`, `LaneDef::folded`, `ViewLaneDef::folded`, wire `w5.29` (TL-313).
- The heads step to names or icons only; a strip's head opens whole beside it (TL-314).
- `HeadStep` and the arrangement's `heads` and `head_px`, wire `w5.29` (TL-314).
- `Timeline::set_head_facts`: a host's words and their hover text on a head's facts line (TL-319).

### Changed

- Breaking: `ProjectFile::lost` returns an `Arc<EntriesLost>`; on a project open to read it follows the file (CORE-165).
- A lane's menu is one panel with every setting in sight; it fits a window 700 points high (TL-317).
- Breaking: `LaneAction` gains `group`, `control` and `picture`; a literal adds `..LaneAction::default()` (TL-317).
- A lane's menu lists a host's entries under Analyse; `LaneAction::menu` names a row or a list there (TL-317).
- The timeline's button groups are vhrd_egui's segmented control, the ruler styles are pictures (TL-310).
- The transport shows the playhead on a strip along the run, green while it plays (TL-310).
- Breaking: `arrange::run_place` returns a `RunPlace` in seconds and replaces `run_offset` (TL-310).
- vhrd_egui 0.79: an app on the timeline follows with its own `ve_theme` (TL-310).
- The spectrogram and the burst detector take a series of any numeric element, unsigned and 64-bit integers included (AX-36).
- Breaking: an XY path names a run for x, for y and for the heading (`XyRuns`), on one clock (TL-150).
- Breaking: the spectrogram and burst producers take `eventfull_follow`'s `SeriesInput` in place of type lists of their own (AX-36).
- The instance table describes its columns on hover: the times, a burst's fields, other fields through `Decoder::about` (AX-1).
- Breaking: spectrogram `Producer::track` is a `TrackId`, there from the start and empty until the first time step (AX-17).
- Breaking: `ChainReader::grid_cells` needs a `GridValue + Default` value type (CORE-206).
- Breaking: `ValueAxisState` and `LaneDef` gain fields for the range's mode and symmetry (TL-308).
- Breaking: `series::Lane` gains `zero`, theme `Colors` gains `zero_line`: the zero line has its own, stronger colour (TL-308).
- A click on a lane's head selects the lane, Shift and Ctrl select several, Escape lets them go (TL-18).
- A drag on a head moves the selected lanes in their group or into another; the others ease aside (TL-18).
- `Layout::order` keeps the lanes' order, wire `w5.26`; a `LayoutOwned` literal needs the new field (TL-18).
- A dB heat-map lane's menu shows all levels, or those from the quietest area's average up; view `w5.27` (TL-294).
- `Timeline::set_levels_default`: the levels a heat-map lane shows without a choice of its own (TL-294).
- A dB heat map shows every level by default, not 90 dB below its top (TL-294).
- Breaking: `HeatmapFloor::levels` replaces `span`; `LevelRange::of_stats` and `of_levels` take an `Option<LevelSpan>` (TL-294).
- Breaking: `DB_SPAN_MAX` and `LEVEL_SPAN_DEFAULT` are gone (TL-294).
- Breaking: `HeatmapLaneInput` gains `pixels_per_point` (TL-299).
- Not recording is marked only between the project's ends, in a finer hatch under the items (TL-311, TL-277).
- A lane's menu greys the settings its kind does not take, with the reason on hover (TL-298).
- A host's widgets on a head move under the lane's name, or go, before the name is cut (TL-215).
- With several timelines shown a key goes to the active one alone, marked by a line along its top (TL-316).
- Breaking: `Surface` gains `kept`; `heatmap::paint` and `series::paint_layer_over` take a `Kept` (TL-316).
- A lane's light turns a sector while the share done is not known (TL-312).
- Breaking: `LayoutOwned`, `LaneDef`, `ViewLaneDef` and arrangement literals need the new fields (TL-313, TL-314).
- Breaking: `heatmap::paint_axis` and `series::paint_value_axis` return the texts they cut; `paint_clock_head` takes the orientation (TL-312).
- Breaking: `LaneMotion::share` takes the lane's entry (TL-313).
- Breaking: the window's input has `words` (`TrackWords`) in place of `kinds` (TL-312).

### Removed

- Breaking: `heatmap::axis_room`, `series::value_axis_room`, `icons::paint_gear`, `Sizes::project_band_px` and `unsaved_band_px` (TL-312).

### Fixed

- A store open to read says which entries the file lacks, also after a later refresh (CORE-165).
- A project whose newest index was full opens to read again, and a cut keeps all its calls (CORE-165).
- `ProjectFile::lost` names missing entries (`EntriesLost::missing`); the state keeps what the slots have of them (CORE-165).
- A host's mark stays on narrow heads with time down and on heads of one line (TL-215).
- A head of one line shows the icon of its badge for hidden or missing layers, no longer nothing (TL-204).
- Two timelines of one store no longer redraw each other's lanes, menus and info windows (TL-316).
- A lane's name no longer runs into its buttons or its scale (TL-312).
- `SeriesInput` refuses a series whose samples are in a media file, with that reason (AX-36).
- A spectrogram of a live input keeps up with its newest sample, not its last sealed chunk (AX-17).
- Texts of a series lane's scale no longer overlap; one without room is left out (TL-308).
- The zero line shows in thin rows, with fixed-width numbers and at a range's bound (TL-308).
- The cursor's values keep to the lane's digits where a sample is no short decimal (TL-308).
- Draw as icons no longer makes a spectrogram's lane fail (TL-298).
- A burst's energy reads in FS²·s, not s, in the instance table and the histogram (AX-1, AX-2).
- A heat map's columns stay the same while the view follows a playing file (TL-299).
- A recording program no longer shows its own stream as another program holding the endpoint (AUD-10).
- A lane on another clock than the view's marks not recording between and around its runs (TL-277).
- Runs of one series track in one closed piece read their own samples, not a longer run's (CORE-204).
- A store kept open writes any number of runs: ended runs no longer fill the mux's 1024 held items (CORE-205).

## [0.127.0] - 2026-12-22

### Added

- A sound recording puts its channels on one track or a track each, and leaves channels out (AUD-13).
- A sound recording can begin tracks of its own instead of going on the earlier take's (AUD-13).
- Every lane's menu lists the hidden lanes and shows the one clicked (TRK-25).
- `eventfull_series_op`: a series track made from series, first one channel of several, any element type (AX-35).
- `InputError::Media`: a series whose samples are in a media file (AX-35).
- A drag from inside the selection moves it along time; one from a range's end moves that end (TL-295).
- `SampleStore::with_every_kind`: a lane of every kind in one store (TL-297).

### Changed

- A sound recording's blocks lane starts hidden (AUD-13).
- Breaking: `RecordingTracks::samples` lists each samples' track with its channels; `Recorder::tracks` returns a reference (AUD-13).
- A capture's levels are measured over 20 ms instead of 100 ms: its `live` stream brings 50 a second (AUD-8).
- Lane jumps step from the cursor to the next item, on every lane kind and clock (TL-297).
- Breaking: `event_neighbours` and `series_neighbours` take a `Step`; `heatmap::grid_neighbours` is now `jump::grid_neighbours` (TL-297).
- Breaking: `WindowInput` gains `outlines`, the selected shape's outlines on screen; empty without a shape (TL-295).

### Fixed

- A subscription hears the put of an unsaved run (`Change::Project`), so its lane shows while written (CORE-203).

## [0.126.0] - 2026-12-22

### Added

- `Store::take_unsaved` and `Store::adopt_unsaved` move finished unsaved runs to another open of the project (CORE-201).
- A series lane's menu sets its channels: auto, overlaid or a lane each (TL-292).
- A dB heat-map lane's menu sets its level span, 60 to 120 dB; view `w5.25` (TL-294).

### Changed

- `Store::close` takes `&self`: the file's lock goes though others still hold the store (CORE-201).
- A dB heat map spans 90 dB below its top by default, not 120 (TL-294).
- Breaking: `LevelRange::of_stats` and `of_levels` take a `LevelSpan`; `HeatmapFloor` gains `span` (TL-294).

### Fixed

- A recording's zoomed-out series lane draws to its newest sample: `ChainReader::fold_series_tail` summarises the unsummarised tail (TL-290).

## [0.125.0] - 2026-12-22

### Changed

- Breaking: `WindowInput` takes `fits`, the span Fit all and a double-click fit (TL-139).

### Fixed

- Fit all and a double-click fit where the data lies, not the frame's run around it (TL-139).
- A track's last origin or note is the one read back; wire `w4.14`, view `w5.24` (CORE-200, AX-30).

## [0.124.0] - 2026-12-21

### Added

- A run keeps where each track's items come from; the info window and head tooltip show it (CORE-200).
- Lanes mark the time before, between and after their track's runs as "not recording"; `Timeline::set_now` (TL-277).

## [0.123.0] - 2026-12-21

### Added

- `Endpoint::remote` (wire `w2.5`) says why it is not the PC's own card: a remote session, so far (AUD-12).
- The width menu lists Fit all first: the window glides to the whole run, `Frame::run` (TL-139).

### Changed

- Every jump of the window glides over `Motion::glide`: widths, fits, go-to, reveal, focus (TL-60).
- Breaking: `ViewState::fit_gliding` is removed; `fit` glides by `ViewState::set_glide_length` (TL-60).
- Breaking: `BarAsk::span` is now `BarAsk::width`, a `WidthPick` of Fit all or a width (TL-139).

### Fixed

- A heat map fills whole columns oldest first, never a band of low rows across the window (TL-231).

## [0.122.0] - 2026-12-21

### Added

- `State::reserved`, `Probe::left_out`, `Refusal::Held`, `Notice::Reserved` (wire `w2.4`); breaking for code building `StateOwned` or `ProbeOwned` (AUD-10).
- `eventfull_audio_alsa`: ALSA `hw:` capture on Linux with mmap, xruns as gaps, mixer gain and mute, the device reservation (AUD-10).
- `eventfull-audio-check --backend alsa`, the default on Linux; `probe` prints what is left out, `state` the reservation's holder (AUD-10).

### Changed

- `Refusal::ConsentDenied` and `Notice::ConsentDenied` also mean a device node's permissions (AUD-10).
- `NoBackend::here()` is `None` on Linux, which `eventfull_audio_alsa::AlsaInput` serves (AUD-9, AUD-10).

## [0.121.0] - 2026-12-21

### Added

- `ChainReader::work` counts what a reader's kept caches took, to show a refresh's cost (CORE-199).
- `Refreshed::grown` names the tracks that only grew, with the first item added (CORE-199).
- `HeatmapLane::range_blocks` counts the blocks a layout folded into the levels' range (CORE-199).

### Changed

- A refresh keeps a series track's timeline; new open frames replace the old ones on top (CORE-199).
- A refresh extends a paged track's chunk and summary lists instead of listing them again (CORE-199).
- A refresh lists a grid track's new blocks into its kept index; `GridIndex::stretches` gives an iterator (CORE-199).
- A heat-map lane folds a growing grid's range on from the chunks it folded before (CORE-199).
- A refresh extends a state track's put orders and clusters instead of making them again (CORE-199).

## [0.120.0] - 2026-12-21

### Added

- `RangeRule::Bounds`: a series lane's value axis stays at given bounds from before its first sample (TL-45).

## [0.119.0] - 2026-12-21

### Added

- `XyRead::read_on` reads a live XY path's new samples only, open frames included; `XyView::path_mut` grows it in place (TL-271).
- `XyPath::trace_on` and the XY view trace only the samples a path grew by (TL-271).
- `Store::refresh_held` follows a held run in place: chains read on, open frames taken (TL-271).

### Removed

- `XyPathBuilder`: build with `XyPath::new` and `XyPath::push`; `finish` is gone (TL-271).

## [0.118.0] - 2026-12-21

### Added

- `eventfull_audio_in` (wire `w2.3`): `NoBackend` lists no sound card and says why, as `Refusal::NoBackend` (AUD-9).
### Fixed

- A growing heat map draws each new time step as a whole column, not its low rows first (TL-231).
- A series lane follows its definition's range rule, and fits a growing track the same whenever it opened (TL-45).

## [0.117.0] - 2026-12-21

### Added

- `eventfull_histogram` settings keep whether the heat-map lane draws its lowest bin on top (AX-34).

## [0.116.0] - 2026-12-21

### Added

- `AudioInputApi`: `take`, the recording's number, length, stored size and marks, which the `Recorder` keeps (AUD-8).
- A heat-map lane's fixed axis can fall, its low end on top, set in the lane menu (TL-270).

### Fixed

- An event lane draws its groups with its own glyph and count scale, as its lane definition says (TL-30).
- `AudioInputApi` (wire `w2.2`): `take`, the recording's number, length, stored size and marks, which the `Recorder` keeps (AUD-8).

## [0.115.0] - 2026-12-20

### Added

- The filter producer `eventfull_filter`: an events track's items whose field passes, as a track of their own (AX-33).
- A filter's field path steps through enum variants: `frame.id.Standard` reads a CAN frame's standard ID (AX-33).
- The field histogram producer `eventfull_histogram`: items counted per bin of a field and per window, as a grid (AX-34).
- The heat-map lane draws a grid of counts on a linear range from none to the most (AX-34).
- `AudioInputApi`: `set_device_gain`, `set_mute` and `reprobe`, actuated on the card itself (AUD-8).
- `AudioInputApi`: levels, counters and the clock fit of a served stream, as reads and the `live` stream (AUD-8).
- `eventfull-audio-check live`, `gain` and `mute`: levels and clock each second; the card's gain and mute set (AUD-8).
- `AudioInputServer::follow` probes again on each change the system tells, after any open stream; `probed` says when (AUD-8).
- `eventfull-audio-check follow`: the changes the system tells and the probes taken after them (AUD-8).
- `EventsProducer::cause` sorts a producer's error into a `Cause`, so a host answers each refusal alike (AX-33).
- The filter and histogram settings take a label for the result's track, its lane's title (AX-33, AX-34).

### Changed

- The rate's filter and field reader move to `eventfull_field`; `SettingsError::Filter` replaces `Bounds` and `Path` (AX-23).
- Rate, filter and histogram run through one trait, `EventsProducer`; a caller imports it to call them (AX-33).
- `Field::new` takes the path, `Field::read` gives a `Reading`; `FilterOwned::passes_reading` judges it (AX-33).
- The rate's `Counter` counts per channel into a `CountSink`, which takes each run's first window start (AX-34).
- `ClockFit` moved from `eventfull_audio_record` to `eventfull_audio_in`, re-exported where it was (AUD-8).

## [0.114.0] - 2026-12-20

### Added

- A lane that appears grows in and one that goes shrinks out, over `Motion::lanes`, 0.25 s (TL-269).
- A recording's run gets a device-to-host clock map fitted to its block times, error bound included (AUD-6).
- `eventfull-audio-check record` and `run` print the run's map to the host clock (AUD-6).
- `eventfull_benchmarks spectrogram`: time per input sample at FFT 256, 1024 and 4096, both engines, 1 and 8 threads (AX-17).
- `Threads`, `ThreadSource`: a spectrogram's own thread pool kept across batches, or one the application shares (AX-19).
- `eventfull_audio_in`: `AudioInputApi`, an endpoint as a mountable API, with notices, hardware setup and `AudioInputServer` (AUD-7).
- Bits set below a sample's valid ones mark their block and count in `Event::Padding` (AUD-5).
- `AudioInputServer::tell`: what a recording told follows the endpoint's notices for every client (AUD-7).
- `Recording::span`: a take's span on the device's clock, missing frames counted (AUD-5).

### Changed

- **Breaking:** a series shares the project file unless it asks `SeriesChain::Own`; `Auto` and the rate default are gone (CORE-69).
- **Breaking:** `Producer::begin`, `begin_on` and `Stepper::new` take `Threads` (`Threads::new(n)`), not a thread count (AX-19).
- A spectrogram batch gives each thread 2^16 samples of FFT input, not 4 steps (AX-29).
- A spectrogram tile's summary leaf holds at least 256 cells: FFT 256 writes about twice as fast (AX-17).
- `Recorder::finish` and `record_run` return `Finished`: the run and its host map or why there is none (AUD-6).
- `ClockFit` and `ClockEstimate` moved to `eventfull_audio_record`; `eventfull_audio_check` re-exports `ClockEstimate` (AUD-6).
- **Breaking:** `eventfull_audio_in` wire `w2.0`: a reader refuses containers off 8–64 bits; valid `w1` bytes read the same (AUD-1).
- `eventfull_audio_in`: the `Db` alias is `Gain`, a gain in dB against unity, not a level (AUD-1).
- **Breaking:** `Endpoint::usb` is a `ww_usb_id::UsbDevice`: ids, serial, and the port WASAPI reads (AUD-1, AUD-2).
- `eventfull_audio_record`: a take's samples go into the project file, no stream file of their own (AUD-5).
- `eventfull_audio_record`: an integer sample is stored as its valid bits; 0.113 runs still read (AUD-5).

## [0.113.0] - 2026-12-20

### Added

- `eventfull_audio_record`: a capture stream recorded onto a store run as delivered, gaps marked, and read back (AUD-5).
- `eventfull-audio-check record --out FILE.wwt` records into a project's run; `run` reports on it again (AUD-3, AUD-5).
- `eventfull_audio_in`: `Source` and `BlockMark`, what a recording keeps; its types are now saved data (AUD-1).
- `Store::join_pieces` and `Store::join_into` join a folder of piece files into one project file (CORE-197).
- `eventfull_audio_in`: the audio input contract; formats as delivered, probes, device state, blocks, start offset, gaps, refusals (AUD-1).
- `eventfull_audio_wasapi`: WASAPI exclusive capture on Windows; format-by-format probes, device state, MMCSS capture thread (AUD-2).
- `eventfull-audio-check`: audio input endpoints, probes, state, and bit-exact WAV recordings with a report and clock fit (AUD-3).

### Changed

- A project file is no longer cut every 64 MiB: one piece, unless `ProjectOptions::cut` sets a size (CORE-142).
- A spill writes a memory store into one project file, not a folder of pieces (CORE-180).
- A saved unsaved run goes into the project file `<name>.files/<run id>.run.wwt` (CORE-188).

## [0.112.2] - 2026-12-19

### Fixed

- A spectrogram of silence so far reads a range below 0 dB, not -3277.8 dB: no pale block (TL-264).
- A growing spectrogram keeps the rows it drew at each batch: no staircase of empty tiles (TL-265).
- A finished spectrogram in an open project draws every row to its end: no top right notch (TL-266).
- A heat map reads on across new indexes of the same grid, its upper rows no longer left unread (TL-267).

## [0.112.1] - 2026-12-19

### Fixed

- The comment lane's empty hint, dropped when it moved to the lanes' shared head (TL-261).

## [0.112.0] - 2026-12-19

### Added

- `eventfull_locations`: storage locations over several drives, one marker each, online state, free space (LOC-1).
- Locations found at mount points, paths healed, a watch thread polling at a set interval (LOC-2).
- `LocationsFinder`: a project found by its id in every online location (LOC-3).
- `LocationState::capacity`: the size of a location's drive, read while it is online (LOC-1).
- `eventfull_locations_ui`: the locations widget; drives, free space, projects, moves with cancel, intents out (LOC-4).
- `ProjectMove`: a project moved between locations, crash-safe, verified by hash and id; `recover_moves` ends crashed moves (LOC-5).
- A right click on a track's lane body opens the lane's menu, as on its head (TL-257).
- A heat-map lane's menu picks its colour map: viridis, inferno, plasma, cividis, grey or the theme's (TL-258).
- `LayerReads`, `EventLayer::placed`, `TimelineTrack::place`, `Timeline::place`: a layer's reads placed on its track's clock (TL-263).
- `SampleStore::placed_events`, `placed_series` and `LayeredGrid::placed`: a layer on a file's clock (TL-263).

### Changed

- `heatmap::paint` takes the colour map beside the theme; `surface::Layer` has a `heat_map` field (TL-258).
- Spectrogram, bursts and rate read only a span of their input when given one; the record names it (AX-31).
- A span relation draws in its own colour; hovering the derived lane dims its source outside the span (TL-260).
- The selection's menu shows a host's entries in the submenus they name (TL-259).
- `SampleStore::derived` takes an optional span its run read of the sources (TL-260).
- `ViewState::set_wall_zero`: the ruler reads dates and times of day on clocks whose tick 0 has a known UTC (TL-262).
- `HeatmapLayer` gains `clock`: a layer on another clock lays out through its route; others pass `None` (TL-263).
- `RulerInput` takes `wall_zero`; callers building it add `wall_zero: None` or the view's (TL-262).
- A track's layers may count different clocks joined by a clock graph route; reads place each through it (CORE-196).
- `App` gains `move_file` and `move_head`; an app that builds an `App` sets both (LOC-5).
- Every lane's menu has Pinned, Hide lane and Reset size; view lanes have an i window (TL-261).
- A lane's menu taller than the window scrolls (TL-261).
- Commands `lanes.hide_view` and `lanes.show_view` hide and show a view lane by id (TL-202).
- `LaneView::actions` and `act`: a view's own entries in its lane's menu (TL-202).
- The comment lane's head, menu, i window, size, hide and pin are every lane's; one row by default (MRK-5).
- Breaking: `Timeline::toggle_info`, `info_open`, `info_button`, `gear`, `info_rect` take `LaneId`, a track's or a view's (TL-261).

### Removed

- Breaking: `LaneView::head`, `LaneContent::view_head` and `lane_view::paint_name`; the widget paints every head (TL-261).

### Fixed

- A grid track's runs count as its layers, their extent from their time steps, not as unreadable (TL-263).
- An events, grid or peeked layer on another clock draws at its place on the track's clock (TL-263).

## [0.111.0] - 2026-12-19

### Added

- `ViewState::fit_gliding`: the window glides to a fit, zooming on a log scale; `Motion::glide` sets its length (TL-60).
- A spectrogram of a sound shorter than one frame keeps its lane and notes why it is empty (AX-30).

### Changed

- A spectrogram's FFT takes up to 2^23 points; a batch of the largest runs fewer steps (AX-29).

### Fixed

- A heat-map lane laid out from another run of its track no longer draws the earlier run's cells (TL-252).
### Fixed

- A heat-map lane of a grid track with several layers draws every layer, each over its own ticks (TL-255).

## [0.110.0] - 2026-12-18

### Added

- Spectrogram, bursts and rate settings take `instance`: several results of one input, each a track of its own (AX-28).

### Fixed

- Unsaved runs' layers order by where they start, then by begin order, no longer by run id (CORE-188).
### Added

- `Timeline::scroll_lanes` scrolls the lanes by points, for a host's input such as a 3D mouse (TL-251).
- `SoundFile::details`: a sound file's container, codec, bits a sample and tags, from INFO, bext or Vorbis comments (TL-249).
- Breaking: `LaneNote` gains `line` and `groups`: a lane named in the host's words, extra info rows (TL-250).

### Changed

- A lane's info window has vhrd_egui's compact header instead of a large title (TL-143).

- `derived_dimensions`, `events_def` (bursts) and `series_def` (rate) take the result's instance (AX-28).
- Every proptest shares one fixed seed and no on-disk regressions file; `just explore` searches a random one (BUILD-12).
- A lane's source lines show only while the pointer rests on its head's i button (TL-240).
- Transport tooltips name every key bound to each action, read from the host's keymap: pause says Space or K (IX-11).
- A lane's edge drag and row menu cap its size at three times the view, not a fixed 800 (TL-135).

### Fixed

- A live run put over a range keeps the idle folds past it: a lane's rerun keeps the axis (TL-50).
- A cursor set in a linked view while playing seeks the player instead of snapping back (TL-104).

## [0.109.1] - 2026-12-18

### Added

- `Store::save_run` works in a memory store spilled to a folder: the run is saved beside it (CORE-188).

### Changed

- Breaking: the unsaved band only reports `UnsavedChosen::SaveAsked` or `DiscardAsked`; the host saves or discards (TL-238).

### Fixed

- A zoomed-out events lane cut inside a leaf block, a growing run's among them, draws only its layer's items (TL-133).
- A live spectrogram's heat map takes its range from its cells, not the default -120 to 0 dB (TL-223).
- A release tag builds as a git dependency: `just release-files` saves its API snapshots before the tag (CORE-135).
- `changed_slots` names the cut a redo of an undone cut makes again; slot writers keep it (CORE-179).

## [0.109.0] - 2026-12-18

### Added

- `BarParts`: the readout bar's fields, tools, chip and width button, drawn into a host's own bar (TL-233).
- `Timeline::set_own_bar` hides the window's readout bar; `bar_parts` and `ask_bar` serve a host's copy (TL-233).
- The readout bar's transport: play, pause, Stop, loop, speed menu and the playhead's place in the run (TL-237).
- `ViewState::stop` and command `transport.stop`: pause and go back where the last play began (TL-237).
- `Timeline::set_play_blocked` disables play with the host's reason; `set_transport_bar` hides the transport (TL-237).
- `Timeline::set_run_names`: a lane's source badge and opener name several runs the host names (TL-241).
- Hovering a lane's head draws lines to its sources and derived lanes; `Timeline::name_sources` adds relations (TL-240).
- `Store::spill` moves a memory store that drops its oldest pieces too; its dropped stretches stay evicted holes (CORE-191).
- A status light in each lane head: live, computing with its share, done, stale, unsaved, failed (TL-243).
- A derived run being written draws the stretch still to compute over its lane (TL-243).
- `eventfull_store::Timeline::progress`: how far a derived run being written has come through its inputs (TL-243).
- `Timeline::set_lane_status`: a host's state for a lane's light, such as a failed job (TL-243).
- The spectrogram producer moves its run's live edge on each `seal` (TL-243).
- `describe::derived_dimensions`: a result track's dimensions from its input's key and dimensions, not its label (AX-27).
- `Settings::precision`: spectrogram cells as f32 power or i16 levels in 0.01, 0.1 or 1 dB (AX-26).
- `Settings::overviews` keeps or drops a spectrogram's space overviews; `GridShape::unit` names a grid's unit (AX-26).
- `HeatmapLaneInput::floor`, a breaking field: the percentile of tile means the floor sits at, 5th by default (TL-223).

### Changed

- `Store::spill` of a spilled store renames its piece files on one file system instead of copying them (CORE-192).
- `WindowResponse::tools` is a `BarAsk`: the chip's menu is a flag, not the chip's response (TL-233).
### Fixed

- Lanes of one track kept apart take hues in attach order, not by random project ids (TL-236).
- A refresh names a grid track with new blocks changed, so a growing spectrogram redraws (CORE-178).
- A grid track's info says "grid of N frequency cells a time step" and counts time steps, not samples (TL-143).
- A reader made before a second spill reads on after the old folder is removed (CORE-192).
- The overview's head cell shows `Frame::title`, cut to fit; "eventfull" only for an empty title (TL-235).
- `WindowInput` has a `transport` field: callers building one pass `None` or a `TransportBar` (TL-237).
- A ruler across zero keeps its labels at fixed times as it slides, no half-step flip (TL-234).
- `Storage::Unsaved`: a run kept in memory, nothing in the project file, until saved or discarded (CORE-188).
- Unsaved runs' bounds, per run and in total, drop oldest pieces, counted per track, read as evicted holes (CORE-188).
- `Store::save_run` copies an unsaved run into a folder the project attaches; `discard_run` drops it (CORE-188).
- An unsaved run's lane shows a hatched band at its head, with Save and Discard on a click (TL-238).
- `TimelineResponse::unsaved` reports Save or Discard chosen; `Store::unsaved_tracks` lists unsaved runs' tracks (TL-238).

### Changed

- `Store::spill` of a spilled store renames its piece files on one file system instead of copying them (CORE-192).
- `WindowResponse::tools` is a `BarAsk`: the chip's menu is a flag, not the chip's response (TL-233).
- `Settings::stft` and `averaged` write 0.1 dB levels, `fft / 256` bin tiles, no overviews: a tenth the bytes (AX-26).
- The heat map's floor: a percentile of whole tiles' means, not the quietest node's mean (TL-223).
- `WindowInput` has a `transport` field: callers building one pass `None` or a `TransportBar` (TL-237).
- `RunOptions::storage`, `StoreOptions::unsaved_*` and `RunRefused::Unsaved`/`NotUnsaved` are new: struct literals add them (CORE-188).
- `TimelineResponse::unsaved` and `Sizes::unsaved_band_px` are new: struct literals add them (TL-238).
- A subscription hears an unsaved run discarded as `Change::Project`, its version unchanged (CORE-188).
### Fixed

- A right click opens the lane menu over its head's source badge too, not only beside it (TL-245).
- Spectrograms, bursts and rates of two inputs of one label are two tracks, no longer layers of one (AX-27).
- A refresh names a grid track with new blocks changed, so a growing spectrogram redraws (CORE-178).
- A grid track's info says "grid of N frequency cells a time step" and counts time steps, not samples (TL-143).
- A reader made before a second spill reads on after the old folder is removed (CORE-192).
- The overview's head cell shows `Frame::title`, cut to fit; "eventfull" only for an empty title (TL-235).
- A ruler across zero keeps its labels at fixed times as it slides, no half-step flip (TL-234).

## [0.108.0] - 2026-12-18

### Added

- `Timeline::set_project_colours`: a host's colour per project, banded at each lane's head and its source badge (TRK-22).
- `Call::Evicted`: stretches of a run's tracks a memory bound dropped, with the bound; core wire `w4.11` (CORE-184).
- A memory project records what its bound drops as `Evicted` entries; memory-only tracks keep theirs in the process (CORE-184).
- `HoleWhy::Evicted`: timeline reads give dropped stretches as holes their run still owns; `Store::evicted` lists them (CORE-184).
- `TimelineTrack::holes`: a track's holes known without reading a chunk, by state, eviction and gap (TL-230).
- `EventLane::holes` and `SeriesLane::holes` mark each hole kind; `holes::card` says why and since when (TL-230).
- The timeline draws each hole kind in its own look and shows its card on hover (TL-230).
- The sources opener shows a hidden layer instead of a lane's top layer, or its own lane (TRK-23).
- `EventReads::found_damaged`: the chunks a read found damaged, from the directory, reading nothing (TL-232).
- Events lanes read around a damaged chunk: its ticks are a damaged hole, later items still show (TL-232).
- `SampleStore::damaged`: an events track with one chunk damaged on disk (TL-232).
- `HeatmapBudget` and `HeatmapLane::pending`: a heat-map layout reads a budget of blocks per frame (TL-231).
- `eventfull_benchmarks heatmap-lane`: a 45 s spectrogram lane's first, pan and zoom frames (TL-231).

### Changed

- Breaking: `HeatmapLaneInput` has a `budget` field; heat maps keep read steps and preview coarser levels (TL-231).
- Heat-map rasters colour through a lookup table; a 45 s spectrogram pans in 13 ms, not 1.9 s (TL-231).

### Fixed

- A rerun grid's index lists its own chunks alone, not the earlier run's of the same track (CORE-185).
- A layer pinned to a run drew again: the layout and manual add no longer refuse it (TRK-23).
- Kept-apart lanes sorted by a project's random id, not its attach order: flaky on screen (TRK-21).

## [0.107.0] - 2026-12-17

### Added

- `eventfull_view::histogram`: bins on linear or log scales, CCDF, percentiles, a power-law fit by maximum likelihood (AX-2).
- `eventfull_datagen::Rng::power_law`: values drawn from a power law above a bound (AX-2).
- `TrackDecoder::numbers` and `number`: the numbers an item carries by path, fields and quantities included (AX-2).
- `eventfull_timeline::histogram::HistogramView`: counts or CCDF, linear or log axes, percentiles, a power-law fit, drag highlights (AX-2).
- `eventfull_samples::bursts::burst_items` and `SampleStore::with_bursts`: a store with a power-law `mic0.bursts` track (AX-2).
- The gallery's *Distribution of a field* page: a microphone's bursts, their numbers, durations or gaps, as a histogram (AX-2).
- `histogram::Plot`: a histogram's bars, ticks, percentile lines and fitted curve in points, and the bin under a point (AX-2).
- `histogram::TrackValues`: a field, duration or gap of an events track's items, read in bounded batches (AX-2).
- `Shared::highlight`: items of one track marked in every linked view, as a histogram's selected bins set them (AX-2).
- Event lanes outline the marks of items another view highlights, such as a histogram's selected bins (AX-2).
- The burst decoder lists a burst's numbers for a histogram, the same five its cells give the table (AX-2).

### Changed

- `Surface` has a `highlight` field: hosts building one set it, `None` where nothing is marked (AX-2).
- `eventfull_rate`: an events track's items counted per window, a series run of its own, filtered on a field (AX-23).
- `eventfull_follow::producer_crate!`: the calling crate as a run record's settings crate (AX-23).
- `eventfull_follow::record` takes a `TrackDefOwned`; `RecordError::Dimensions` replaces `InputError::Dimensions` (AX-23).
- `Described::bundles` holds each embedded API bundle's bytes by hash, not hashes only (AX-23).
- `eventfull_view::table`: an events track's rows, start, duration, gap and decoded fields, sorted by any column (AX-1).
- `Decoder::cells`, `Cells`: an item's fields as typed cells; bursts decode by default (AX-1).
- `eventfull_table::EventTableView`: the instance table on egui_tabular, linked to the timeline's selection, cursor, zoom and hover (AX-1).

## [0.106.0] - 2026-12-17

### Added

- `MemoryBound::keeping`, `WhenFull`: a memory store that keeps every piece, warned and then refusing data (CORE-180).
- `Store::spill`, `spilled_to`, `memory_held`: a memory store kept whole moves to a folder of pieces while written (CORE-180).
- `Refused::MemoryFull`: data refused by a memory store kept whole at its bound (CORE-180).
- `eventfull_store_ops::Op::Spill`: the model test spills the memory store to a folder and reads on (CORE-129).
- `Store::timeline_apart`, `Timeline::lane`, `Store::stack_in`: a track's layers kept apart by project, one part each (TRK-21).
- `Layout::apart`: attached projects kept apart get lanes of their own, each badged with its project (TRK-21).
- `LaneDef::project`, `OverlayDef::host_project`, `LayerRef::project`: one project's track drawn over another's lane (TRK-21).
- `AttachedPair`: a sample project attaching two passes of the same track (TRK-21).
- `ViewState::link_through`: a view links to a context on another clock; cursor, skim, range and window cross a clock map (API-7).
- `ViewState::off_map`, `OffMap`: shared times the view's map does not reach, shown off the view (API-7).

### Changed

- `MemoryBound` gains `when_full`; build it with `MemoryBound::dropping` or `keeping` (CORE-180).
- `MemoryHeld` gains `warned` and `full` (CORE-180).
- `RunWriter::memory_chain` returns a `Result`: a spilled run lists its folder (CORE-180).
- `TrackFacts` gains `project`; `Tracks::get` takes a `LaneTrack` or a `TrackId`, `Catalogue::set_apart` splits facts by project (TRK-21).
- `Source` gains `from`, the project a put names its run from (TRK-21).
- A put from an attached project may count another clock than other projects' layers of the track (TRK-21).
- Layout wire `w5.17`; a `w5.16` layout reads with every lane merged (TRK-21).
- Breaking: view lanes are keyed by `LaneTrack`: `Entry::Track`, `Under`, `Fold`, `Slot::track`, `LaneSources::read` (TRK-21).
- Breaking: `Timeline::hovered`, `selected`, `set_selected`, `info_open`, `lane_times` and `LaneView` name lanes by `LaneTrack` (TRK-21).
- `Timeline` lane methods take `impl Into<LaneTrack>`; a `TrackId` still names its merged lane (TRK-21).
- `LinkError` gains `ContextClock`, `MapClocks` and `Map`: a `match` on it needs the new variants (API-7).

## [0.105.1] - 2026-12-17

### Fixed

- `eventfull_core` builds without `std` again (thumbv7em, wasm32): `carry` is behind the `std` feature, `Burst` on every target (AX-21).

## [0.105.0] - 2026-12-17

### Added

- `Producer::begin_on`: a spectrogram run through a `Store`, shown as it grows; `catch_up_by` reads a bounded batch (AX-17).
- A host's lane menu entries sit in named submenus and show ticked where a choice holds (TL-226).
- `eventfull_follow`: a series track's sealed samples followed for a producer, with its input facts and run record (AX-21).
- `eventfull_bursts`: bursts of a series as events with peak, rise, energy and spectral centroid (AX-21).
- `eventfull_core::Burst`, the item of a bursts track; core wire w4.10, view w5.16 (AX-21).

## [0.104.0] - 2026-12-17

### Added

- `RunWriter::add_grid_track`, `GridWriter`: grid tracks with fixed axes written through the project's mux (CORE-174).
- `ChainReader::grid_index`, `grid_cells`, `grid_nodes`: grid tracks read by tile, overview level and tile summary (CORE-176).
- `eventfull_view::heatmap`: a grid track's heat-map lane layout, levels in dB, frequency ticks, pointer readout (TL-223).
- The timeline draws grid tracks as heat-map lanes, the axis in the head, a hover card (TL-223).
- `Colors::heat_map`, `eventfull_view::heatmap::ColourMap`: a heat map's colours per theme, RdPu on light, magma on dark (TL-225).
- `eventfull_samples::store::SampleStore::with_spectrogram`: the sample store with a chirp spectrogram grid track (TL-223).
- `eventfull_dsp`: FFT, windows and short-time power spectra, moved from Zyablik with the same bits (AX-16).
- `eventfull_spectrogram`: power spectra of a series as a grid track over frequency, live or after recording (AX-17).
- `eventfull_spectrogram::RustFftEngine`: spectra by rustfft with SIMD, picked by `Settings::engine`, another run (AX-19).

### Changed

- Breaking: `eventfull_spectrogram::Engine` is a trait; the former struct is `Stepper`; `Settings` gains `engine` (AX-19).
- Breaking: `TrackShape::Grid { axes, channels }` for grid tracks, which were not listed before; matches add an arm (TL-223).
- Breaking: `surface::Body::Heatmap`; a `SurfaceProvider` matching `Body` adds an arm, drawn by egui's painter (TL-223).
- `eventfull_symphonia`: WAV and FLAC read in pure Rust; `Reshape` reads any `SoundRead` at any rate and channels (TL-222).

## [0.103.0] - 2026-12-16

### Added

- Event and state lanes draw through a two-way clock map; the widget passes each lane its route (CORE-28).
- `TimelineTrack::items_through`: a track read by another clock's range, with each item's error bound (CORE-28).
- `MapSegment::map_line`: a tick by a segment's line, inside or past it (CORE-28).
- `eventfull_samples::hosts` and `SampleStore::with_hosts`: two hosts' runs mapped to one clock; a gallery page (CORE-28).
- `RunRecord::covers_parts` (core `w4.9`): a run covers separate ranges; the timeline takes the ticks between as gaps (CORE-172).

### Changed

- Breaking: `EventLaneInput` and `StateLaneInput` gain `map`; `EventLaneError::OneWay`, `Refused::MapFrom` are new (CORE-28).
- Breaking: `RunRecordOwned` gains `covers_parts`; struct literals add `covers_parts: Vec::new()`. New `RunRefused::CoversParts` (CORE-172).
- Run ids hash `RunRecordOwned::id_bytes`: appended fields at their defaults keep ids and backfill lookups of older files (CORE-173).

## [0.102.0] - 2026-12-14

### Added

- `SeriesLook::mean`: a host leaves the mean line out of a track's envelope, such as a sound's (TL-221).

### Fixed

- A live event lane keeps its groups and diamonds from frame to frame as its track grows (TL-218).
- A large group's card lists the items at the pointer and keeps up with a group that grows (TL-219).
- A pointer moving over a group no longer lays the lanes out again (TL-219).
- A series envelope stays one band where its finest summary nodes are wider than a point, not separate bars (TL-220).

## [0.101.0] - 2026-12-14

### Added

- `Store::attach`, `detach`, `refresh_references`: another project file shown and followed as it grows (CORE-168).
- `Measure`: per file, the byte end a copier of a growing project may copy (CORE-169).
- `Store::track_digest`, `RunReader::track_digest`: a track's content digest, proving two runs hold the same data (CORE-170).
- `Store::copy_runs`: a copy of a project with only the chosen closed runs' data, checked by digest (CORE-171).

### Changed

- `Reference` gains `extents` (core wire `w4.8`): a missing reference's holes end at its runs' spans (CORE-168).

### Fixed

- A project referenced again at a new path is read from there, not from the earlier file (CORE-168).

## [0.100.0] - 2026-12-13

### Fixed

- A plain WAV (no channel mask) resamples; the resampler no longer sees its layout as changed every frame (TL-217).
### Added

- A lane menu's sync lock goes to a host's clip writer as `ClipWrite::SyncLock` (TL-192).

## [0.99.0] - 2026-12-13

### Changed

- A usage error for a missing argument or subcommand lists the choices with their help texts.
- Updates to ww_tape 0.30.0; `Clock::now` gives a `Duration`.

## [0.98.0] - 2026-12-13

### Added

- `eventfull_time::FloatSecs`: f64 seconds as an exact_units quantity, for axis offsets and play clocks (BUILD-11).

### Changed

- **Breaking:** `ReadTimes::read_ns` and `parse_ns` are `read_time` and `parse_time`, a `Nanos<u64>` each (BUILD-11).
- **Breaking:** `store::system_wall_ns` is `system_wall`, answering a `Tick` (BUILD-11).
- **Breaking:** `eventfull_packets::synth::Stream::period` answers `Ticks` of the time base (BUILD-11).
- **Breaking:** `AxisAnchor::seconds` is `offset_of`; it and `tick_at` carry `FloatSecs` (BUILD-11).
- **Breaking:** `Window`, `ViewSettings` and `TimeAxis` take and answer `FloatSecs`; `_s` suffixes dropped, `Piece`/`Fold` fields `t0`, `t1` (BUILD-11).
- **Breaking:** `ViewState::pan_s`, `set_span_s`, `span_max_s` are `pan`, `set_span`, `span_max`, with `shows_span`, on `FloatSecs` (BUILD-11).
- **Breaking:** `PlayClock::now_s` is `now`; `ManualPlayClock::step`, `Sweep::new` and `ViewWidth::span` carry `FloatSecs` (BUILD-11).
- **Breaking:** `clock_time` and `duration` take `FloatSecs`; `Rung::nominal`, `Grid::between` answer it (BUILD-11).
- **Breaking:** `snap::SNAP_PERIODS_NS` is `SNAP_PERIODS` of `Duration`; `snap_to_period` takes a `Duration` (BUILD-11).
- **Breaking:** `LaneCost::layout_us` is `layout_time: Option<Micros<u64>>`; `LABEL_GAP_H` is `LABEL_GAP_HORIZONTAL` (BUILD-11).
- **Breaking:** `SPAN_MIN_S_DEFAULT`, `IDLE_MIN_S_DEFAULT` are `SPAN_MIN_DEFAULT`, `IDLE_MIN_DEFAULT`, `FloatSecs` each (BUILD-11).
- **Breaking:** `ItemsCard::point_s` is `point: Option<FloatSecs>` (BUILD-11).
- **Breaking:** `STALL_MAX_S` is `STALL_MAX: Duration` (BUILD-11).
- **Breaking:** player settings drop `_MS`/`_ms`: `SOUND_AHEAD`, `scrub_settle` and the rest are `Millis<u32>` (BUILD-11).
- **Breaking:** `DevicePace` fields are `start_latency`, `callback_samples`, `delay`, `misreport`, times as `FloatSecs` (BUILD-11).
- **Breaking:** `TOOLTIP_DELAY_S` is `TOOLTIP_DELAY` and `Motion::hover_grace_s` is `hover_grace`, a `Duration` each (BUILD-11).
- **Breaking:** selfperf `Settings` and limits drop `_us`/`_ms` (`flush_ms` is `flush_period`), as `Micros`/`Millis` (BUILD-11).
- **Breaking:** selfperf `Frame::layout`, `LaneCost::time`, `Hitch` `cpu`/`interval`/`lane_time` are `Nanos<u64>`; `ManualHost::advance`/`step` take `Ticks` (BUILD-11).
- **Breaking:** datagen periods take `Ticks`, `sparse` a `Duration`, CAN times `FloatSecs`; `Stretch::start` (BUILD-11).
- **Breaking:** datagen's `_S` constants (`FRAME4_SPAN`, `HEADING_PARTS`, `pose::LAP`...) are `FloatSecs` (BUILD-11).
- **Breaking:** samples' `_NS` constants are `Ticks`/`Tick`, `_S` ones `FloatSecs`; `Zoom` fields `start`/`span` (BUILD-11).
- **Breaking:** samples' `live_series_every`, `gapped_series` take `Ticks`; long runs a `FloatSecs`, `SampleError::Span` (BUILD-11).
- **Breaking:** `Gallery::ui` takes `Option<FrameSecs>`; `FrameReport::layout` and `slowest_lane` times are `Nanos<u64>` (BUILD-11).

## [0.97.0] - 2026-12-13

### Added

- `LaneView::strip`: a pinned view lane over which the plain wheel zooms time, as over the ruler (IX-26).

### Fixed

- The plain wheel over a pinned lane scrolls the lanes; only picture lanes and strips zoom (TRK-20).
- One zoom-key wheel turn no longer leaves the plain wheel zooming on Wayland until a touchpad scroll (IX-27).

### Changed

- **Breaking:** `WindowInput::strips` names the pinned slots over which the plain wheel zooms (IX-26).
- **Breaking:** `WheelTurn::read` and `take` read the wheel from raw events; `WheelTurn::last` and `own_axis` are gone (IX-27).

## [0.96.1] - 2026-12-13

### Fixed

- The fields fallback decodes and shows `ValueOwned::Char` and `EnumSet` (wire_weaver 50d98c8a) (TL-90).

## [0.96.0] - 2026-12-13

### Added

- Each project cut writes a dated `PieceCut` entry; core wire `w4.7`, view `w5.13` (CORE-167).
- `ProjectOptions::wall`: the entries' wall clock, the caller's through `WallClock::Source` and `WallSource` (CORE-167).
- `RunFile::open`: open a project, or create it when missing, and begin a run in it (CORE-121).
- `ProjectOptions::label`: the label a project created in a folder names its first piece with (CORE-164).

### Changed

- `PieceListed` dates a piece from its cut to the next piece's start, the newest to now (CORE-167).
- **Breaking:** `WallClock` is no longer `Copy`; `WallClock::now` takes `&self` (CORE-167).
- **Breaking:** `ProjectFile::trim` answers `Trimmed`; files it failed to delete are named, the next trim deletes them (CORE-164).
- Takes ww_tape 0.29.0: a failed piece delete no longer stops a project (WRITE-20).

### Fixed

- A refresh that drops a memory run's pieces no longer copies every chunk list it holds (CORE-97).
- A memory project's pieces carry the definitions once, without near copies: more data fits its bound (CORE-98).

## [0.95.0] - 2026-12-12

### Added

- A project kept in piece files: labelled cuts, a piece list, the oldest pieces trimmed on the caller's call (CORE-164).
- The project's state kept as keyed slots; an open applies only the entries after the newest (CORE-165).
- `Refused::StateNotHeld`: the pieces held carry no whole state to open from (CORE-165).
- `Prune::runs`: a trim drops closed runs wholly trimmed; core wire `w4.6`, view `w5.12` (CORE-164).

### Changed

- Undo, redo or revert before the project's newest slots is refused with `Missing::BeforeSnapshot` (CORE-165).
- **Breaking:** a `Prune` entry made by a caller is refused with `Refused::OwnApi`; use `ProjectFile::trim` (CORE-164).

## [0.94.0] - 2026-12-12

### Added

- Keyed state tracks in a run: `put_key`, `delete_key`, typed carry refusals, `keys_at` and `key_at` (CORE-163).

## [0.93.3] - 2026-12-12

### Fixed

- A hovered item lights only its own glyph; the veil no longer spares the items and rows beside it (TL-216).

## [0.93.2] - 2026-12-12

### Fixed

- A lane awaiting its track's data shows the host's head widgets too, such as a pass's light (TL-215).

## [0.93.1] - 2026-12-12

### Added

- `HostEvents`: a host's own items laid out as an event lane at every zoom, rows kept by key (TL-213).
- `LaneView::events` draws a view's host-items lane as a track's lane (TL-213).
- `LaneView::head_tip` adds a view's own lines to its head's card (TL-214).

## [0.93.0] - 2026-12-12

### Added

- Loop play of the selection: Ctrl+L or "Loop it" in its menu; hosts read `loop_span` (TL-212).
- `Player::set_loop`: the player loops a span, set from the view by `drive` (TL-212).
- `Timeline::show_with`: a host adds its own widgets to track heads, before the gear; names take the rest (TL-215).

### Fixed

- A raw unsized field shows its length and first bytes in hex; builds on wire_weaver's master (TL-90).
- A head's tooltip opens at the pointer, no longer under the head's bottom edge (TL-134).

## [0.92.1] - 2026-12-12

### Added

- A group name cut short in its head shows whole in a tooltip on hover (TL-211).

## [0.92.0] - 2026-12-12

### Added

- A layout group holds view lanes that fold with it: `GroupDef::views`, view wire w5.11 (TL-210).
- `Timeline::scroll_to_start` scrolls the lanes back to the first, for another set of lanes (TL-210).

## [0.91.0] - 2026-12-11

### Added

- `DecoderFactory` and `Decoders::register_per_run`: a decoder made per run from the run's reader (TL-90).
- `SampleStore::with_callsites`: two runs naming the same callsite ids apart, for per-run decoders (TL-90).

### Changed

- `LaneDecoder::new` and `packets::layout_layers_into` take a decoder per layer; a single `&TrackDecoder` still converts (TL-90).

## [0.90.1] - 2026-12-11

### Fixed

- A picture lane keeps its rung on a pan past the recording's end (TL-209).

## [0.90.0] - 2026-12-11

### Added

- Drawings may be a lasso (`Shape::Lasso`) and name a series lane's values (`Drawing::values`); core wire w4.5 (CORE-162).
- `shape::Shape`, `SelectTool` and `Selection::shaped`: a selection drawn as a rectangle, lasso or stroke (TL-207).
- `SeriesLane::values_at` and `across_of`: values and points across a series lane (TL-207).
- Timeline: shape tools on the readout bar, the selection's chip with a clear button, Escape clears (TL-207).
- Timeline: a right click on the selection opens its menu; hosts add entries by `set_selection_actions` (TL-207).
- `Timeline::select_shape` and `TimelineResponse::selection_action`: a host draws a shape, hears its entries (TL-207).
- Gallery pages: a rectangle over two lanes, a lasso and a free stroke, each selecting items (TL-207).

### Changed

- View wire w5.10: it carries core wire w4.5 (CORE-162).
- Breaking: `CommentWrite::Post` and `DraftOf::Thread` gain `drawings`: a comment on a shape keeps its outline (TL-207).
- Breaking: `WindowInput` gains `tool`; `WindowResponse` gains `drawn` and `tools` (TL-207).
- Escape clears the selection when the editor has nothing to cancel (TL-207).

## [0.89.0] - 2026-12-11

### Added

- Zoomed in, hover picks the one item under the pointer; groups and short items keep the beam (TL-206).
- `Layout::pick_min_px`, the pick length (6 pt), set in the view settings popover; view wire w5.9 (TL-206).
- `EventLane::pointed` and `Focus`: what the pointer points at in an event lane (TL-206).

### Changed

- `Surface::focus` is an `Option<Focus>`; hosts building a `Surface` pass `Focus::beam(&ordinals)` (TL-206).

## [0.88.0] - 2026-12-11

### Added

- A lane head's source badge: referenced, hidden and missing layers, and a list opening each project alone (TL-204).
- `TimelineResponse::opened`, `Timeline::set_project_names`, `eventfull_view::sources`, `SampleStore::with_references` (TL-204).

## [0.87.0] - 2026-12-11

### Added

- Run references: a project references another's runs, whole or one put at a time, read from its file (CORE-160).
- `Store::refer`, `relink_reference`, `dereference`, `put_from`, `source`, `references`, `referenced`, `stack` (CORE-160).
- `StoreOptions::references_max`, `missing_references` and `finder`: how referenced projects are found (CORE-160).
- `Store::self_contain` and `transfer`: referenced projects copied beside the file, checked by hash (CORE-160).

### Changed

- Core wire `w4.4`: `Reference`, `Dereference` and `Absorb` calls, `Put.from` (CORE-160).
- View wire `w5.8`: its saved types take core `w4.4` (CORE-160).
- An overlay opened without its base looks for it; refused as `ReferenceError::Missing` when not found (CORE-159).
- An overlay may put a base run and compact its own hidden runs (CORE-159).
- Breaking: `Layer` is `Clone`, not `Copy`, and has `source` and `hidden_by` (CORE-160).

### Removed

- Breaking: `Store::base`, `is_beneath`, `ProjectModel::over`, `Refused::Overlay`; use `source`, `data_in`, `references` (CORE-160).

## [0.86.1] - 2026-12-10

### Added

- An events track of no states draws as icons: one per item, close ones folded, room beside for text (TL-203).
- `IconLane::read_input_events`: an icon renderer may read another events track at each icon's tick (TL-203).

### Changed

- Breaking: `Icon` has `folded` and `room_px`, `IconStyle` has `beside`, `IconSource` has `Events` (TL-203).
- An edit track's lane menu has icons disabled: it draws its clips (TL-203).

## [0.86.0] - 2026-12-10

### Added

- View lanes: a host's `LaneView` over chosen tracks, with a track lane's head, size, input, card and selection (TL-202).
- Pinned lanes stand in their own area above or beside the scrolling lanes; the plain wheel zooms there (TRK-20).
- Gallery page View lanes: two views over the CAN tracks, one pinned (TL-202).

### Changed

- The comment lane is a view lane: it resizes, unpins and takes the view menu (MRK-5, TL-202).
- `Layout::views` keeps view lanes' settings by id, `ViewDef`, view wire `w5.7` (TL-202).
- Breaking: `arrange::Input.comments` became `view`, `Arrangement.comments` became `pinned`; `Hit::Comments*` removed; `Entry::View` added (TRK-20).
- Breaking: `LaneContent` gains `view_body` and `view_head`; `TimelineResponse` gains `view_resized` (TL-202).

## [0.85.0] - 2026-12-10

### Added

- An event lane draws overlapping items in rows, packed or one per decoder key, past a setting folded (TL-199).
- Gallery page and `event-rows` benchmark of overlapping items in rows (TL-199).

### Changed

- Breaking: `EventLaneInput` takes `rows`; `Mark` has `band` and `row`; decoders may give keys (TL-199).
- `LaneDef` saves `rows_max` and `rows_open`, view wire `w5.6` (TL-199).
- Hosts building `ItemsCard` set its new `point_s`, the time one screen point covers (TL-201).

### Fixed

- Layer chips on a low lane head no longer cover its gear and i buttons (TL-187).
- Times in cards and readouts read as clock times or durations, never as "3.6 ks" (TL-201).
- Over the ruler the plain wheel zooms time about the pointer and sideways scrolls it, under both presets (IX-26).
- Breaking: `InputMap` gains `strips`, the wheel's keys over time's strips; `WheelKeys::new` is no longer `const` (IX-26).

## [0.84.3] - 2026-12-10

### Added

- An overlay project rests on a read-only base and holds only its own runs (CORE-159).

## [0.84.2] - 2026-12-08

### Fixed

- A read from a keyframe whose preroll holds a stream's parameter change decodes each side on its own parameters (TL-121).

## [0.84.1] - 2026-12-08

### Added

- `RunReader::ends`: where a stopped run ends on each clock (TRK-2).
- `SampleStore::live_recording`: a run written as a recorder writes one (TRK-2).

### Fixed

- Nothing holds past a stopped run's end: readout, hover card, icons and states (TRK-2, TL-162, TL-186).

## [0.84.0] - 2026-12-08

### Fixed

- A scrolling follow also hides a slow series lane's dots while a zoom moves them fast (TL-197).
- Breaking: `hide_dots_under_pan` and `DOTS_PAN_SPACING_MAX` are `hide_moving_dots` and `DOTS_MOVE_SPACING_MAX` (TL-197).

## [0.83.1] - 2026-12-08

### Fixed

- A packet source's stream restated unchanged, or with only a new bit rate its decoder ignores, keeps its decoder (TL-121).

## [0.83.0] - 2026-12-08

### Added

- `FollowStyle` in the timeline's gear, saved in `Layout::follow`: Scroll, Page or Sweep (TL-197).
- Sweep: the data stands still, the write point wraps over the page before behind a gap (TL-197).
- `ViewState::sweep`, `Sweep` and `Arrangement::sweep`: a sweep's parts and the pointer through them (TL-197).
- `GpuPictures::moved`: the pictures just finished drawn again, moved (TL-197).

### Changed

- A scrolling follow hides a slow series lane's dots while a frame moves them most of their spacing (TL-197).
- The layout's `follow` sets the transport's `Follow` each frame: hosts set it there (TL-197).
- Breaking: `SurfaceProvider` gains `moved`, the frame's bodies drawn again moved; implementers add it (TL-197).
- A series lane's dashed zero line keeps its dashes in place in time while the view pans (TL-197).
- A cursor at the lanes' end draws its line inside them (TL-197).

## [0.82.4] - 2026-12-08

### Fixed

- The hover card shrinks to its content on another lane or other items (TL-182).

## [0.82.3] - 2026-12-08

### Added

- `just coverage`: line coverage of the nextest suite, lcov and a table per crate in `target/coverage/` (BUILD-10).

## [0.82.2] - 2026-12-08

### Fixed

- A ww_tape format 1 project is refused as `OtherFormat` by every open and read, not `NotAProject` (CORE-158).

## [0.82.1] - 2026-12-08

### Fixed

- The XY page snapshot no longer differs under load: the gallery drops measured milliseconds (`Gallery::without_timings`, TL-150).

## [0.82.0] - 2026-12-08

### Changed

- **Breaking:** ww_tape 0.28.0: runs of ww_tape format version 1 are refused as `OtherFormat`, not read empty.

## [0.81.0] - 2026-12-08

### Changed

- Takes vhrd_egui 0.53.2; `GpuLanes::new` passes the egui context to `ve_gpu::install` (BAS-13).

## [0.80.0] - 2026-12-08

### Added

- `series-open` runs cold too; new `events-open` benchmark, warm and cold, at 1 Mi chunks (TL-98).
- `Held::stamp` and `Held::dropped`: whether a reader's list only grew and dropped since (TL-98).
- `ChainReader::state_records`: a state track's puts, read on demand, in chain order (TL-194).
- `state-at` benchmark: open, `state_at`, the item list, a lane's first look and a range, over 1 M puts (TL-194).

### Changed

- **Breaking:** takes ww_tape 0.27.0: `piece_info` gives a `PieceInfo` without `head` fields; use `head_read` (TL-98).
- A cold chain open makes 5 fewer reads a piece with ww_tape 0.27.0 (TL-98).
- An open reads each definition once per chain; later pieces' copies of known definitions are not read (TL-98).
- Damage in a piece's copy of definitions read before shows in `verify_pieces`, not in the open's damage (TL-98).
- A series timeline takes each closed piece's stretches whole, reading no index entry or chunk head (TL-98).
- A damaged head in a closed piece shows at samples, strict summaries or verify, not in timeline damage (TL-98).
- A series track's chunk directory and verdict counts are built per index page, not from the whole list (TL-98).
- Series samples of a range read only the index pages of its chunks; `chunks_visited` counts those chunks (TL-98).
- A refresh keeps series lists paged: new and finished pieces are paged, dropped pieces' pages go (TL-98).
- A refresh's series directory build reads only new pages; full pages of held chunks are kept too (TL-98).
- **Breaking:** takes ww_tape 0.23.0: final indexes list each track by kind and level; older readers refuse them (TL-98).
- Takes ww_tape 0.24.0: index page rows state their chunks' facts; 0.23.0 final indexes are scanned (TL-98).
- Series summary blocks are listed per level from that level's own index pages, not by the directory build (TL-98).
- An events track's chunks are paged: a prefix open reads index page rows, not its entries (TL-98).
- A series chunk directory takes its counts from index page rows: a fresh reader's summaries read no chunk page (TL-98).
- Item tree reads take summary blocks by item range; `event_tree_levels` reads no index page (TL-98).
- An events track's reads search its chunk directory per index page group, not the whole list (TL-98).
- Warm event reads keep each opened index page group and look chunks up without a lock (TL-98).
- Warm event counts and segments are back to their speed before paged chunk directories (TL-98).
- Relation lookups by item, range relation value or time read only the index pages that may hold the answer (TL-98).
- `state_at` searches a state track's items by start, kept per reader, instead of building every item (TL-98).
- Zoomed-out events segments take counts and held ordinals from index page rows, opening no page group (TL-98).
- `alloc-survey` and `dhat-top` benchmarks: allocations per store, view and ww_tape path, sites ranked with callers (BUILD-9).
- A prefix open lists state puts by their index entries and reads no block of puts (TL-194).
- `state_at` reads only the block of the put in force, decoded blocks kept up to 4 MiB (TL-194).
- **Breaking:** `state_at` returns `Result`; `records` holds no state puts, read them with `state_records` (TL-194).
- A bad block of puts shows in `damage` when a read meets it, not at open (TL-194).
- A state lane's reads and `items` of a range read only the blocks of the puts they show (TL-194).
- ww_tape 0.25.0: each state track's puts in lists of their own, page rows with tick ranges (TL-194).
- An open reads no page of state puts; a state lane reads its track's pages on first look (TL-194).
- `state_at` reads only the pages of puts whose ticks reach it, kept up to 1 MiB (TL-194).
- **Breaking:** `StateAt.item` is a `StateValue` without ordinal; a lane's is `event_reads` `lower_bound(start + 1) - 1` (TL-194).
- **Breaking:** takes ww_tape 0.26.1: state page rows count puts not a copy; older final indexes are refused (TL-194).
- A state lane numbers its items from page rows' put counts: its first look reads no page of puts (TL-194).

### Fixed

- Takes ww_tape 0.27.1: the series timeline from stretches matches the heads on overlapping chunks (TL-98).

## [0.79.1] - 2026-12-07

### Fixed

- A sink at a rate shows a frame at slots past its end until the next frame starts (TL-105).
- The frame view shows the latest-starting of two stand-ins for one frame, in either direction of play (TL-104).
### Changed

- **Breaking:** takes ww_tape 0.22.1: paged final indexes; 0.21.0 files read from checkpoints or a scan (TL-98).
- A series track's chunks are paged: an open reads index page rows, not entries; a bounded cache holds pages (TL-98).
- **Breaking:** `chunks`, `dropped`, `track_bytes`, `bytes`, `summary_block_bytes` and `directory_kept` return `Result` (TL-98).
- **Breaking:** `set_open_series` and `series_blocks_in` return `Result`; `damage` returns a `Vec` (TL-98).

### Added

- `StoreOptions::index_pages_bytes_max`, `set_index_pages_bytes_max`, `index_pages_bytes`, `INDEX_PAGES_BYTES_DEFAULT`: the page cache's budget (TL-98).
- `first_chunk`, `last_chunk` and `chunks_in` read a series track's chunks by item range (TL-98).

## [0.79.0] - 2026-12-06

### Added

- `Timeline::set_clip_writer` sends clip edits to a host's `ClipWriter`; `Timeline::command` runs an edit command (TL-192).

## [0.78.0] - 2026-12-06

### Added

- `VideoReader::set_frames` and `FrameSet::Grid`: only the frames on a rate's grid, reference frames alone decoded (TL-189).

## [0.77.0] - 2026-12-06

### Changed

- **Breaking:** `CpalOut::open` and `open_default` take `OutputSettings`: a 256-frame period by default, not the device's (TL-191).
- **Breaking:** `AudioOut` has `latency`; play starts the sound that far ahead of the playhead (TL-190).

### Fixed

- Play after a pause moves the playhead from the press and joins the sound without standing or stepping (TL-190).

## [0.76.0] - 2026-12-06

### Added

- The widget folds stretches where no track has data, such as the gaps between runs; never a live edge (TL-50).
- A click on a fold opens it; a skip pill in true time moves the view past its stretch (TL-50).
- The settings popover switches folded and true time, sets the shortest stretch that folds, folds again (TL-50).
- `ViewSettings::idle_min_s`, `ViewState::set_quiet`, `folding`, `open_fold`, `fold_all`, `axis`, `pan_s` (TL-50).
- `WindowResponse::picks` and `ruler::picks`: where a ruler click opens a fold or skips (TL-50).
- `Spans::between`, `TimeAxis::seconds_through`, `fold_at`; `FoldMark::span` (TL-50).
- `SampleStore::live_put`: a live run put from a tick on, as a recorder does (TL-50).

### Changed

- Pan, zoom, cursor and scrub over folds move at the scale of the time drawn (TL-50).
- **Breaking:** `TimeAxis` compares without its scratch room; `FoldMark` has a `span` field (TL-50).

## [0.75.0] - 2026-12-06

### Added

- Lanes draw as icons and data: an icon row over the series or states, one axis, cursor and hover (TL-186).
- The lane menu sets a paired lane's icon row and data row sizes (TL-186).
- `Timeline::icon_row`: a paired lane's icon row as last laid out (TL-186).
- A gear on each lane head opens the lane's menu on a click, beside the right click (TL-187).
- A faint hover line at the pointer's time across the lanes; `Colors::hover_line`, `Sizes::hover_line_px` (TL-188).

### Changed

- **Breaking:** `LaneForm::IconsAndData` and `LaneDef::icons_px` are new; view wire w5.3 (TL-186).
- **Breaking:** `arrange::WheelAction` is a struct of `time` and `across`; `arrange::wheel` returns it, not an `Option` (IX-25).

### Fixed

- A diagonal touchpad scroll pans time and scrolls the lanes together, not only the larger way (IX-25).
- A series verify counts a chunk its own timeline finds bad as checked, as before TL-98 (CORE-79).

### Removed

- **Breaking:** the new-segment fade: `Surface::fresh`, `Fresh`, `fresh_alpha`, `Timeline::fresh` (TL-179).
- **Breaking:** `Motion::new_segment_fade_s` and `new_segment_from`; a live step's segment draws whole at once (TL-179).

## [0.74.0] - 2026-12-06

### Fixed

- Playing at follow's place, ruler offsets count from the playhead, so the offset comb holds still (TL-185).
### Added

- A clip's edge drags to trim it within its sources; Alt trims one half of a linked pair (TL-166).
- `Editor::trim`, `begin_trim`, `clips::trim_clip`, `source_reach`, `Edge`, `Trim`, `Gesture::Trim` (TL-166).
- Copy, cut, paste at the playhead and duplicate of user items (Ctrl+C, X, V, D): `Editor::copy`, `Clipboard` (TL-167).
- An Alt-drag of a user item moves a copy and leaves it: `Gesture::copying` (TL-167).
- Drags snap to the playhead too, and to every anchor of a clip (IX-6).

### Changed

- **Breaking:** `Gesture::finish` returns a `Result`; `Gesture::Move` has a `copy` field (TL-166, TL-167).
- **Breaking:** `EditCommand::Copy`, `Cut`, `Paste`, `Duplicate`, `IntentError::PastSource`, `NothingCopied` (TL-166, TL-167).

## [0.73.0] - 2026-12-06

### Added

- `Call::EditItems`: user items put and deleted in one entry, all or none; core wire w4.2 (TL-164, TL-165).
- `Editor::edit_items`, `EditIntent::Items`, `ItemChange`: several items changed in one entry by a host (TL-164, TL-165).
- The blade (B) cuts a clip at a click; Ctrl+B splits clips at the playhead: `Editor::blade`, `split_at` (TL-164).
- Ripple delete (Shift+Delete) closes a clip's gap across sync-locked tracks: `Editor::ripple_delete` (TL-165).
- A lane's sync lock: `LaneDef::sync_off`, `lanes.sync_lock`, a lane menu entry; view wire w5.2 (TL-165).

### Changed

- **Breaking:** `Call::EditItems`, `UserRefusal::UnknownEdit`, `Limit::EditItems`: new variants to match (TL-164, TL-165).
- **Breaking:** `EditCommand::RippleDelete`, `Split`, `Blade`, `EditIntent::Items`, `IntentError::TooMany`, `Clocks` (TL-164, TL-165).

## [0.72.0] - 2026-12-06

### Added

- `SeriesChain::Memory`: a series track kept in memory only, read as any track, under one bound (CORE-157).
- A memory-only track seals a chunk every 64 KiB of values: the bound counts it as it grows (CORE-157).
- `Clip`: a user item playing ranges of source tracks over its anchors on edit tracks; core wire w4.1 (TL-163).
- The store refuses a malformed clip: `UserRefusal::BadClip`, limits on sources, effects and name (TL-163).
- `Editor::place_clip`, `move_clip` and `delete`: linked clips placed, moved and removed in one entry each (TL-163).
- Edit tracks draw each clip's pictures or waveform under its frame; `Timeline::set_waveform`, `clip_bodies` (TL-163).
- `SampleStore::with_clips` and the gallery page Clips (TL-163).

### Changed

- **Breaking:** `RunReader` gains `memory`, the run's memory-only tracks (CORE-157).
- **Breaking:** `EditIntent::PlaceClip`, `MoveClip`, `IntentError::Overlap`, `UserPayload::Clip`: new variants to match (TL-163).

## [0.71.0] - 2026-12-06

### Added

- **Breaking:** `ChunkRef` gains `grid_start`, the grid start mark of its index entry (TL-98).

### Changed

- A series timeline reads a chunk head per grid, not per chunk: other chunks go on by their entries (TL-98).
- A damaged head inside a grid shows at samples, strict summaries or verify, not in timeline damage (TL-98).
- ww_tape gains `GridFollow`, the rule series timelines follow grids by (TL-98).

## [0.70.0] - 2026-12-06

### Added

- The timeline draws a series on a mapped clock through the store's route, in the view's group (TL-23).
- `SampleStore::with_media_clock`: a camera's frames and sound level on a media clock mapped to the host's (TL-23).
- `Timeline::set_frames` shows a track's lane as a host's frames, through the route to the view's clock (TL-38).
- `GpuLanes` draws picture lanes' pictures; `eventfull_timeline::pictures` paints their marks (TL-38).

### Changed

- **Breaking:** `LaneError::Route` says why a lane has no map to the view's clock (TL-23).
- **Breaking:** `Body::Pictures` is a new lane body for surface providers; `LaneError::Frames` a picture lane's failure (TL-38).
- `SeriesLane::pan_anchor` and `Frame::on_pixels`: a series lane's picture placed on whole pixels from the pan anchor (TL-184).

### Fixed

- A pan by a part of a point, as live follow makes, refolded a series lane's columns (TL-184).

## [0.69.0] - 2026-12-06

### Added

- The wheel's keys bound by hand: `WheelKeys::new`, `with`, `swapped`, `WheelGesture` (IX-11).
- `WIDGET_KEYS` and `InputMap::keys`: the widgets' own keys rebound by the host, conflicts refused per context (IX-11).

### Changed

- **Breaking:** `InputMap { wheel: WheelKeys, keys }` replaces `InputMap { wheel: WheelPreset }`; `InputMap::preset` builds one (IX-11).
- **Breaking:** `WheelKeys`' fields are private, `input_map` returns an `Arc`, `VALUE_SCALE_KEY` is a widget key id (IX-11).

## [0.68.0] - 2026-12-06

### Added

- `Motion::hover_grace_s`: how long the card under the pointer stays up over nothing, 150 ms by default (TL-182).
- `Timeline::hover_popup` gives where the card under the pointer is on screen (TL-182).

### Changed

- The card under the pointer stays up across neighbouring lanes and items, its content changing in place (TL-182).
- **Breaking:** `Motion` gains `hover_grace_s`; a `Motion` built field by field adds it (TL-182).

### Fixed

- The held sample's ring draws only where the series lane draws sample dots, not over dense lines or envelopes (TRK-2).

## [0.67.0] - 2026-12-06

### Added

- `MapFit` fits a clock map to pairs of ticks seen on both clocks, within an error bound (CORE-28).
- A picture lane draws frames on their media clock through a clock map to the view's clock (TL-38).

### Changed

- **Breaking:** `PictureLaneInput` takes a `map`; `None` keeps the frames on the view's clock (TL-38).
- **Breaking:** `FramesError::Map` refuses a map that does not run from the frames' clock to the view's (TL-38).
- **Breaking:** `eventfull_packets::synth::Stream` takes a frame rate and a time base; `Stream::at_fps` makes the old shape (TL-38).

## [0.66.0] - 2026-12-06
### Added

- The segments to a live series lane's new samples fade in on wall time, never hidden (TL-179).
- `Surface::fresh`, `Fresh`, `Theme::motion` and `Timeline::fresh` carry the fade (TL-179).
- `TimelineOptions::around_layout` brackets each layout, for a test's or a benchmark's counters (TL-181).
- `events::build_bins` and `packets::build_bins` build a lane's bins alone, on any thread (TL-181).
- The widget builds the bins of lanes new to a list on rayon's pool, inside the frame (TL-181).

### Changed

- The widget lays its list out in the frame that draws it: no worker thread (TL-181).
- **Breaking:** `Timeline::new` and `with_options` return the timeline, not a `Result` (TL-181).
- `Timeline::settled` says the last frame kept its list (TL-181).

### Removed

- **Breaking:** `Timeline::settle` and `wait`, `TimelineError`, `TimelineOptions::worker_start` (TL-181).
- **Breaking:** `AlongMap`, `Surface::along`, `Frame::along`; text painters take rect and orientation again (TL-175).

### Fixed

- A state band ends with its run's stretch: nothing draws in a gap between two runs (TL-180).

## [0.65.1] - 2026-12-06

### Added

- A host puts its own commands at the top of a lane's menu; the response reports the one chosen (TL-176).

## [0.65.0] - 2026-12-06

### Added

- A live series lane's newest segment fades in over the theme's `Motion::new_segment_fade_s`, 30 ms (TL-179).
- Bool series keep ww_tape bit summaries; zoomed-out digital lanes draw from them, not raw samples (TL-155).
- `BitStats` and `BitState` are re-exported; `SeriesReads::visit_grouped` and `GROUP_SHIFT_MAX` are public (TL-155).
- `TimelineOptions::series_budget` sets what a series lane reads per point: nodes and raw bytes (TL-172).
### Added

- `eventfull_player` plays sound without video: `PlayerInput::<NoVideo, _>` with a host's `SoundRead` (TL-177).
- `ExtentSource` gives a player its extent; a live one grows, and play waits at its edge (TL-177).
- `eventfull_audio_out`'s README says what a host adds for `alsa-sys`: its spl allow line, ALSA's headers (TL-106).

### Changed

- **Breaking:** text painters take a `Frame`; `Surface::along` and `Frame::along` map a body's along (TL-175).
- **Breaking:** `Surface::fresh` and `Theme::motion` are new fields (TL-179).
- **Breaking:** takes ww_tape 0.21.0; `NodeView` and `SeriesNode` gain `bits` (TL-155).
- **Breaking:** core wire `w4.0`, view wire `w5.0` for ww_tape's w2 line; older files and layouts are refused (CORE-155).
- **Breaking:** `SeriesLaneInput::budget` is new; `NODES_PER_PX_MAX` and `RAW_SAMPLES_PER_PX_MAX` are removed (TL-172).
- The raw read bound is 512 bytes a point, not 64 samples: narrow samples read more (TL-172).
- A tape of a newer ww_tape wire line than w2 is refused as `Refused::WireLine`, naming the line (CORE-155).
- A file of a newer wire line says so and asks for a newer eventfull (CORE-155).
- A quantity field too small for its resolution reads "≈0 mm"; only a zero reads "0 mm" (TL-173).
- **Breaking:** `eventfull_player`'s feature `fake` is now `fakes`; dev-dependencies rename it (TL-104).
- **Breaking:** `PlayerInput` takes `video: Option<VideoInput>` and `extent`; `Player::frames` and `index` return `Option` (TL-177).

### Removed

- **Breaking:** the dashed hold past a line's last sample: `SeriesLane::holds`, `Hold`, `SeriesLaneInput::covered`, theme `hold` (TL-174).

### Fixed

- Lanes laid out for an older window draw on the ruler's ticks after a pan or zoom (TL-175).

## [0.64.0] - 2026-12-05

### Added

- One-way clock maps, `ClockMap::pieces` over a target span, `Mapped::order` within error bounds (time wire w1.1, CORE-28).
- `MapItem` and the map track identity: an estimated clock map as a result track (core wire w3.2, CORE-28).
- `RunWriter::add_map_track` writes an estimated clock map as a map track (CORE-28).
- `Store::clock_graph`: one current map per clock pair, a forest; routes and conversions report maps used (CORE-28).

### Changed

- **Breaking:** `PutMapSegment::one_way` (core wire w3.2): callers building it add `one_way: false` (CORE-28).
- **Breaking:** `SeriesLaneInput::map` draws a series lane through a clock map, a replay twice; hosts add `map: None` (CORE-28).
- `Tracks::has_path` follows the clock graph: map tracks and manual segments join clocks (CORE-28).
- **Breaking:** `Store::call` refuses a manual map segment closing a loop of maps: new `Refused::MapLoop` (CORE-28).
### Fixed

- Quantity fields show no digits finer than their resolution: float noise reads "0 mm" (TL-173).

## [0.63.0] - 2026-12-05

### Added

- `show_frame_view`: the wheel zooms the picture about the pointer, a drag pans, a double-click fits (TL-168).
- `view.viewer_fullscreen` shows the viewer fullscreen and back; the host binds its key (IX-24).
- `set_input_map` picks the wheel preset for every view: eventfull's or DaVinci Resolve's (IX-23).
- Gallery: a "Wheel" switch; the Video and Media viewers zoom, F shows them fullscreen (TL-168).
- A lane palette of twelve hues and three fault hues, checked for contrast and colour vision (TL-161).
- `TrackHints::colour` (core wire w3.1): a producer hints a family and key; `ColourHint::with_hue` an entry (TL-161).
- Gallery page "Lane palette": every entry of both themes with its contrast, and the axes (TL-161).
- A series lane covered to the live edge draws each channel's last value dashed up to it (TRK-2).
- `SeriesLaneInput::covered`, `SeriesLane::holds`, `Colors::hold` and `SampleStore::live_series_every` (TRK-2).
- Every lane takes a hue by its key or name; lanes and channels of a group never share one (TL-161).
- State lanes colour states by value's hue; packet lanes take their colour as accent (TL-161).
- Channels or lanes named as axes, x/y/z and the like, take red, green, blue (TL-170).
- A lane's info sheet shows the track's and its run's bytes in memory and on disk, live (TL-169).
- Track bytes count summary blocks and a stream file whole; the run's total on disk is its files whole (TL-169).

### Changed

- **Breaking:** `Layer::colour`, `Colors::palette`, `ArgKind::LaneColour`, `CommandArg::LaneColour` are new (TL-161).
- **Breaking:** `TrackInfo::channels` and `SeriesLane::axes` are new; `layer_colour` takes the channels' axes (TL-170).
- **Breaking:** `Command` has `ViewerFullscreen`; exhaustive matches must handle it (IX-24).
- An input map sets egui's zoom key for the whole context, the host's other widgets too (IX-23).
- XY views take the whole wheel for zoom, and the fast key zooms five times as far (IX-23).
- **Breaking:** `RunFigures::size_bytes` is replaced by `bytes` and `run_bytes`, `TrackBytes` each (TL-169).
- **Breaking:** `SeriesLaneInput` has a `covered` field; callers building it by fields add `covered: None` (TRK-2).
- A held sample's "ago" shows only once its next sample is due, not within the track's period (TRK-2).
- **Breaking:** `LaneDigits` holds exact_units' `Format`; `of_lane_at` replaces `FixedWidth` and `fixed_text` (TL-45, TL-157).
- **Breaking:** `DisplayUnit` is not `Eq` or `Hash`; exact_units reads it and chooses its prefix (TL-45).
- Lane values, ticks, ranges and fields are written by exact_units' formatter: "NaN m/s", "inf" (TL-45).
- Units without prefixes take a power of ten past 0.001 to 999999: "45.6e−9 °", not "0.00000 °" (TL-45).
- Standard gravity is exact_units' `StandardGravity` ("g_n"), taking no prefix (TL-160).

- **Breaking:** the saved layout is on view wire w4.0; layouts of 0.62.0 do not read (TL-161).

### Fixed

- A prefix takes its unit's power: 61.3e-6 m³ reads "61.3 cm³", not "61.3 µm³" (TL-45).
- The wheel and pointer over a lane's info window no longer reach the lanes under it (TL-143).
- The explain of a run being written no longer deadlocks once the cache keeps one of its chunks (CORE-94).

## [0.62.0] - 2026-12-05

### Added

- `eventfull_core::type_ref_owned`; type refs to eventfull_core's types state its wire version (CORE-154).
- The fields fallback writes quantity fields with their unit and prefix in the lane's digits (TL-160).
- `SeriesLook::kind`: "g" takes prefixes as a mass, none as an acceleration (TL-160).
- Lane colour families in the theme: six families of four shades, checked for contrast and colour vision (TL-161).
- `TrackHints::colour` (core wire w3.1): a producer hints a family and channel key, `ColourHint::named` (TL-161).
- `LaneDef::colour` (view wire w3.1), the lane menu and `lanes.set_colour` set a lane's colour (TL-161, IX-12).
- Gallery page "Lane colour families": every shade of both themes with its contrast (TL-161).
- `SeriesTrack::hold_to` holds a track's samples, range and marks to an edge; `LiveSample::cover_to` (TRK-2).
- A multi-series lane in a custom colour steps each further channel's lightness, so channels stay apart (TL-161).
- `ColourHint::with_shade` names a shade; lanes of one family in a group never share a shade (TL-161).
- State lanes colour states with their family's shades by value; packet lanes take their colour as accent (TL-161).
- Icon lanes: a series or state track drawn as icons sampled at regular, pan-stable times (TL-162).
- `IconRenderer` paints a track's value; `Decoders::register_icons` registers one by track label or item type (TL-162).
- Default icons: angle needle, point or pose in a box, flag dots, state swatch, gauge or bars (TL-162).
- `Timeline::set_expected_lanes`: lanes of tracks not in the store yet show empty, saying "no data yet" (TL-171).
- `LaneDef::form` (view wire w3.1), the lane menu's "Draw as" and `lanes.form` switch a lane to icons (TL-162).
- Gallery page "Icons along a lane": each default renderer, the cursor's icon highlighted (TL-162).
- Icon renderers read other tracks at each icon's tick; `PointIcon::pose_of` draws a pose from two tracks (TL-162).
- A pose's icon box spans its x and y channels, not its heading; `SeriesTrack::value_range` gives that extent (TL-162).

### Changed

- **Breaking:** `Layer::colour`, `Colors::families`, `ArgKind::LaneColour` and `CommandArg::LaneColour` are new (TL-161).
- **Breaking:** `TrackHints` has a `colour` field; hosts building it by fields add `colour: None` (TL-161).
- **Breaking:** `Body::Icons`, `LaneDef::form`, `ArgKind::LaneForm` and `CommandArg::LaneForm` are new (TL-162).
- **Breaking:** takes ww_tape 0.20.0: `TypeRef` and `Items::WireWeaver` gain `wire`; w0 or unstated types are refused (CORE-154).
- **Breaking:** core wire `w2.2` and view wire `w2.4`, for ww_tape's wire `w1.1` (CORE-154).
- The self-perf hitch track's items are the foreign format `eventfull_selfperf.hitch`, not a made-up API (CORE-154).
- The view settings gear sits beside the orientation switch, a third button of its group (TL-156).
- **Breaking:** `SeriesLaneInput::unit` is a `DisplayUnit`; unit-taking scale texts take `impl Into<DisplayUnit>` (TL-160).
- **Breaking:** files state their wire per track, not in `FileFormat` items; 0.61 and earlier files are refused (CORE-155).
- **Breaking:** `Refused::FileFormat` is `Refused::WireLine`, naming the crate; `Described::format` is `Described::wire` (CORE-155).
- **Breaking:** `FILE_FORMAT_PATH` is removed (CORE-155).
- **Breaking:** `FileFormat` is removed: core and view wire `w3.0`; w2 files are refused (CORE-155).
- A live run that says no edge shows up to the frame's `Frame::run` end on the view's clock (TRK-2).

### Fixed

- The track dropdown in the view settings opens, and its choice applies; the popover stays open (TL-156).
- A drag along time held past either end of the lanes pans the view, faster the further past (TL-159).
- Live lanes draw nothing past the live edge their frame read, and the cursor's readout matches that frame (TRK-2).

## [0.61.0] - 2026-12-05

### Added

- `CommentWriter`: comment changes go to the host's writer; the `Editor` is the local one (MRK-5).
- `Timeline::set_comment_writer`: a following host posts, replies and resolves with editing off (MRK-5).

### Changed

- **Breaking:** `CommentView` actions take a `CommentWriter` and return `Written`; `PanelContext.editor` is `writer` (MRK-4).
- A `review-comments` scenario: two actors, 500 threads, undo, a rerun, reload and export (SCN-14).
- Gallery page "Lane and panel": the commentary lane and the comments panel on one view (SCN-14).
- `Stage::comments` shows the commentary lane in the scenarios window; callers building `Stage` set it (SCN-14).

## [0.60.0] - 2026-12-05

### Added

- `Project::put_items`: many user items in one entry, one undo, each with a credited author (MRK-5).
- `eventfull_export`: comment threads as Markdown review notes, CSV or JSON, through a view's filter (MRK-4).
- `eventfull_export::import_csv`: time-only CSV comments become new threads in one undoable entry (MRK-4).

### Changed

- **Breaking:** core wire `w2.1` and view wire `w2.3`: new `Call::PutItems`, `UserRefusal::ForeignId`, `Limit::Items` (MRK-5).
- **Breaking:** `Post` gains `made` and `credit`; threads and replies order by their posting entry (MRK-5).
- One project entry takes up to 4 MiB, from 64 KiB (MRK-5).
- The comments panel names an imported comment's credited author, in posts and history (MRK-4).
- The timeline's commentary lane: thread marks, a focused thread's card, lit anchors, a composer on C (MRK-5).
- The gallery's Commentary lane page (MRK-5).

### Changed

- Breaking: `UserPayload::Comment` is new; exhaustive matches add it (MRK-5).
- Breaking: `arrange::Input::comments` and `Arrangement::comments_head`, `comments` are new (MRK-5).
- Breaking: `Hit::CommentsHead` and `Hit::Comments` are new; exhaustive matches add them (MRK-5).

## [0.59.1] - 2026-12-05

### Added

- `Store::post_history`: every version of a comment in force, with author and wall time (MRK-4).
- `CommentView::open_thread`, `set_state_all`, `delete_all`: open a thread at its place; batch actions, one entry each (MRK-4).
- `comment_panel::CommentPanel`: comment threads beside the timeline, filtered, replied to, resolved in batches (MRK-4).
- The gallery's Comments panel page: the timeline over the sample store with the panel beside it (MRK-4).

## [0.59.0] - 2026-12-05

### Added

- `comments::CommentView`: comment threads read, filtered, placed on the view's clock and laid out in rows (MRK-5).
- A focused thread lights its anchors per lane; jumps to the next thread or anchor (`CommentCommand`) (MRK-5).
- The composer anchors a new thread to the selection, hover or cursor; post, reply, edit, resolve as one entry (MRK-5).
- `ViewState::reveal`: brings a span into view only when it is not, the cursor at its start (MRK-5).

### Changed

- `EditIntent::Post` and `EditCommand::Comment` (key C): exhaustive matches on either must add the variant (MRK-5).
- A gear in the timeline's head opens view settings; the cursor snaps to a track's samples or a period (TL-156).
- `Layout::cursor_snap` (wire w2.2), `CursorSnap` and the command `view.cursor_snap` (TL-156, IX-12).
- A lane's edge dragged past either end of the lanes scrolls them while held there (TL-135).
- `LaneDef::width` (wire w2.2), `NumberWidth`: fixed-width series numbers, padded by figure spaces or zeros (TL-157).
- The lane menu and the command `lanes.number_width` set a lane's number width (TL-157, IX-12).
- `RunWriter::cover_to` and `Store::covered`: a run's live edge per clock, where a live view puts its cursor (CORE-153).

### Changed

- Breaking: `WindowInput::settings`, `WindowResponse::settings`, `ArgKind::CursorSnap` and `CommandArg::CursorSnap` are new (TL-156).
- Breaking: `SeriesLaneInput::width`, `ArgKind::NumberWidth` and `CommandArg::NumberWidth` are new (TL-157).
- Breaking: `SeriesLaneInput::end` and `CursorSample::Past` are new; a host's exhaustive match adds `Past` (TRK-2).

### Fixed

- Past a track's last sample the cursor and tooltip hold it up to the run's end, not "no data" (TRK-2).
- Live tracks hold their newest sample to the written edge; bits draw as far as the cursor reads (TRK-2).
- The cursor's values keep one side of the cursor; they move before it only near the lanes' end (TRK-2).
- Degrees, standard gravity, percent and other units without prefixes write plain decimals: "0.000000 °", not "−23.9 n°" (TL-45).

## [0.58.2] - 2026-12-05

### Added

- `ProjectFile::threads`, `thread`: comment threads with replies, drawings, authors' names, edits and state; `ThreadFilter` (MRK-5).
- `Timeline::resolve`: an anchor's span, track and items, else an older result, gone, or no map (MRK-7).
- `Store::threads`, `Store::thread`: threads with every anchor resolved on the timeline as of now (MRK-5, MRK-7).
- `ProjectModel::wall_of`, `item_entries`; `UserItemOwned::comment`, `is_comment` (MRK-5).

## [0.58.1] - 2026-12-05

### Added

- `LaneDigits`: a series lane with a unit writes values in one SI prefix with three significant digits (TL-45).
- `LaneDef::digits` (wire w2.1) and `Digits`: a lane's significant digits, 3 by default, the readout 4 (TL-45).
- The lane menu steps a lane's value digits and resets them; it stays open on inside clicks (TL-45).
- `TrackDecoder::with_digits`: the fields fallback writes floats to the lane's digits (TL-45).
- `decode::float` writes a decoder's float to the lane's digits; `Size::value_to` a size (TL-90).
- `LaneDef::digits_from` (wire w2.1) and `DigitsFrom`: a lane counts digits over its range's span (default) or bound (TL-45).
- The lane menu chooses where a series lane counts its digits; `LaneDigits::of_lane` counts them so (TL-45).
- Commands take a track and a value: `lanes.set_digits`, `lanes.default_digits`, `lanes.digits_from` (IX-12, TL-45).
- `LaneDef::cursor_readout` (wire w2.1), `CursorReadout`: held, interpolated or neighbours between samples; menu and command (TRK-2).
- A held readout rings its sample's dots and shows its age faintly: "12 ms ago" (TRK-2).

### Changed

- A lane with a unit writes cursor values, ticks and ranges in SI prefixes: "700 mm/s" (TL-45).
- `Arrangement::brand` and `Hit::Brand` hold the switch and name; `overview_head` is only the side strip's blank head (TL-146).
- `ViewState::set_following` and `toggle_following` replace `Transport::set_following`; `Transport::holds` is public (IX-14).

### Fixed

- The orientation switch stays at the top left when time runs down, on the same points as across (TL-146).
- The follow button brings a paused playhead back into view at once after a pan let go (IX-14).
- The cursor writes one digit more than the lane: ±12 A reads "4.40 A", not "4.4 A" (TL-45).
- Floats without a unit and decoded fields' floats round to the lane's digits: "0.561", "561e−9" (TL-45).
- Breaking: `SeriesLaneInput` has a `digits` field; `LaneDigits::of_range` and `of_value` take digits and unit (TL-45).
- Breaking: `Decoder::labels`, `tooltip` and `packet` take the lane's digits; IOWeaver and RockFace decoders add it (TL-90).
- Packet sizes and the samples' CAN signal values follow the lane's digits: a tooltip reads "12.34 kB" (TL-45).
- A narrow range far from zero writes decimals over its span: 1000.1 to 1000.3 reads "1000.100" (TL-45).
- Breaking: `SeriesLaneInput` has a `digits_from` field (TL-45).
- Breaking: `ArgKind` and `CommandArg` have `Digits` and `DigitsFrom`; a host's exhaustive match adds them (IX-12).
- The cursor between two samples holds the last one, one value, where it wrote both: steady on live runs (TRK-2).
- Breaking: `SeriesLaneInput::readout`, `CursorValue::held`, `ArgKind::CursorReadout` and `CommandArg::CursorReadout` are new (TRK-2).
- Breaking: `LaneSize` has a `default_across` field, the lane's size by its kind (TL-147).

### Fixed

- A resized, shown or detached lane keeps its place; the layout's lane list orders nothing (TL-13, TL-135).
- Resizing a lane no longer shrinks or grows the other lanes; its edge follows the pointer (TL-135, TL-147).
- Breaking: `eventfull_view::{BUNDLE, API_HASH}` are `SOURCE_BUNDLE` and `SOURCE_API_HASH`, made in rustc by `source_bundle!`; no build script (API-2).

## [0.58.0] - 2026-12-04

### Added

- Comment payload with tags and resolve state; replies by a user item's `parent`, one level deep (MRK-5).
- `DefineActor` call names an actor; the model keeps the names (MRK-5).
- Deleting a user item deletes its replies in one entry; its undo puts each back (MRK-5).
- `Refusal::User`: missing or nested parent, over a limit, malformed comment (MRK-5).
- `Store::open_series` gives a run's open frames; `Store::read_run` takes them for a run this process writes.
- Licence: every crate is MIT OR Apache-2.0, with `LICENSE-MIT` and `LICENSE-APACHE` at the root.
- Series lanes of angles: `SeriesLook::wrap` (`Wrap`) draws no line or band across the lane where values wrap (TL-20).
- Gallery page "A heading that wraps": a robot's heading at ±π, zoomed in and out (TL-20).
- The skimmer: `Shared::skim` and `ViewState::set_skim` share the time under the pointer; the timeline draws another view's (IX-1).
- `ViewLink`: a view without a time window links to a `ViewContext` itself (API-1).
- `eventfull_view::xy`: a run's path from x, y and heading series, traced within a point budget (TL-150).
- `eventfull_samples::xy::PoseStore` and `eventfull_datagen::pose`: runs of a robot driving figure-eights (TL-150).
- `eventfull_timeline::xy::XyView`: the XY view, its cursor, skim and selection linked to the timeline (TL-150).
- Gallery page "Path beside the timeline", example `xy_view` and bench `xy-view`: three figure-eight runs (TL-150).
- `Selection::range_on` selects a range on some tracks only; `covers` and `tracks` read the scope (IX-2).
- `Selection` adds, toggles and extends items and ranges, and turns items into a range and back (IX-2).
- A drag on the timeline's lanes selects a range on the tracks it crosses; Shift extends it (IX-2).
- A click selects a mark's items, Shift-click the run, Ctrl-click toggles them (IX-2).
- `Timeline::selection_to_range` and `selection_to_items` convert the selection on the worker (IX-2).
- `LaneDrag` and `Timeline::set_lane_drag` set what a plain lane drag does (TL-119).
- `LaneDigits`: a series lane with a unit writes values in one SI prefix with three significant digits (TL-45).
- State tracks draw as coloured bands, each state to the next, named inside; gallery page "States as bands" (TL-46).

### Changed

- **Breaking:** a plain lane drag selects; Ctrl-drag or the ruler scrubs (TL-119, IX-2).
- **Breaking:** `WindowInput::lane_drag` is new; `Selection::extended_to` and the conversions take new arguments (IX-2).
- `items_in` includes items starting at the span's end, so a run's range gives it back (IX-2).
- Breaking: `UserItem.anchor` became `anchors` (0 to 64) and `parent`; `Anchor`'s track, item and field became `On` (MRK-7).
- Breaking: `eventfull_core` and `eventfull_view` moved to wire line w2.0; w1 projects and layouts are refused (MRK-7).
- Breaking: `Gesture::grab` returns `None` for an item without anchors; `IntentError::NoAnchor` added (MRK-7).
- Shift+wheel scrolls time; Alt+wheel is the 5× fast scroll, Alt+Shift both (TL-145).
- Breaking: `arrange::Wheel` has a new `along` field (Shift); `fast` is now Alt (TL-145).
- `SeriesLaneInput` has a `wrap` field and `Trace` has `from_edge` and `to_edge`: struct literals add them (TL-20).
- `Shared` gains the field `skim`: a struct literal of it adds the field (IX-1).
- `SeriesLane` gains `digital` and `bits`; `SeriesLaneError::Element` no longer names bits (TL-155).
- `Glyph` gains `State`: an exhaustive match over glyphs adds it (TL-46).

### Fixed

- A run's series written to its shared chain show in their lanes while the run is written (TL-92).
- The timeline draws a live run's series up to the last sample pushed, not the last sealed chunk (TL-92).
- A live series lane with nothing sealed yet ranges to its samples, not its value type's whole range (TL-92).
- A series of bits draws as a digital lane, a row per channel, instead of refusing its samples (TL-155).
- A new project directory on a freed inode (ext4, XFS) no longer takes the removed project's chunk verdicts (CORE-152).

## [0.57.2] - 2026-12-04

### Added

- Sound plays at every forward speed at its own pitch, stretched by WSOLA, in sync with the picture (TL-154).
- `PlayerSettings::stretch_frame_ms` and `stretch_seek_ms` tune the stretch (TL-154).
- `Transport::set_top_speed` and `top_speed` bound the speed steps; `SPEED_TOP_DEFAULT` is 8 (IX-22).

### Changed

- L and J step the speed one times each way, J through real time into backward; no press doubles (IX-22).
- `Speed::new` takes any times but 0 and -128; `SPEED_MAX` is gone, `Speed::magnitude` is new (IX-22).

## [0.57.1] - 2026-12-04

### Added

- Lane-end jump buttons and `[` / `]` keys: previous or next item, or series stretch after a gap (TL-27).

## [0.57.0] - 2026-12-03

### Added

- Gallery page "Groups over unchecked chunks": a run just opened beside one whose times were read (CORE-151).

### Changed

- `Verdict::TimesIntact`, between unverified and intact: exhaustive matches on `Verdict` add the arm (CORE-151).
- Groups over unchecked chunks draw as any group; their card says "unchecked" (`ItemsCard::checked`, `unread`) (CORE-151).
- "Flags unread" is hatched only where the track's flags are drawn (`Mark::unknown`, `FlagTable::draws_flags`) (CORE-151).
- `group_texts` takes whether the mark is unknown; packet `Group::checked` becomes `unknown` (CORE-151).

### Fixed

- Event groups no longer stay unchecked after a times-only read: it records the chunk's times as checked (CORE-151).
- A whole chunk's segment carries the flags of its kept sums, no longer "flags unread" after a read (CORE-151).

## [0.56.0] - 2026-12-03

### Added

- `ChunkCache::set_times_budget` and `StoreOptions::chunk_times_bytes` bound the times kept apart (CORE-149).
- `ItemLooks` and `LaneDecoder::with_looks` keep an event lane's decoded labels and categories across layouts (TL-148).

### Changed

- Item times of large chunks read without their payloads, kept apart in the chunk cache (CORE-149).
- The timeline decodes each sealed item's payload once for its labels and colour, not on every layout (TL-148).
- Takes ww_tape 0.19.0 for its chunk prefix read; consumers move their ww_tape with it (CORE-149).
### Fixed

- `EventsRun::copied` shares its copy in the samples cache, no temp dir per process; old cache generations are pruned (BUILD-7).

## [0.55.0] - 2026-12-03

### Added

- Drag the overview's window box to pan, either end to zoom; a click beside it centres the window (TL-146).
- `theme::install_tooltip_delay` makes tooltips show after 0.2 s (TL-146).
- A lane keeps a size for time across and one for time down: `LaneDef::down_px`, layout wire w1.4 (TL-147).
- `PlayerSettings::scrub_settle_ms`, `Player::settles_in` and `FrameSource::full_picture` (TL-104).

### Changed

- Shift+wheel scrolls or pans five times as far on the wheel's own axis instead of turning it sideways (TL-145).
- Breaking: `arrange::Wheel::shift` is now `fast`, a speed factor of `FAST_WHEEL` (TL-145).
- The name and orientation switch sit in the overview's head cell; the toolbar row is gone (TL-146).
- The window's title shows as the name's tooltip, not in a row of its own (TL-146).
- The marker lane or column takes no room while no marker exists (TL-146).
- Lanes of default size grow to fill the window across, up to four times their size (TL-147).
- Breaking: `LaneResize::orientation` and `LaneSize::grows` are new fields (TL-147).
- Breaking: `arrange::Input::markers` is new; `Sizes::toolbar`, `Arrangement::toolbar`, `Hit::Toolbar` and `theme::Sizes::toolbar_px` are gone (TL-146).
- With time down, a packet row's text wraps up to the next item, cut only on its last line (TL-149).
- Breaking: `packets::Row` has new fields `more` and `more_at` (TL-149).
- A paused scrub shows the fast video's picture or the keyframe before at once, the exact frame once still (TL-104).
- `OnScreen::stand_in` and `Shown::stand_in` are new fields: a struct literal of either must name them (TL-104).

### Fixed

- A scrub's keyframe preview shows in the frame view, which held the old picture until the exact frame decoded (TL-104).

## [0.54.0] - 2026-12-03

### Changed

- A zoom keeps follow and zooms about the follow handle; a pan or scrub still lets go (TL-140).

## [0.53.0] - 2026-12-03

### Added

- Packets draw at their presentation time, a keyframe on its key; the lane's menu switches to decode order (TL-142).
- An i button on a lane's name opens its track's definition, runs, size and who wrote it (TL-143).
- Tooltips and the info window draw as cards: a title, grouped rows, units, colour swatches, size bars (TL-144).

### Changed

- `EventLaneInput` takes `shown_at` and `LaneDef` the saved `time` (wire `w1.3`); callers add both fields (TL-142).
- `LaneNotes` returns a `LaneNote` (text, written-by rows); hosts wrap their note text in it (TL-143).
- `eventfull_timeline::sheet::show` is now `card::sheet`; `SheetGroup::rows` holds `SheetRow`s (TL-144).

## [0.52.0] - 2026-12-03

### Added

- A "+N lanes" chip at the near edge brings back the lanes scrolled past, a page at a time (TL-138).
- A width button in the readout bar sets a standard window width, 1 µs to a week (TL-139).
- Follow keeps the cursor at a ruler handle's place; a button after A B C turns it on (TL-140).
- `ViewState::follow_to` keeps a host's follow time, such as live data's newest tick, at the follow place (TL-140).

### Changed

- The overflow chips say "+N lanes", not rows or columns (TL-138).
- Breaking: `arrange::readout` takes no orientation and gives no "view" field; `arrange::view_width` gives the width (TL-139).
- Breaking: `Follow::Place` (at `Transport::follow_place`) replaces `Follow::Centre` and is the default, not `Follow::Page` (TL-140).
- A zoom of the person's lets go of follow, and so do a pan or scrub while paused (TL-140).

## [0.51.0] - 2026-12-03

### Changed

- While playing, the ruler's offsets count from where play began, so the offset comb holds still (TL-141).

### Added

- `ViewState::played_from` and `RulerInput::played_from`; `Reference::PlayStart` names it in the ruler's head (TL-141).

## [0.50.3] - 2026-12-03

### Fixed

- A writer killed as it began a run no longer leaves a run whose record is unreadable (CORE-148).

## [0.50.2] - 2026-12-03

### Fixed

- A lane's name ends in `…` before the value axis' texts instead of running under them (TL-137).

## [0.50.1] - 2026-12-03

### Fixed

- Zoomed in on a sparse track, a lane reads the items it shows, not a whole 2048-item leaf block (TL-136).

## [0.50.0] - 2026-12-03

### Added

- A lane's name shows a note its host gives on the track, `Timeline::set_lane_notes` (TL-134).
- A drag on a lane's lower edge sets its size in the layout; a double-click resets it (TL-135).
- `TimelineResponse::resized` reports each lane size change; hosts building the struct add the field (TL-135).

### Fixed

- A run's reader in a project file no longer lists every other run's tracks (CORE-147).
- A closed run's reader and its index share one copy of the run's definitions (CORE-147).
- A store open to read lets go of a closed run's definitions in its follow until a reopen (CORE-147).

## [0.49.2] - 2026-12-02

### Fixed

- A store read while its project file grows keeps one index of it and no closed run's definitions (CORE-146).
- A store that only reads a growing project file keeps one index of it too (CORE-146).
- A run's reader keeps hashes of its own definitions, not the project file's definitions (CORE-146).
- A store open to read lets go of a closed run's shared definitions in its follow (CORE-146).

## [0.49.1] - 2026-12-02

### Added

- `Timeline::lane_times` says how long each drawn lane took (TL-132).

### Fixed

- Zoomed out, a series lane draws to its end past the raw samples' bound (TL-45).
- A lane's parts the store does not cover are clipped to its samples (TL-87).

## [0.49.0] - 2026-12-02

### Fixed

- A run's reader holds its chunks, not room for 1,024 per track: 20 KB for a short run (CORE-141).
- The process keeps one index of a growing project file, not four of its older lengths (CORE-141).
- A store open to read lets go of a closed run's chunks; a reopen reads them again (CORE-141).
- A run's reader keeps no index entries of the project file: 12 MB less a run on a broadcast (CORE-141).
- A store open to read names a run in its state only once `read_run` finds it (CORE-145).
- Closing a project closes a last piece a stopped writer left open, so the next open replays nothing (CORE-142).
- The project file is cut every 64 MiB by default: an open after a crash replays one piece (CORE-142).
### Added

- `EventLayers`, `EventLayer` and `layout_layers_into`: an events or packets lane over the runs owning a track's ticks (TL-133).
- `SampleStore::chunk_events` and `SampleStore::chunk_series`: a track written a run per chunk, each run put over its chunk (TL-133).

### Changed

- `LaneDecoder::new` takes one run's reads or a track's layers (TL-133).
- `LayerStretch` has `joins`: it continues the stretch before, another run's that abuts it (CORE-143).

### Fixed

- An events lane draws and counts every run owning its track's ticks, not only the newest (TL-133).
- A series written a run per chunk draws one line, with no seam or break at the chunks' edges (CORE-143).
### Changed

- `arrange::Wheel` takes the window's `orientation`: a struct literal names it, or ends with `..Wheel::default()` (TL-119).

### Fixed

- With time down the wheel scrolls time and sideways scrolls lane columns (TL-119).
### Added

- A keyframe tile decodes its keyframe alone; a group's tiles decode from one seek (TL-132).
- Exact frame reads skip the non-reference frames they never show (TL-132).
- `Timeline::lane_times` gives how long each lane of the list drawn took the worker (TL-132).

### Fixed

- A picture lane tiles by keys once its frame step reaches a key (TL-132).
- A series lane zoomed between its finest nodes and the raw bound draws its whole length (TL-45).
- A series lane whose window reaches past its samples no longer marks a stop there (TL-87).

## [0.48.0] - 2026-12-02

### Added

- A tooltip over a series lane gives the time and each channel's value under the pointer (TL-131).

### Fixed

- The timeline shows the hovered mark's tooltip; it never showed under the window's lanes (TL-92).

## [0.47.7] - 2026-12-02

### Added

- `eventfull_player` shows every frame of a fast video, a low-rate proxy, above 2 times (TL-129).

### Changed

- `PlayerSettings::keyframes_only_above` is `fast_above`; `OnScreen` gains `last` and `fast` (TL-129).
- A host names a series track's channels and gives its unit, channel layout and scale: `Decoders::set_series_looks` (TL-128).

### Changed

- `SeriesLaneInput` takes the channels' `names`; a named channel names its lane and its value at the cursor (TL-128).

- `ItemType` is a crate and a path, `ItemType::new(krate, path)`; `add_bundle` returns `AddedBundle` with its `item(path)` (TL-90).

### Fixed

- Decoders read items whose track names an older bundle of the type's crate, as older stores do (TL-90).
- The fields fallback decodes a type an older bundle names by the newest bundle given of its crate (TL-90).

- The fields fallback decodes fields of generic types, such as `Fixed` units, instead of showing hex (TL-90).

- `eventfull_headless` no longer pulls kittest's snapshot compare (dify, rayon) into a host's build (TL-79).
- `FrameIndex` answers from memory: `poll_frame`, `poll_ordinal_at`, and its keys (`KeyRef`: frame 0 and keyframes) (TL-130).
- `TapeFrames` answers them from memory; groups they miss are read on its reader thread, `start_reader` (TL-130).

### Changed

- `FrameSource` gives its `index()`; its `len`, `frame`, `ordinal_at` and `frame_at` are gone: breaking for hosts (TL-130).
- `PictureLane` zoomed out to a key or more a tile tiles by keys; `PictureTile::ordinal` replaces `frame` (TL-130).

### Fixed

- The picture lane, the frame view and `Player::extent` never read the frame index on the UI's thread (TL-130).
- `TapeFrames` keeps 1280 groups, not 8, and reads a group without holding its index's lock (TL-130).

## [0.47.6] - 2026-12-02

### Fixed

- Run readers share a project file's index, read once: 264 runs' 47 tracks in 240 ms, not 13 s (CORE-140).
- Opening a store to read decodes each run's items once: 500 runs in 167 ms, not 910 ms (CORE-140).
- A store open to read decodes each shared definition once, not once for every run (CORE-140).
- Opening a store to read walks only past the newest checkpoint: 90 ms, not 595 ms (CORE-140).
- A run's stream file, still written, is followed from its newest checkpoint or close, not its first block (CORE-140).

## [0.47.5] - 2026-12-02

### Added

- `ProjectFile::read_id` reads a project file's id from its first 64 KiB, its format checked first (CORE-139).

## [0.47.4] - 2026-12-02

### Changed

- A packet source's seek reads the store only after a change (TL-127).

### Added

- `Keys::read_on` reads only the keys sealed since the last read (TL-127).

## [0.47.3] - 2026-12-02

### Fixed

- The synthetic recording's later keyframes are IDR pictures in MP4 and Matroska with B-frames (TL-126).

### Added

- `synth::WriteOptions::closed_gop`: off keeps the old open-GOP shape (TL-126).

## [0.47.2] - 2026-12-02

### Added

- `RunState::aborted` and `RunState::ended_aborted`: whether a run's last close was an abort, or an abort or recovery (CORE-138).

### Fixed

- An aborted or recovered run reopened and closed cleanly takes a put without `Aborted::Allow`: its last close decides (CORE-138).

## [0.47.1] - 2026-12-02

### Fixed

- A reopened run keeps each stream-file track on its own clock, where the project file numbers its clocks apart (CORE-131).
- A resumed `PacketWriter` goes on with the stream setup its track holds, so it writes what one writer writes (TL-124).

## [0.47.0] - 2026-12-02

### Added

- `TapeFrames`: a video packet track's frame index read on demand from its keys, as a scan gives it (TL-125).
- `Key::ordinal`: the key's frame's place in the frame index; core and view wire `w1.2` (TL-125).
- `PacketWriter::finish` ends a writer: keys whose probes have not told are pushed without an ordinal (TL-125).
- Feature `synth` of eventfull_packets: synthetic video packet streams and the whole-track frame scan (TL-125).

### Changed

- `PacketWriter::seal` is a flush only: a writer ends with `finish`, which `PacketTape` and `EncodedTape` call (TL-125).

## [0.46.1] - 2026-12-02

### Fixed

- `PacketWriter::gap` says no 1 ns gap when the next packet goes on from the last one (CORE-136).

## [0.46.0] - 2026-12-02

### Added

- `Call::Gap` and `Project::gap`: a track recorded nothing over a stretch; core and view wire `w1.1` (CORE-136).
- `EventsWriter::gap` and `gap_over`, `Store::gaps`: a gap is a hole, `HoleWhy::Gap`, and no layer owns it (CORE-136).
- `PacketWriter::gap`, `PacketTape::gap`: the next packet ends a gap on the packet and keys tracks (CORE-136).
- `TapePackets` seeks into a gap land after it; `TapePackets::gaps` lists them (CORE-136).

### Changed

- New variants `HoleWhy::Gap`, `Refused::GapOverItems`, `ItemRule::InGap`, `Call::Gap`: exhaustive matches add an arm (CORE-136).

### Fixed

- A recovery names a track defined just before a kill; a put over it is no longer refused (CORE-137).

## [0.45.0] - 2026-12-02

### Added

- Every piece of a project or stream file names its format, `FileFormat` of `eventfull_core::VERSION` (CORE-135).
- `Refused::FileFormat`: a file of a newer revision or another wire line is refused with a message (CORE-135).
- `Described::format`: the newest file format a reader met (CORE-135).

### Changed

- `eventfull_time`, `eventfull_core` and `eventfull_view` are on wire_weaver's stable line, wire `w1.0`; `VERSION` says so (CORE-135).
- `just lint` checks each change of saved data against its evolution rules; `just api-check` is gone (CORE-135).
- `eventfull_api_save` is now `eventfull_evolution`: `check` in `just lint`, `save` in `just api-save` after a release (CORE-135).
- Files written before this change name no format and are refused; write them again from their source (CORE-135).

## [0.44.0] - 2026-12-02

### Added

- `Store::compact`: removes hidden runs' bytes from the project file and their stream files, reports the bytes freed (CORE-134).
- `Compacted`, `COMPACT_ADJUSTED`, `layout::compact_part`, `Refused::InMemory`, `Refused::OwnApi`, `RunRefused::Held` (CORE-134).

### Changed

- `ProjectFile::call` refuses `Call::Compact` with `Refused::OwnApi`: a compact goes through `Store::compact` (CORE-134).
- A store open to read follows a project file compacted by another process, read again from its start (CORE-134).

### Fixed

- `Store::refresh` on a watched store no longer waits for the follower thread's idle wait (CORE-121).

## [0.43.0] - 2026-12-01

### Added

- `eventfull_packets`: a stream's packets on a packet track, its keys track, and `TapePackets`, a `PacketSource` decoding in place (TL-124).
- `eventfull_core`: `Packet`, `StreamSetup`, `StreamParams`, `FrameType` and `Key` items, `PACKET_PATH`, `KEY_PATH` (TL-124).
- `ProjectState::removed_late`: whether a cut removes an item of the run's backfill run (TL-124).
- `FfmpegError::Sink`: a caller's sink or out failed, its error kept (TL-124).
- `Decoders::default()` decodes packet and key items: frame type and size, coloured by frame type (TL-124).

### Fixed

- An events track in its own stream file stores payloads raw, so mapped reads take them in place (CORE-131).
- Adding an own-file track a second time no longer deletes its stream file (CORE-131).
- A reopen adds again a track whose stream file was cut before its definition (CORE-131).

## [0.42.0] - 2026-12-01

### Added

- `PacketMux` writes MP4, MPEG-TS or any container from `StreamParams` and held packets, stream copy, no copy of bytes (TL-123).
- `PacketMux::copy` exports a `PacketSource` span from its keyframe, following a growing source to its end (TL-123).
- Timestamps going back are refused with `PacketsError::Timestamps`, naming the packet (TL-123).

### Changed

- `Remux` writes through `PacketMux`: refuses a mid-stream setup change in MP4 and backward timestamps (TL-123).
- `PacketsError` has `Timestamps`, `Changed` and `NewStream` variants: exhaustive matches add arms (TL-123).

## [0.41.0] - 2026-12-01

### Added

- `Store::prune_track`: remove a closed run's track's stream file, keeping its summaries and item tree (CORE-133).
- A pruned track reads as `TrackState::Pruned`, its items and samples a `HoleWhy::Pruned` hole (CORE-133).
- A hook vetoing a prune leaves the project file unchanged; an adjusted prune is refused (`PRUNE_ADJUSTED`) (CORE-133).
- Residency and explain show pruned chunks as `Residency::Pruned`, never damaged; the overlay draws them faint (CORE-133).

### Changed

- Breaking: `TrackState`, `HoleWhy`, `Missing`, `Verdict` gain `Pruned`; `RunRefused` gains `Pruned`, `NoStreamFile`, `HeadAboveMax` (CORE-133).
- Breaking: `RunReader` has a `pruned` field: the tracks read from their heads (CORE-133).
- Breaking: `ResidencyColumn` and `ChunksExplain` have a `pruned` count; `Residency` gains `Pruned` (CORE-133).
- A writable open defines the project file's `heads` track beside its project track (CORE-133).

## [0.40.0] - 2026-12-01

### Added

- `MediaSource::Packets`: the pump and readers decode a caller's `PacketSource` without copying packet bytes (TL-121).
- `PacketBytes` holds a packet's padded bytes in place, owner dropped by FFmpeg's last reference (TL-121).
- `MemoryPackets`: a pump's packets kept in memory and read back as a `PacketSource` (TL-121).

### Changed

- `FfmpegError::NoVideo` and `NoAudio` name their input in `input`, not `path`: callers matching them update (TL-121).
- `MediaSource` has a `Packets` variant: exhaustive matches on it add an arm (TL-121).

### Fixed

- A read from tick 0 of an MPEG-TS file starts at its first frame, not its second keyframe (TL-102).
- A read after an MPEG-TS file's last keyframe gives the frame on screen, not nothing (TL-102).

## [0.39.0] - 2026-12-01

### Added

- `EventsOptions::chain` with `EventsChain::Own`: an events track in an aligned stream file of its own (CORE-131).
- `RunReader::sealed_ends` and `ChainReader::sealed_end`: where each track's sealed items or samples end (CORE-131).
- A store open to read follows an events track's own stream file while the run is written (CORE-131).
- `Pump::open_source`: demux a pipe or a byte stream fed segments (`MediaSource`, `SegmentFeed`) as well as a file (TL-120).
- `SourcePacket` gives dts, duration, frame type, side data and its stream's `StreamParams`; `PacketSink::stream` reports changes (TL-120).
- Caller sinks: `VideoEncoder`, `SoundEncoder`, `ImageWriter`, `RawVideo` and `RawSound` take a `PacketOut`, `FrameOut` or `SampleOut` (TL-120).
- `VideoEncoderOptions::restart`: a fresh encoder at every multiple of a length, each stretch encoded alone (TL-120).
- `Pump::run_from`: decode a span from its IDR picture to a movable `SpanEnd`; joined spans equal one read (TL-120).
- `FrameSink::span` gives sinks the span, asks how far they need video; `Pumped::until` tells where reads stopped (TL-120).

### Changed

- Breaking: `RunReader::series` and `RunClosed::series` are renamed `streams`; they hold events tracks' stream files too (CORE-131).
- Breaking: `EventsOptions` has a `chain` field; struct literals add `..Default::default()` (CORE-131).
- `VideoEncoderOptions` has a `restart` field: callers add `restart: None` to keep one encoder (TL-120).
- `ImageWriter::path_of` moved to `JpegFiles::path_of`; the file sinks are the default outs of the generic sinks (TL-120).
- `Pumped` has an `until` field: callers that build one add `until: None` (TL-120).
- Sound sinks place samples on a grid from tick 0; after a jump the resampler restarts on its period (TL-120).
- `SoundEdit` numbers samples from tick 0 as `RawSound` does, and hands on no silence (TL-120).

## [0.38.0] - 2026-12-01

### Added

- A drag on the lanes, ruler or cursor line scrubs the cursor; the player seeks with it (TL-119).
- A middle-drag pans time (TL-119).
- `ViewState::scrub` and `WindowResponse::scrubbed` (TL-119).
- The "+N rows" and "+N cols" chip scrolls a page on when clicked; the scroll bar takes a drag (TL-119).
- `Arrangement::page_on`: the scroll a page on, no lane skipped (TL-119).

### Changed

- **Breaking:** the wheel scrolls the lanes, also over their heads; the wheel sideways or Shift+wheel scrolls time (TL-119).
- **Breaking:** a primary drag on the lanes scrubs the cursor instead of panning; pan with middle-drag (TL-119).

### Fixed

- Shift+wheel scrolls the lanes in the timeline widget; its lane anchor undid every scroll (TL-119).

## [0.37.1] - 2026-12-01

### Added

- `FakeAudioOut::take`, `book` and `set_latency`: a callback cut in two and a device clock that steps (TL-118).

### Changed

- `AudioOut::heard` replaces `AudioOut::latency`; `SoundFeed::fill` returns `Taken`, a device books it (TL-118).

### Fixed

- The player's clock on a sound device no longer steps back while a device callback runs (TL-118).
- A sound device whose clock steps back holds the player's playhead until it passes it again (TL-118).

## [0.37.0] - 2026-12-01

### Added

- `Store::memory`: a store in memory, runs read, reopened and straightened as in a file (CORE-126).
- `ProjectPieces`: a run's pieces in a project file or in memory, what `RunReader` reads (CORE-126).
- A series' open frames are read before their seal: `RunSnapshot::series`, `OpenSeries`, the timeline's series reads (CORE-130).
- `ChainReader::set_open_series` and `RunReader::set_open_series`: a series' open frames after its chunks (CORE-130).
- Gallery: a page per element variant, each opened by its story; the page list nests group, element, pages (TL-115).
- Gallery: a Text switch beside Zoom, 1.15x by default, scaling egui's and the theme's text sizes (TL-115).
- `Theme::text_scaled`: the theme with its four text sizes times a factor (TL-115).

### Changed

- A memory project sends late items to a backfill run and puts every series in its pieces (CORE-98, CORE-126).
- A closed run of a memory project reopens (CORE-126).
- **Breaking:** `Store::path` returns `Option<&Path>`: None for a memory store (CORE-126).
- **Breaking:** `RunReader`'s chains are `ChainReader<ProjectPieces>`, not `ChainReader<PieceFiles>` (CORE-126).
- A push of samples raises subscribers, as a seal does (CORE-130).
- A series' stream file holds its definition before its first chunk (CORE-130).
- **Breaking:** `SeriesWriter::push_samples` and `push_flagged` take samples that are `Sync` too (CORE-130).
- `Frame` takes a `PixelGrid` (`width`, `line_px`); `PixelGrid::POINTS` keeps a lane's lines as before (TL-117).
- `RulerLayout` and `ClockComb` carry `pan_anchor`, the point their ticks round from (TL-117).
- `PageEntry` takes `element`, `order` and a `Story`; a page without its story fails the gallery's tests (TL-115).

### Fixed

- A reopened run's timeline shows its backfill run's items before its next late item (CORE-127).
- A late item of a reopened run no longer fails with `TrackNumberTaken` in its backfill run (CORE-128).
- A sub-pixel pan moves every ruler tick by the same whole device pixels; ticks no longer jitter apart (TL-117).
- Ruler ticks are whole device pixels wide at every zoom, so they stay crisp (TL-117).

### Removed

- **Breaking:** `Refused::LateInMemory`, `refused_late_items` and `RunClosed::refused_late_items`: memory runs keep late items (CORE-126).

## [0.36.0] - 2026-12-01

- `VideoReader::codec`: the stream's codec as FFmpeg names it (TL-114).

## [0.35.0] - 2026-12-01

- `VideoOptions::threads`: CPU decode on frame and slice threads, up to one a core, the same frames (TL-113).
- `Threaded`: a frame sink on its own thread behind a bounded queue, frames shared without a copy (TL-113).
- `Pumped::decode_threads`: the threads the pump's video decoder ran (TL-113).
- `media-read` benchmark: the CPU decode on one thread and on one a core (TL-113).

## [0.34.1] - 2026-12-01

### Fixed

- Playback follows a frame index that grows while it plays, instead of freezing at its old end (TL-104).
- Reading a file no longer holds every packet read: playback, scans and pumps stay at flat memory (TL-102).

## [0.34.0] - 2026-12-01

### Added

- `Grade`, `Drawing` (strokes and shapes on a row or a picture) and `MarkerKind::Flag` user item payloads (MRK-1).
- `ProjectModel::actor_of` and `item_gone_by`: who made an entry, and which entry took an item away (API-5).
- `ProjectModel::next_ref`: the entry the next call on a track becomes (API-5).
- `Store::call_as`, `undo_as`, `redo_as`: edits under an actor other than the open's, each with its own undo stack (API-5).
- `Store::call_made_as`: a call made from the model under its lock; a new item takes its entry's id (API-5).
- `ProjectFile::user_items` and `version`: the user items with their versions, read again only after a change (API-5).
- `eventfull_view::edit`: `Editor` runs edits under its actor, with drags, snapping, edit keys and conflicts (API-5).
- `EditIntent` grades, drawings, replaces and `based_on` copies of derived items (API-5, MRK-1).
- Timeline editing: `Timeline::set_editor` draws user items and takes drags, edit keys, drawings and conflict picks (API-5, TL-25).

## [0.33.0] - 2026-12-01

### Added

- `ClockMap::with_manual`: manual map segments replace the estimated map where they lie (CORE-125).
- `ProjectModel::undo_next`, `redo_next`, `item_version`: undo and redo as one stack per actor across every track (CORE-125).
- `ProjectFile::undo`, `redo`, `call_of`, `Store::call`, `undo`, `redo`: the stack on an open project (CORE-125).
- `CallHook`, `ProjectFile::set_hook`: a host accepts, adjusts or vetoes each edit (CORE-125).
- `Refusal::ChangedSince`, `OtherActor`, `MapOverlap`; `Refused::Vetoed`, `NothingToUndo`, `NothingToRedo` (CORE-125).
- `ProjectState::items_on`, `manual_segments`, `with_manual`: user items by track, manual map segments (CORE-125).

### Changed

- `ProjectModel::apply` takes the entry's actor; an undo or redo names only the actor's own entries (CORE-125).
- `Pin` carries a `ClockSpan` range; a pin is a layer above every put, and blocks a delete (CORE-125).
- `Layer` names its `run` and what `Shows` it, a put or a pin; `Layer::put()` replaces the field (CORE-125).
- `Store::undo` and `redo` step the actor's stack; an undo of a named entry is `Store::undo_entry`, `redo_entry` (CORE-125).

## [0.32.0] - 2026-12-01

### Added

- `Pump::run_ranges`: ranges back to back on an output clock, frame-exact, sound cut to the sample (TL-111).
- `SoundGraph` and `Filtered::with_sound`: FFmpeg's sound filters from a spec on the media clock (TL-111).
- `SoundEdit`: a closure changes the samples before the sink behind it gets them (TL-111).
- `Mux` and `MuxOptions`: encoded video and sound in one file (TL-111).

### Changed

- `FfmpegError` gains `VideoLate`: exhaustive matches add an arm (TL-111).

## [0.31.1] - 2026-12-01

### Added

- `eventfull_ffmpeg::Fallback`, `VideoReader::take_fallback` and `Pumped::fallback`: the device given up when it fails as it starts (TL-110).

### Changed

- `Pumped` gains `fallback`: struct literals add `fallback: None` (TL-110).

### Fixed

- `devices()` lists a GPU only where it decodes a probe clip, not where it merely opens (TL-110).
- A reader or pump whose GPU fails as it starts decodes on its fallback instead of failing (TL-110).

## [0.31.0] - 2026-12-01

### Added

- `eventfull_ffmpeg::scan` and `FrameScan`: a video's frame index by a packet scan, growing while the file is written (TL-109).
- `eventfull_picture::FrameList` and `IndexedFrame`: a variable-rate frame index, the items of a frame index track (TL-109).
- Benchmark `frame-index`: a 4 h variable-rate recording indexed by a packet scan (TL-109).

### Changed

- `FrameIndex` moved from `eventfull_player` to `eventfull_picture`: import it from `eventfull_picture` (TL-109).
- The player's extent and readers follow a frame index that grows (TL-104).
- `synth::Recording` gains `durations` for variable rates: struct literals add `durations: Vec::new()` (TL-109).

## [0.30.0] - 2026-12-01

### Added

- `eventfull_image`: PNG and JPEG as pictures, `Stills` (a file or a folder as a `VideoRead`), `encode_jpeg`; pure Rust (TL-108).
- `GpuPictures` draws gray, RGB and RGBA pictures (TL-108).

## [0.29.0] - 2026-12-01

### Added

- The gallery's Media page: opens a file, plays it with sound, shows frames and thumbnails, seeks by click (TL-107).

## [0.28.0] - 2026-12-01

### Added

- `eventfull_audio_out::CpalOut`: the player's sound device on cpal, its play position as the clock (TL-106).
- `CpalOut` opens in the device's rate and channels; a lost, changed or stalled device is an `AudioFault` (TL-106).

## [0.27.0] - 2026-11-30

### Added

- `eventfull_player`: plays a `VideoRead` and `SoundRead` on reader threads, the sound device as its clock (TL-104).
- `eventfull_player`: seek, scrub, the J/K/L speeds, reverse, keyframes only when fast, `FrameSource`, `Player::drive` (TL-104).
- `eventfull_player::AudioOut`: the sound device's contract, and `FakeAudioOut` behind feature `fake` (TL-104).

## [0.26.0] - 2026-11-30

### Added

- `eventfull_ffmpeg::Pump`: one read of a file into packet and frame sinks, with a cancel flag (TL-105).
- Sinks `Remux`, `VideoEncoder`, `ImageWriter`, `RawVideo`, `RawSound`, `SoundEncoder`; `FilterGraph` and `Filtered` (TL-105).

### Changed

- `FfmpegError::NoEncoder` names the encoder as a `String`; new variants `BadOption`, `Io`, `Cancelled` (TL-105).

## [0.25.0] - 2026-11-30

### Added

- `eventfull_ffmpeg`: `VideoReader` and `SoundReader` read any range of a file through FFmpeg, on VA-API, CUDA or the CPU (TL-102).
- `eventfull_ffmpeg::probe`, `devices`, `runtime` and the `synth` feature's synthetic recording (TL-102).
- `eventfull_benchmarks media-read`: decode speed per device against real time (TL-102).

### Changed

- **Build:** a full workspace build now needs clang and FFmpeg's development files, for `eventfull_ffmpeg` (TL-102).

### Fixed

- `just api-save` saves the snapshots right after a version bump, through the new `eventfull_api_save` (CORE-63).

## [0.24.0] - 2026-11-30

### Added

- `eventfull_picture::VideoRead`: the video decoders' contract, with `VideoInfo`, `HwDecode`, `FrameShape`, `Step`, `FrameRate` (TL-101).
- `eventfull_sound`: `Sound`, `SoundShape`, `AudioInfo` and `SoundRead`, the sound decoders' contract (TL-101).
- `PixelFormat::Gray`, `Rgb`, `Rgba` and `Matrix::Bt2020`; `GpuPictures` draws BT.2020, not yet gray or RGB (TL-101).

### Changed

- **Breaking:** `Picture`, `PixelFormat`, `YuvColour`, `Matrix`, `Range`, `Plane`, `PictureError`, `FrameRef`, `FixedRate` moved from `eventfull_view::frames` to the new `eventfull_picture` (TL-101).

## [0.23.0] - 2026-11-30

### Added

- `eventfull_scenario`: the `Scenario` trait, a headless runner, a worker thread and report tables (SCN-1).
- `eventfull-scenarios`: the scenarios in a window over the timeline widget (SCN-2, SCN-3).
- `eventfull-scenarios-run`: the scenarios headless with a JSON report; it links no egui (SCN-3).
- Scenarios `project-layers` and `crash-recovery`: result layers with undo, recovery from a cut file (SCN-4, SCN-5).
- `Store::undo`, `Store::redo`: undo and redo of an entry, heard by the store's subscribers (CORE-124).
- `SampleStore::new_in`, `LiveSample::run`: a sample store in a chosen directory; the live run's id (SCN-4, SCN-5).

### Removed

- `eventfull-gallery` and `just gallery`: the element pages open in `eventfull-scenarios`, `just scenarios` (SCN-2).

## [0.22.0] - 2026-11-30

### Changed

- ww_tape 0.17.0: definitions and state puts get a first copy 4 KiB on (CORE-121).
- **Breaking:** ww_tape 0.15: older project files with coded records, keyed puts or tile summaries no longer read (CORE-121).
- ww_base at 3e783da, shrink_wrap at 9958606, as ww_tape 0.17.0 and wire_weaver need.
- wire_weaver at 25b3a8b: eventfull_core, eventfull_time and eventfull_view keep their w0 API snapshots in `api_snapshots/` (CORE-63).
- **Breaking:** `BUNDLE`, `API_HASH` are `SNAPSHOT_BUNDLE`, `SNAPSHOT_API_HASH` from the saved snapshot; no build script (CORE-63).
- eventfull_core's bundle names eventfull_time's types by crate and version instead of copying them in (CORE-63).

## [0.21.0] - 2026-11-30

### Added

- `eventfull_view::frames`: `FrameSource`, the host's video seam: a frame index and decoded YUV pictures (TL-38).
- `PictureLane`: frames at zoom along the window, a tile per power of two of frames (TL-38).
- `FrameView`: the cursor's frame, holding the last picture while the next one decodes (TL-38).
- `FixedRate`: a fixed-rate frame index with exact periods, such as 60000/1001 fps (TL-38).
- `eventfull_gpu::GpuPictures`: I420 and NV12 planes to RGB on the GPU, BT.601 or BT.709, limited or full (TL-38).
- `paint_frame_view`, `paint_picture_lane`: the frame view and a picture lane drawn through `GpuPictures` (TL-38).
- `Timeline::bodies_rect`: where the lanes' bodies are, for a host's strip along the same time (TL-38).
- Gallery page Video: generated frames played against the transport's cursor (TL-38).

## [0.20.0] - 2026-11-30

### Added

- `Transport` in `ViewState`: play, pause, J / K / L ladder, follow by pages or centred; `advance` on a `PlayClock` (IX-15).
- Commands `transport.play_pause`, `pause`, `forward`, `reverse`, `follow`, bound to Space, K, L and J (IX-15).
- `ViewState::drive`, `PlaySource::Host`: the host's player, such as its audio position, drives the playhead (IX-21).
- `Timeline` plays: Space, J, K and L keys, `set_play_clock`, `set_transport_keys`, a repaint each frame while playing (IX-15).
- `TimelineResponse::click`, `cursor_moved`, `transport_changed`: what a frame tells the host (API-3).
- Gallery page Transport: the timeline's playhead on its own clock or a stand-in host player (IX-15).

### Changed

- `Timeline::show` syncs the view with its context before drawing, so linked cursors show (API-1).

## [0.19.0] - 2026-11-25

### Added

- `ProjectFile`: a project as one file written by one `TapeMux`, its calls as entries on the project track (CORE-121).
- `ProjectId::to_tape`, `from_tape`: a project's owner id in its file's pieces (CORE-121).
- `TrackOwner::Entries`, `ChainReader::entry_order`: every entry track's records in file order (CORE-121).
- `RunWriter::begin_in`: a run's tracks, maps, hints, live log, lineage and backfill run written into a project file (CORE-121).
- `lineage_now`, `ProjectOptions::cut`: every piece of a project file carries each reader's newest checkpoint (CORE-121).
- `Store::put`, `withdraw`, `layers`, `RunOptions::put`: puts of the project file give each track's layers (CORE-121).
- A project's open recovers runs left unclosed: logged items sealed, stream files closed, `Recovered` and `Closed` entries (CORE-121).
- `RunWriter::reopen_in`, `track_number`, core `Call::Reopened`: a closed run written on again in its project (CORE-121).
- `RunFile`: a run alone in a project file or memory project; `ProjectFile::read_state` reads entries without a lock (CORE-121).
- `ProjectFile::cut`, `Store::cut`: end the piece being written now (CORE-121).
- `ProjectFile::lost`, `holes`: an open reads past damaged entries and recovers what it can of each run (CORE-121).
- A project file torn before its first entry opens as the project its head names (CORE-121).
- `Store::open_read`, `Follow`, `Store::refresh`: a project file another process writes, followed read-only by owner (CORE-121).
- `Refused::EntryUnwritten`: an open whose entry failed to be written takes no more calls (CORE-121).
- `Refused::ReadOnly`, `ProjectFile::flush`: writes refused in a store open to read; units placed for other readers (CORE-121).

### Changed

- ww_tape 0.14.0: track definitions name `defined_twice`; bytes tracks are neither listed nor reopened (CORE-121).
- `Store::open(path, StoreOptions)` opens one project file; runs are owners in it, not folders (CORE-121).
- `RunWriter::create`, `create_in_memory` give way to `RunWriter::begin_in` and `RunFile`; readers take a run by owner (CORE-121).
- The core model accepts a put of an aborted run; the store's `Aborted::Refuse` still refuses it (CORE-119).
- `ProjectFile::close`, `Store::close` end runs still written; `Refused::RunsOpen` gives way to `ProjectClosed` (CORE-121).
- A prefix read passes over a record block that doesn't read instead of ending its piece there (CORE-121).
- An unranged put hides every older layer of its tracks, also of a track the run left empty (CORE-121).
- The core model refuses `DeleteRun` of a run being written, begun or reopened and not closed (CORE-121).
- Timeline layers come from puts: `LayerView` names run, range, put and concurrency; `Change::Journal` is `Change::Project` (CORE-121).

### Fixed

- A project call no longer copies the whole model: 10k tracks added cost linear time, not quadratic (CORE-121).
- A chunk lost when the project's writer failed reports the writer's failure (CORE-121).
- A track with no data is in the project file, put when defined: it reads back present and empty (CORE-121).
- A refreshed reader waits for a run of blocks until its last block, as a fresh open does (CORE-121).
- A series layer whose stream file is gone or unreadable is a hole, not an empty layer (CORE-121).

### Removed

- The store journal, run folders under a run root, `StoreRoots`, gc, holds, `RunFollower`, `FollowOthers`, `set_pointer` (CORE-121).

## [0.18.0] - 2026-11-24

### Added

- `ProjectModel::layers`, `Layer`: a track's layers from puts, ordered by over-references, concurrent ones marked (CORE-119).
- `TrackOwner`, `ChainReader::open_as`: read one owner's tracks, items and run describe from a chain shared by many runs (CORE-120).

### Changed

- **Breaking:** `ProjectModel::apply` takes the entry's wall time (CORE-119).
- **Breaking:** `HintedTrack` names its `run`, `LineageOff` the run it is `of`: one file holds many runs (CORE-120).
- `ChainReader::open` skips tracks naming another owner; `Described::others` lists them (CORE-120).

## [0.17.1] - 2026-11-24

### Changed

- Checked at spirit_level's big tier: a crate map of layers, unsafe code forbidden outside the marked crates.
- `docs/how-it-works.md` is an overview; time, files, store and rendering each have a page with a figure.

### Fixed

- `eventfull_datagen`: log-uniform and exponential draws go through libm, so a seed gives the same workload on every platform.

## [0.17.0] - 2026-11-24

### Added

- `Project` trait: one call per change to a project; an `Entry` holds a `Call` on its track (CORE-117).
- `Refusal`, `Missing`, `EntryRef`, `ProjectRef`, `ProjectId`, `OpenId`, `Actor`, `FileId`: who calls, where entries go, why refused (CORE-117).
- `ProjectModel`, `ProjectState`: what each call does and the calls that undo it, held in memory (CORE-117).
- `RunDescribe`: a run's id, record, store notes and manifest in one typed item (CORE-117).
- `TimelineTrack::series_merge`, `SeriesMerge`, `LayerStretch`: a series track's layers merged, seams and holes marked (CORE-116).
- `TimelineTrack::series` (`TimelineSeries`): samples, summaries and columns read over a series track's layers (CORE-116).
- `Missing::OtherShape`: a series layer of another element or channel count than the newest gives nothing (CORE-116).
- `SeriesTrack::open_merged`, `refresh_merged`, `SeriesChains`: a series lane over a track's layers, each from its run (CORE-116).
- `SeriesLane::seams`: where one layer's samples meet another's; the GPU lanes draw a solid line there (CORE-116).
- `Timeline` draws a series track over its current layers, a run being written among them followed in place (CORE-116).
- `SampleStore::rerun_phase`, `RERUN_OFFSET`: a rerun layered over part of the phase (CORE-116).
- Gallery page Packet rows: frame v02's zooms, S8 and column widths, a click for a card (TL-99).
- `Timeline` draws packet rows with time down where the decoder gives packets, a 384 point column (TL-99).
- A click on a packet row selects it and grows its card; `Timeline::selected`, `set_selected` (TL-99).
- `WindowResponse::clicked`: what a click on the lanes hit (TL-99).
- `surface::Body::Packets` and `eventfull_timeline::packets`: packet lanes' texts and the inspector card on egui (TL-99).
- `eventfull_gpu` draws packet lanes: group bands, density bars, brackets, row ticks, error fills, the selected outline (TL-99).
- `eventfull_sample_decoders`: the samples' CAN frames as labels, categories and packets (TL-99).
- `SampleStore::with_packets` and `can::packets_run`: frame v02's CAN frames, one pair on one tick, a 64-byte frame (TL-99).
- `Decoder::packets` and `packet`, `decode::Packet`: an item as a packet with id, fields, units and bits (TL-99).
- `eventfull_view::packets`: packet rows with time down, groups by the 16 point row rule, the inspector card (TL-99).
- `LaneDef::look` (glyphs or packet rows) and `LaneDef::rows` (S8, where packet rows merge) (TL-99).
- `can::MESSAGES`, `frame_of`, `Signal`: the CAN samples' messages and signals with bits and scales (TL-99).
- `widget` bench: the 10 M frame track with time down as packet rows, held to 2 ms a column (TL-99).
- `docs/how-it-works.md`: the time model, the files of a run, the store and the rendering as built.
- `RunOptions::summary_block_bytes`: the size cap of a series' summary blocks, refused above 16 MiB (TL-98).
- Bench `widget`: `CASE=events`, `series` or `many` runs one case (TL-98).
- `Timeline::list_time`: the worker's time on the list drawn (TL-92).
- `LargeStore::events` and `phase`: large closed runs in a scratch folder, for the widget bench (TL-92).
- Bench `widget`: the timeline over a store, 10 M events, 10 h series, 100 tracks (TL-92).
- `BinCache::set_budget` and `spent`, `EventLane::bins_pending`: a lane's first bin build spread over frames (TL-94).
- `TimelineOptions::bin_build_cost`, `Timeline::bins_pending`: the worker builds bins under a budget per list (TL-94).
- `Timeline` draws series of runs being written, followed in place as their files grow (TL-92).
- `SampleStore::live_series`: a run being written with one growing series track (TL-92).
- A live run's series seal raises subscribers with `Change::Track` (CORE-113).
- `HeldRun` derefs mutably: a run being written is followed in place (CORE-113).
- `Timeline` lays out a lane group on an unmapped clock on its own axis, under its clock's comb (TL-23).
- `SampleStore::with_device_clock`: an events track on a 1 MHz clock with no map (TL-23).
- `Timeline` dims an event lane outside the hovered mark: a veil over its glyphs, its other labels faded (TL-92).
- `Surface::focus`, `surface::dimmed` and `FOCUS_DIM_ALPHA`: the items a provider draws undimmed (TL-92).
- `Timeline` draws overlay lanes: series on shared or second ranges, events as bands or rows (TL-97).
- Overlay lane heads list layer chips with values at the cursor; a click picks the layer hovered (TL-97).
- `surface::Layer` on `Surface` and `surface::paint_texts`: how a body draws among a lane's layers (TL-97).
- `SampleStore::with_more_series`: torque and speed series beside the phase, for overlay tests (TL-97).
- `Extents::merge`: two tracks' data on one value range (TL-97).
- Overlay lanes: `Entry::Track::over`, `Layout::overlays` with `OverlayDef` and `LayerRef`, hint `Over` (TRK-18).
- `lanes::add_layer` and `remove_layer`: overlay edits checked for lane group, value types and size (TRK-18).
- `TrackFacts::values` and `TrackInfo::values`: a series' element and unit (`ValueType`) (TRK-18).
- `lanes::build` hangs child and derived lanes under their parent or source, by hints and the layout (TRK-17).
- `GroupKey::Under`, `LaneDef::detach`, `Layout::nest_max`; `Entry::Track` gains `under` and `fold` (TRK-17).
- `TrackInfo::from(&TrackFacts)`, with `parent`, `source` and `hints`; `TrackInfo::new` (TRK-17).
- New crate `eventfull_gpu`: `GpuLanes` draws lane bodies on the GPU through ve_gpu, one paint callback a frame (TL-95).
- `eventfull_gpu::Instances` and `instances`: a lane body's GPU instances built on the CPU, for counts and benchmarks (TL-95).
- `surface::paint_lane`: one lane drawn on its own, its body through a provider, its texts over it (TL-95).
- `eventfull_headless::gpu_harness`: the CPU rasteriser harness with its wgpu render state (TL-95).
- `Timeline`: each event lane reads from a `BinCache` kept on the worker across frames (TL-92).
- The window: a double-click on the lanes fits the run, a right-drag along time zooms about where it started (TL-92).
- `Timeline` hover: the hovered mark's items listed in a tooltip, 16 at most (TL-92).
- `Timeline::set_decoders`: items decoded by type in the widget: labels, lone items' categories, tooltip lines (TL-92).
- `eventfull_samples::store::error_type`: the item type of the sample errors track (TL-92).
- `TimeAxis::renew`: an axis made again in place, allocating nothing without idle stretches to fold (TL-92).
- `eventfull_timeline::widget::Timeline`: the timeline over a store, lanes from its catalogue, laid out on a worker thread (TL-92).
- `TimelineOptions::worker_start`: a function run first on the timeline's worker thread, for profilers and allocation counts (TL-92).
- `eventfull_timeline::surface`: lane bodies handed to the app's `SurfaceProvider`; texts drawn over them by egui (TL-92).
- `events::paint_texts`, `series::paint_over` and `LaneContent::bodies`: a lane's texts apart from its body (TL-92).
- `eventfull_gallery`: a Store page, the timeline widget over a sample store with a run that grows (TL-92).
- `eventfull_samples::store::SampleStore`: a store with a closed run and runs being written, for widget tests (TL-92).
- `eventfull_core::TrackHints` (place, shown, size class) and `HintedTrack`; `RunWriter::hint` writes them with the track; `TrackFacts::hints` (CORE-112).
- `eventfull_store::Catalogue`: `TrackFacts` per shown track, with a version that moves only on structural changes (CORE-111).
- `Store::described` and `LiveRun::described`: a run's definitions, from its writer, its follower or its files (CORE-111).
- `eventfull_view::decode`: decoders by item type for labels, colour categories and tooltips; fallback by field name, text, hex (TL-90).
- `EventReads::open_first`: the first ordinal a later read may renumber (TL-91).
- `eventfull_view::events::BinCache`: the view cache of bins of an events track, kept across frames (TL-91).
- `eventfull_store::ChainReader::visit_samples`: a series read into the caller's buffer, each chunk's part in turn (TL-87).
- `ChunkCache::process` and `ChunkCache::set_budget`: the cache of readers outside a store, and its budget (TL-87).
- `eventfull_view::{Texts, Text, TextList}`: a lane's texts in one buffer kept across frames (TL-87).
- `series::layout_into`, `series_columns_into`, `series_visit_into`: series reads and layout into kept buffers (TL-87).
- `EventReads::without_cache`: reads that keep no chunk they parse (TL-87).
- `events::layout_into` lays an event lane out again into the lane it keeps, allocating nothing warm (TL-87).
- `EventReads::with_payload` reads an item's payload in place; `can::write_labels` and `write_labels_of` name a frame without allocating (TL-87).
- `eventfull_benchmarks`: `event-lane`, `series-lane`, `series-sweep`, `series-read` and `gpu-lanes` report allocations and bytes allocated per frame, warm and cold.
- `eventfull_benchmarks event-lane` and `series-lane`: allocations of a warm layout alone and of the store read alone, per case (TL-87).
- `LayoutOwned::drop_gone` drops lanes and group members of tracks that are gone for good; `ClockRef`, `ClockMatch` (API-2).
- Commands have a `description` and a default `key`; `nav.next_error`, `nav.previous_error`, `layout.undo` and `layout.redo` with `CommandHistory` (IX-12).
- `Selection::retain`, `ViewState::retain_items` and `ViewContext::retain_items`: the host drops selected and hovered items the store no longer holds (API-1).
- `eventfull_view::{VERSION, BUNDLE, API_HASH}`: the saved layout's wire version and bundle, checked against the source (API-2).
- `eventfull_view::arrange`: a window's parts with time across or down, lanes scrolled across, hit testing, wheel, readout (TL-85).
- `eventfull_timeline::window`: the window's chrome with time across or down, the orientation switch, lanes through `LaneContent` (TL-85).
- Gallery page Window: the window over sample lanes, time across or down, with its switches (TL-85).
- `theme::Sizes`: the marker column, head band tiers, folded group column and clock comb column with time down (TL-85).
- `Layout::arrangement`: orientation, overview place and marker column saved with a layout (S1, S11, S12) (TL-85).

### Changed

- ww_tape 0.9: a grid's overview chunks are not read as a track's items; written chunks carry level 0.
- `LargeStore::events` types its frames as `store::frame_type()` (TL-99).
- **Breaking:** run facts are `Entry` records of `Call`s; `ChainReader::facts` gives `EntryOwned` (CORE-117).
- **Breaking:** user items change by `Call`s: `UserItem::id` is an `EntryRef`; `EditIntent::call`, `into_entry`, `EntryStamp` (CORE-117).
- **Breaking:** `RunOptions::actor` is an `Actor`; `RunOptions::open` names the open (CORE-117).
- **Breaking:** `ChainRef::Events` and `Series` are `Shared` and `Stream`; `Described::id` holds the run's whole id (CORE-117).
- Run pieces carry one `RunDescribe` item where they had a run record, store notes and a manifest (CORE-117).
- **Breaking:** `series::layout`, `layout_into` and `overlay::series` take `SeriesChains`; one `ChainReader` still is one (CORE-116).
- **Breaking:** `SeriesTrack::timeline` is `stretches` (`LayerStretch`); `tick_of` takes a source, `samples_in` gives one (CORE-116).
- **Breaking:** `Widening` names the `source` of its sample (CORE-116).
- `Store::described` of a closed run opens its files once, kept with the store's opened runs (TL-98).
- Series summary blocks hold up to 64 KiB, not 2 KiB: opening a chain reads 32 times fewer entries (TL-98).
- Breaking: `TimelineOptions` gains `bin_build_cost`; build it with `..TimelineOptions::default()` (TL-94).
- Breaking: `Surface` gains `focus`; `events::paint_texts` takes `(rect, orientation)` and the focus (TL-92).
- **Breaking:** `TrackInfo` and `Entry::Track` have new fields: build a `TrackInfo` with `new` or `from` (TRK-17).
- **Breaking:** `TrackFacts`, `TrackInfo`, `Entry::Track` and `Layout` have new fields (TRK-18).
- A track drawn as a layer has no lane of its own; the widget does not paint layers yet (TRK-18).
- **Breaking:** lane bodies are drawn only by a `SurfaceProvider`; eframe's wgpu renderer is required, glow is refused (`NoWgpu`) (TL-95).
- **Breaking:** `Gallery::new` and `Gallery::with_host` take the wgpu render state (TL-95).
- `events::paint_texts` also names a dropped stretch; `series::paint_over` also writes "no data" in a restart's gap (TL-95).
- `eventfull_timeline::frame` is public, with `series::edge_bar`, `channel_colour`, `events::over_at`, `dropped_solid_end` for providers (TL-95).
- `eventfull_benchmarks gpu-lanes` times `eventfull_gpu`'s lanes headless; `event-lane`, `series-lane` build GPU instances, not egui shapes (TL-95).
- Gallery, book shots and lane-body snapshots draw lane bodies through `GpuLanes`; snapshots refreshed (TL-95).
- **Breaking:** on ww_tape 0.8.0 and current wire_weaver, shrink_wrap, ww_base: track defs use `ItemsOwned`, `GridDef`, `TrackNum`.
- **Breaking:** `default_codec` takes an `ElementDesc`; a series' element is its `ItemsOwned::Numbers` item.
- A piece file is `<seq>.wwt` from its first byte, kernel-locked: no `.partial` name, no `.lock` file.
- The window pans only on a primary-button drag; the secondary button zooms (TL-92).
- `eventfull_benchmarks` and `eventfull_selfperf`'s tests count allocations with `vhrd_egui`'s `ve_alloc_count`; `stats_alloc` left the workspace.
- Event lane labels measure each text once, and error groups of one count and flags share their texts (TL-91).
- Breaking: `events::layout_into` takes an `Option<&mut BinCache>` before the lane; pass `None` to read as before (TL-91).
- Chain readers keep parsed chunks in a `ChunkCache` shared by a run's readers; a verify reads files again (TL-87).
- **Breaking:** `SeriesLane` lists columns, points and ticks flat, named by ranges; texts live in `SeriesLane::texts` (TL-87).
- A series lane folds the store's columns per point: one column a point, the band without gaps at 2x (TL-87).
- **Breaking:** `EventLaneInput::look` lists an item's labels into `&mut Texts` (`Texts::list_str`, `list_fmt`) instead of returning `Vec<String>` (TL-87).
- **Breaking:** `Label::text` is a `Text`, read with `EventLane::text`; `GroupMark::bins` is a range, read with `EventLane::bins` (TL-87).
- **Breaking:** `count_texts`, `group_texts` and `error_texts` list into `&mut Texts`; `FlagTable::error_names` returns an iterator (TL-87).
- The store's segment walk and item scans allocate nothing (TL-87).
- `EventReads` keep parsed chunks in their reader's `ChunkCache`, shared by the run's reads; residency's RAM is what it keeps (TL-87).
- Readers of no known run keep chunks in the process' cache under a place of their own (TL-87).
- **Breaking:** `EditIntent` Move, Resize and Delete carry `read_at: ItemVersion`; a stale or gone item is refused (API-5).
- **Breaking:** `apply` takes a `CommandHistory`; `CommandEnv::step_error` and `CommandSpec` description and key are new (IX-12).
- **Breaking:** `Layout.reference` is a `ClockRef`; `GroupKey::User` has a `clock` (API-2).
- `Orientation` is a wire type, saved in a layout (TL-85).
- **Breaking:** `EventRow`, `SeriesRow`, `RowDef`, `Rows` and `Row*` types are `*Lane*`; `rows.*` command ids are `lanes.*`.

### Fixed

- Series envelope edges are a point wide again on the GPU, not a one-pixel hairline (TL-96).
- A closed run of series alone lists its tracks: `Store::described` takes their clocks from their chains (CORE-114).
- `Timeline::settle` waits until the worker is parked, past its repaint request: tests no longer race it (TL-92).
- A series column's mean no longer moves in its last bit when a pan merges its nodes differently (TL-87).

### Removed

- **Breaking:** `Fact`, `FactKind`, `Op`, `OpKind`, `OpId`, `Change`, `RunManifest`, `StoreNote::Began`: folded into `Call` and `RunDescribe` (CORE-117).
- **Breaking:** `describe::RUN_RECORD_PATH`, `MANIFEST_PATH`, `NOTE_PATH`; `JOURNAL_ENTRY_PATH` moved to `journal` (CORE-117).
- **Breaking:** `events::paint` and `series::paint`, the egui-shape lane body painters with TL-71's mesh band (TL-95).
- `Rescanned::moved` and `Rescanned::gone`: no piece is renamed any more.
- **Breaking:** `EventReads::with_budget` and `PARSED_BYTES_DEFAULT`: the reader's `ChunkCache` budget bounds parsed chunks (TL-87).
- **Breaking:** `Op::lamport` and `OpStamp::lamport` go: the user log merges in log order (CORE-63).

## [0.16.0] - 2026-11-21

### Added

- `eventfull_book_shots`: the ww_tape book's drive-hour, fault, summary-zoom and rf-minute shots at 2x, headless, checked (TL-79).
- A series row draws a complex track's I and Q apart, each in its own lane by default (TL-82).
- An envelope's band has its extremes outlined, so a short burst stands out at any zoom (TL-84).
- `eventfull_headless::cpu_harness`, the CPU-rasteriser harness the snapshot tests share (TL-79).
- `Fact` on a run's track 0 with actor and wall time: `Put`, `Withdraw`, `Abort`, `Closed`, `Recovered`; `FactRef` (CORE-104).
- `StoreNote::Began` and `InputRead::last_close` (CORE-104).
- `RunOptions::actor` and `RunOptions::wall` (`WallClock`) for the facts a writer records (CORE-104).
- `RunWriter::reopen` and `Store::reopen`: a closed run is written on, its tracks at their next ordinals (CORE-105).
- `SeriesWriter::continue_grid`; a reopened series refuses samples until told when (`Refused::NeedsTime`) (CORE-105).
- `Declared`: a close puts the definitions of each track with no data, so it keeps them over a reopen (CORE-105).
- Explain answers per column: chunks grouped where they start, each level's blocks joined per column (CORE-96).
- Explain gives memory held once per byte, per column and for the whole track, and the track's largest chunk (CORE-96).
- `ReadCounters::sums_bytes`: bytes of the sums of 128 the reads keep apart (CORE-96).
- Debug overlay styles facts, layout and memory laid out: chunk, piece and pyramid bands, memory total (TL-76).
- Command `view.debug_overlay_style`; `RowCost::stamp`, `EventRow::read`, `SeriesTrack::tick_of` (TL-76).
- Debug overlay bands painted under the lane, both orientations, with a hover readout per box (TL-76).
- `overlay::paint_lane_head`: band names and scales in the lane's head; a legend in the readout strip (TL-76).
- Theme colour `held` and sizes `overlay_*_px` for the overlay's bands (TL-76).
- Gallery Debug overlay page: style and part switches, the bands under each lane (TL-76).
- Series rows draw on a linear or a symmetric log value axis, `ValueScale`, saved per row as `RowDef::values` (TL-45).
- Log axes: decade ticks with SI prefixes, zero and negative values kept, linear within the floor (TL-45).
- A series row marks where its track's scale changes: what one count is worth before and after (TL-45).
- `ValueAxisState`: a row's scale and autoscale fit; `value_axis_control` toggles it from the row's head (TL-45).
- Value axis head: double-click fits the window, right-click menu linear, log, whole track, key L toggles (TL-45).
- Gallery Series row page: an autoranging current meter panel; each row's head is its value axis control (TL-45).

### Changed

- ww_tape at 5d71ea7: each new piece starts with the definitions of the tracks it carries (CORE-19).
- **Breaking:** an aborted run's reason is a `FactKind::Abort` fact; `eventfull_core::Abort` is removed; `Described::abort` is the reason (CORE-104).
- **Breaking:** the store journal's entry types (`JournalEntry`, `JournalKind`, `Layer`, `RunStatus`...) move from `eventfull_core` to `eventfull_store::journal` (CORE-104).
- **Breaking:** `RunWriter::close(CloseAs)` replaces `finish` and `abort`; `RunFinished` is `RunClosed`, `FinishedPiece` `ClosedPiece` (CORE-105).
- **Breaking:** `Refused::Ended` is `Refused::Closed` (CORE-105).
- **Breaking:** `RunRefused::NotFinished` goes: straighten says `Writing` or `Unclosed` (CORE-105).
- **Breaking:** recovery closes a run after a `Recovered` fact, not aborted; `RECOVERED_REASON` goes (CORE-105).
- Every close writes a `Closed` fact into each chain it closes (CORE-105).
- Pointers refuse a run a recovery closed unless `Aborted::Allow`; a straighten of one stays recovered (CORE-105).
- **Breaking:** facts are records of `facts::FACT_TRACK`, read in chain order: `ChainReader::facts`, `last_close` (CORE-105).
- **Breaking:** `Described::abort` goes: `ChainReader::last_close` gives the last session's abort reason (CORE-105).
- **Breaking:** `DescribeState::add_fact` and `describe::FACT_PATH` go; `facts::FACT_PATH` replaces the path (CORE-105).
- **Breaking:** `Change::Run { writer }` replaces `{ finished }`; `StoreSnapshot::closed` replaces `finished` (CORE-105).
- Delete and gc keep a run a writer in another process holds (`Kept::Writing`) (CORE-105).
- A run's `writer.lock` is never removed; taking it retries a moment, so a probe never refuses a writer (CORE-105).
- The run's writer lock is std's file lock (`flock`), not an `fcntl` record lock (CORE-105).
- **Breaking:** `RunFollower::closed` is no longer final: a follower walks on past a close when its run is reopened (CORE-105).
- A store follows a reopened run again (CORE-105).
- A store says a run grew though it first saw it closed (CORE-105).
- `continue_grid` on a reopened series with no sample is refused: `gap` names its first tick (CORE-105).
- A reopened chain cuts at its first write: a session that writes nothing adds no piece (CORE-105).
- Counts kept at a close answer waits while the run's files keep their stamp; `Change::Run` again on growth (CORE-105).
- The timeline re-reads any run whose files changed, closed runs too (CORE-105).
- **Breaking:** `EventReads::explain` and `SeriesReads::explain` take the columns to answer at (CORE-96).
- **Breaking:** `ChunksExplain` drops `chunks`, `bytes_listed` and `summary_blocks` (`SummaryBlocks`); gains `groups`, `levels` and more (CORE-96).
- **Breaking:** `EXPLAIN_CHUNKS_MAX` is gone, `EXPLAIN_COLUMNS_MAX` bounds the columns (CORE-96).
- **Breaking:** `ChunkFacts` gains `held_bytes` and `sums_bytes` (CORE-96).
- **Breaking:** `OverlaySettings`, `RowCost`, `EventRow`, `RowOverlay` and `OverlayInput` gain fields (TL-76).
- **Breaking:** `CommandArg` and `ArgKind` gain `OverlayStyle` (TL-76).
- **Breaking:** a series row draws every stretch on one value axis; a rescale no longer gets its own range (TL-45).
- **Breaking:** `SeriesRowInput` gains `value`; `SeriesRow::pills` and `Pill` give way to `rescales` (TL-45).
- **Breaking:** `SeriesTrack::range_of` is `SeriesTrack::axis`; `ValueMap::new` takes a `ValueAxis`; `Widening` holds axes (TL-45).
- **Breaking:** `eventfull_datagen::series::Stretch::start_s` is an `Option`: none continues the grid at a new scale (TL-45).
- `SeriesTrack::channels` counts values drawn: a complex channel counts 2, its I and Q (TL-82).
- **Breaking:** `Segment::Entries` gains `flags`, 0 for a track whose definition has none (TL-80).
- `EventReads` keeps a bit per chunk held, so an explain walks only the chunks held (CORE-96).

### Fixed

- The ruler head names the first wall label's time in full, smaller or wrapped where narrow, never cut (TL-47).
- An envelope's band no longer shows light stripes where its columns overlap, at 2 pixels a point (TL-83).
- A track without flags read from directory entries is no longer labelled "flags unread" (TL-80).
- A prefix read of a lone tape, one piece without a piece head, reads it by its index (CORE-110).
- A fresh open of a memory run keeps the definition of a track whose chunks were all dropped (CORE-103).
- A refresh whose new leaf nodes fail to read no longer keeps an events directory without them (CORE-97).
- An events read whose item tree fails to read no longer keeps the directory without leaf nodes (CORE-79).

## [0.15.0] - 2026-11-21

### Added

- `eventfull_store::ReadTimes`: time in piece file reads and parses, counted while a `count_read_times` guard lives (CORE-95).
- Gallery: Self-performance switch recording into a run in memory, `self_perf_bound_mib` setting; Live page showing the lanes (TL-69).
- `ChainReader::refresh` reads only what a growing chain added; a failed refresh leaves its reader unchanged (CORE-97).
- `PieceSources::rescan` finds renamed and new piece files; `PieceFiles::in_dir` looks at the next piece names (CORE-97).
- `RunWriter::create_in_memory`: a run kept in memory, its oldest pieces and their state dropped past a byte bound (CORE-98).
- `RunWriter::memory_held`, `memory_first_tick`, `memory_chain`: what a memory run holds, dropped, and a reader's sources (CORE-98).
- `LiveRun::group_sums`, `ChainReader::group_sums`, `LiveEvents::held_bytes`: memory a reader holds (TL-69).
- `eventfull_selfperf`: frame, store, memory and ingest series and hitch events pushed into a run the app lends it (TL-69).
- `eventfull_benchmarks selfperf`: the recorder's time and bytes per frame, and the cost of showing its lanes (TL-69).
- `ChainReader::refresh` drops a memory run's dropped pieces in place, also when behind its whole chain (CORE-98).
- `PieceSources::first`, `Rescanned::dropped`: sources numbered from the first held; `MemoryChain` source `i` is piece `i` (CORE-98).
- `StoreError::NoLongerHeld`: a read through an old live snapshot of a chunk its run's bound dropped (CORE-98).
- `Dropped`, `TrackSnapshot::dropped`, `ChainReader::dropped`, `EventCount::dropped`, `ChunksExplain::dropped`: what a memory run dropped (CORE-98).
- `Dropped::last_tick_dropped`: the start of a track's last dropped item, where its dropped stretch ends (CORE-98).
- `VerdictTable::cells_held`, `LiveRun::verdict_cells`, `ChainReader::verdict_cells`: verdict cells held (CORE-98).
- `MEMORY_BYTES_MIN`, `MEMORY_PIECE_BYTES_MAX`: a memory run's smallest bound and largest piece, both 1 MiB (CORE-98).
- `refused_late_items` on `LiveTrack`, `TrackSnapshot`, `RunFinished`: late items a memory run refused (CORE-98).
- `eventfull_benchmarks memory-run`: a memory run's follow at a drop, a cut and else, and its peak resident set (CORE-98).
- `RunWriter::clock_number`, `next_track_number`: a producer joining a run finds its clock and a free track number (CORE-101).
- Event and series lanes mark what a memory run dropped up to its last item, hatched and counted (TL-78).
- `EventReads::dropped`, `LiveSeries::in_memory`, `second_without_events`: a track's dropped items; live sample runs in memory (TL-78).
- `SamplesRead::chunks_visited`: the chunks a samples read looked at, those holding its range (CORE-97).

### Changed

- **Breaking:** `RunWriter::dir()` and `RunFinished::dir` are `Option<RunDir>`, None in memory; use `RunWriter::id()`, `RunFinished::id` (CORE-98).
- **Breaking:** `FinishedPiece::path` is `Option<PathBuf>`; `PieceLoc::dir` is `PieceLoc::home`, a `PieceHome` (CORE-98).
- **Breaking:** `StoreError::Write` wraps `SinkError` (file or memory); journal writes fail as `StoreError::Journal` (CORE-98).
- **Breaking:** `ChainReader::chunks` returns `&Held<ChunkRef>`, `ChainReader::pieces` `&Numbered<PieceAt>`, numbered from the first held (CORE-98).
- **Breaking:** new variants `StoreError::Journal`, `NoLongerHeld`, `Refused::LateInMemory`, `MemoryBoundTooSmall`; matches need arms (CORE-98).
- **Breaking:** new public fields `Rescanned::dropped`, `RunFinished::{id, refused_late_items}`, `EventCount::dropped`, `ChunksExplain::dropped` (CORE-98).
- A memory run keeps no live log and no checkpoint index blocks; its live snapshots drop dropped pieces' chunks (CORE-98).
- `SeriesWriter::gap` before the first sample moves the track's first tick instead of being refused (CORE-101).
- **Breaking:** `EventRow` and `SeriesRow` have a `dropped` field; struct literals add `dropped: None` (TL-78).

### Fixed

- Following a series lane of a run in a folder no longer slows as the run grows (CORE-97).

## [0.14.0] - 2026-11-21

### Added

- `Sizes::corner_small_px`, the corner radius of an event group (TL-59).
- The gallery's overlay page says why a greyed-out overlay part is off (TL-68).

### Changed

- **Breaking:** `MediaRef::size` is `size_bytes`; the wire bytes are unchanged (CORE-63).
- **Breaking:** `RunReader::open_with` borrows its open-file set: pass `&Arc<OpenFiles>` (CORE-19).
- **Breaking:** `RunRecordOwned::run_id` and `run_id_noted` are `eventfull_store::run_id` and `run_id_noted`; eventfull_core drops sha2 (CORE-63).
- **Breaking:** `rust-version` is 1.99, the oldest Rust that builds the workspace and its dependencies.
- rustix 1.1.6, tokio 1.54.1 and clipboard-win 5.4.3, past RUSTSEC-2026-0486, RUSTSEC-2026-0386 and a yanked release.
- `Store` and `SourceProofs` debug output ends in `, ..` for the fields it leaves out (CORE-19).
- ww_tape at 1d9180d: a piece may close more than once; runs still close once and stay closed (CORE-72).
- **Breaking:** `RunFinished::state` is `close`, a ww_tape `CloseReason`: `Closed` for a finished run (CORE-72).
- **Breaking:** `ChainReader::finish_state` is `end`, a ww_tape `ChainEnd`; `RunFollower::finish` is `closed` (CORE-72).
- **Breaking:** `FinishedPiece::piece` is ww_tape's `Closed`, as `Finished` was renamed there (CORE-72).

### Fixed

- The sample cache is keyed by the store writer's output: runs from an older ww_tape format are never reused (BUILD-5).

## [0.13.0] - 2026-11-20

### Removed

- **Breaking:** crate `eventfull_legacy` (`Track`, segmentation, repeats, generator, `Ty`); use `eventfull_store`, `eventfull_time`, `eventfull_datagen` (CORE-1).
- **Breaking:** `TimelineView`, `TimelineOptions`, `TooltipDecoder`, `EventDecoder`, `Colorizer`, `GenericTrackFlags`; no replacement until the store widget (TL-1).
- **Breaking:** IOWeaver and RockFace both must port to the store before taking this version (TL-1).

## [0.12.44] - 2026-11-20

### Added

- `Subscription::poll_changed` and `poll_items` wait for changes and item counts on any executor, with typed answers (CORE-92).
- An item wait wakes only at its count, its run's close, its writer's drop or the store going (CORE-92).
- A push below every count waited on its track costs three atomic loads; polls read no file (CORE-92).
- `eventfull_benchmarks blocking` times a push with 0, 1 and 1000 item waits on its track (CORE-92).
- Crate `eventfull_async`: cancel-safe futures and a stream over a subscription, no runtime (CORE-92).
- `LiveTrack::counts`: a live events track's sealed, stable and durable item counts (CORE-92).

### Fixed

- A push no longer pays for every idle subscriber: a raise with every flag raised costs one atomic load (CORE-93).

## [0.12.43] - 2026-11-20

### Added

- `ruler::head_need`: a ruler head's least length along the axis for its name and longest prefix (TL-77).

### Fixed

- Ruler heads cut a prefix or clock name only where it is wider than the cell; the gallery's heads grow to fit (TL-77).

## [0.12.42] - 2026-11-20

### Changed

- Debug overlay draws no text over the row: facts in a one-line readout strip beside it, labels on hover (TL-68).

## [0.12.41] - 2026-11-20

### Added

- `eventfull_benchmarks gpu-rows`: rows drawn through egui shapes, an egui mesh and wgpu directly, timed and compared (TL-66).
- `gpu-rows` dense event scenes, up to 200 lanes of 1000 shapes, and an event mesh path (TL-66).

### Changed

- `ValueMap`'s fields are private: `range()`, `bounds()`, `across_lo()`, `across_hi()` read them (TL-67).
- The series row draws an envelope's band as one mesh at every scale: same picture, a row's frame 4.4 to 2.0 ms (TL-71).
- `eventfull_benchmarks series-row` and `event-row` time the painter and tessellation too, against the row budgets (TL-65, TL-71).

### Fixed

- A flat stretch of a series lane draws its one-pixel envelope columns, which rounding to pixels dropped (TL-70).
- Snapshot tests render on a CPU rasteriser on every PC, never on the GPU, so they pass alike everywhere (TL-75).
- `ValueMap::across` parses the range's bounds once, not per call: a series row's shapes 3.6 to 0.44 ms (TL-67).

## [0.12.40] - 2026-11-19

### Added

- `RunWriter::open_input` and `InputReader`: a run reads its inputs by ordinal, up to their final items by default (CORE-87).
- `RunOptions::lineage`: an `InputCheckpoint` per reader at piece cuts, every 64 source chunks, every 10 s and at the finish (CORE-87).
- `run_lineage`: each reader's checkpoints, how far reads are covered, and whether reads after the last are known (CORE-87).
- `LineageOff` in a run's describe set: a run that read inputs without its lineage says so (CORE-87).
- `Store::read_by`: the runs whose lineage names a run's track as read, by id or alias; declared-only runs apart (CORE-87).
- `Store::verify_lineage`: each checkpoint checked against its source, stated equal by its index or proven by its bytes (CORE-87).
- `RunWriter::open_input` refuses a source track with an owner: `InputRefused::ForeignOwner` (CORE-87).
- `Store::claim` and `claim_record`: the run claiming an id or a target's record; `Claim::Ambiguous` lists claimants and counts all (CORE-87).
- `run_lineage` reads its track a chunk at a time and names `LineageFault`s; `ReadsAfter::Damaged` (CORE-87).
- A run record with more than `ALIASES_MAX` aliases is refused: `RunRefused::AliasesAboveMax` (CORE-87).

### Changed

- `InputCheckpoint`: a reader number, `RangeHashed` (stated and read chunks), the tail, the source's late count, `at_finish` (CORE-87).
- `Store::context_at` resolves a target through run aliases and every run the store's journal knows (CORE-53).
- Lineage folds a source's chunks over the unit hashes stated at seal, in memory: no piece reopened (CORE-87).

### Fixed

- A track with a relation not built yet (index only) is refused when added, no longer at the next flush (CORE-88).

## [0.12.39] - 2026-11-19

### Added

- `RulerLayout::prefix_full`: the first wall label in full, what the head's prefix stands for (TL-72).
- `eventfull_samples::StoredEvents`: an events run written and read through one store, its chunks unread until checked (BUILD-5).

### Changed

- An unread or unknown hatch leans across a hatched group's own lines, so the two read apart (TL-74).
- **Breaking:** `ruler::show_head` takes a painter and the style to set; `paint_head` draws no style switch (TL-73).
- **Breaking:** `paint_head`, `paint_clock_head` and `events::paint` return the texts they cut, for `cut::show` (TL-72).

### Fixed

- Cut ruler, row and event texts show their full form on hover (TL-72).
- The gallery's row pages' ruler style switch works (TL-73).
- An over-full group's chevron stays at the middle of the whole group while a pan cuts it (S31).
- Hatched glyphs cover whole pixels, so event rows look the same on GPU and software renderers (TL-74).
- A hatch moves with its glyph while the lane's edge cuts it (TL-74).

## [0.12.38] - 2026-11-19

### Changed

- Built on ww_tape c0357b6 (core split M1): summaries come from ww_tape_summary; `CodecError::Summary` holds its `BuildError` (CORE-19).
- A summary block that doesn't read as its track declares is `CodecError::SummaryBlock` (CORE-19).

## [0.12.37] - 2026-11-19

### Added

- `eventfull_benchmarks blocking`: p50 to max of every push, read and wake, seals and syncs included (CORE-92).

## [0.12.36] - 2026-11-19

### Added

- `EventsWriter::push_related`: one value per stored relation of the track, kept in chunks and the live log (CORE-53).
- A monotone relation's value is refused against both neighbours at the item's place: `ItemRule::RelationDecrease`, naming the `Neighbour` (CORE-53).
- `Relations`: lookups by relation value over a run and its backfill run, `Store::read_relations` (CORE-53).
- Lookups name items as reads do: `ItemRef` for sealed chunks, provisional for open items; `ProvisionalItem::seen_ordinal` (CORE-53).
- `ChunkLoc` and `ChunkRef` carry the chunk's range and relation break from its index entry (CORE-53).
- `ChunkLoc::values`: each stored relation's bounds per chunk, from the seal; lookups skip chunks outside the asked values (CORE-53).
- `read::target_run` and `TARGET_RUN_LEN`: the run bytes a relation target names, the run record's hash (CORE-53).
- `Store::context_at`: the state each `context` relation of a track names, at a tick; `Refused::AmbiguousTarget` for a shared record (CORE-53).
- `EventReads::enclosing` and `Relations::enclosing`: the item enclosing a span, late items included (CORE-53).
- `RunWriter::recover_with` and `Store::recover_with` with `Breaks::Accept`: recover past a damaged last chunk's relation values (CORE-53).

### Changed

- `EventsWriter::push` is refused on a track with stored relation values: `ItemRule::RelationValues` (CORE-53).
- A backfill run's copy of a track keeps its relations without the monotone rule and the range index (CORE-53).
- Recovery refuses a track whose newest monotone relation values don't read: `Refused::RelationUnread` (CORE-53).

## [0.12.35] - 2026-11-19

### Added

- `EventReads::explain`, `SeriesReads::explain`: a range's chunks, states, codecs and bad stretches, reading nothing (CORE-94).
- `ChunksExplain::unread_stretches`, `Stretch::stretches`: stretches past the list are counted and joined in one (CORE-94).
- `EventReads::counters`, `Answered`: read counters per frame and the store level that answered a segment or column (CORE-94).
- `eventfull_view::overlay`: the debug overlay's layout from a row and the store's explain; off by default, parts switch separately (TL-68).
- `eventfull_timeline::overlay`: the debug overlay's painter, both orientations; snapshots `overlay_*` (TL-68).
- `SeriesTrack::samples_in`, `overlay::events`, `overlay::series`: a row's overlay, asking the store only when on (TL-68).
- The gallery's Debug overlay page: frame 2 and frame 4's rows with the overlay, each part switched alone (TL-68).
- `Layout::overlay` and command `view.debug_overlay`: the debug overlay is a view setting saved with the layout (TL-68).
- `EventRow::cells` and `answered` (built when `EventRowInput::explain`), `SeriesRow::column_samples` and `answered`: a row's grid and levels (TL-68).

### Changed

- `EventReads::parses` counts every block fetched to check, a failed one too (CORE-94).
- Saved layout (wire w0.0) gains `overlay`, a new field on the wire (TL-68).
- **Breaking:** `EventRowInput` gains `explain`; callers set it false unless they draw the debug overlay (TL-68).

## [0.12.34] - 2026-11-19

### Added

- `RepeatFinder::steps`: the finder's work in steps; tests bound it instead of wall time (CORE-7).

## [0.12.33] - 2026-11-19

### Changed

- Docs: series columns keep infinities and NaN as the nodes do; `Change::Track` may come for an empty track (CORE-50).

## [0.12.32] - 2026-11-19

### Added

- `eventfull_samples::LiveEvents`: an events track read while it is written, for rows over a run still growing (BUILD-5).
- `RulerLayout::wall_level`, the rung the wall labels step by (TL-64).
- `eventfull_timeline::events`: the event row's painter, both orientations; frame 2 snapshots (TL-42, TL-44).
- The gallery's Event row page: frame 2's five zooms and the glyph board, with glyph, label and row switches (TL-42).
- `eventfull_datagen::can::busy`: a busy CAN bus streamed without end, for runs of millions of frames (BUILD-5).
- `eventfull_benchmarks event-row`: an event row of 10 M CAN frames laid out at five zooms (TL-65).
- `eventfull_view::events`: an event row's layout from one segments read a frame; error groups named by their flag bits (TL-42, TL-43).
- `eventfull_samples`: seeded runs written to a store, frame 2's CAN run, its frame names and flag bit names (BUILD-5).
- `eventfull_samples::can::busy_run`: a busy bus run cached by its parameters, streamed in once (BUILD-5).

### Changed

- Event row: the decoder gives labels only, asked where a label fits; colour categories come from flag bits (TL-43).
- Event row on the store's overview segments, blocks counted whole; unread flags hatched, "?" (TL-65).
- `eventfull_benchmarks event-row` sweeps 1 to 50 000 items a point over 120 M frames (TL-65).
- `RowDef` keeps an event row's group glyph (OQ1); struct literals need the field (API-2).
- Event group heights rise every decade up to `CountScale` (S31, default 10^6); `RowDef::scale`, `EventRowInput::scale` added (TL-42).
- Event groups never cross a cell of the item tree; `Mark::reach`, `Label::reach`, `GroupMark::over` added, `beyond` removed (TL-42).

### Fixed

- The ruler's labelled level no longer flips while panning; it follows from the scale and the room (TL-64).
- An event group's histogram bars use the fixed log scale of counts, so a pan never changes them (TL-42).
- An event row past its read bound still marks its errors, from one summary per block of items (TL-42).
- Panning an event row never changes a group's count, flags, bars or label; cut groups count whole (TL-42).
- Event glyphs and labels lie inside the row in the layout, cut at its edges as drawn (TL-42).
- An event group counted from chunks no read checked is hatched and labelled "unchecked"; `Mark::unread`, `Checked` (TL-65).

## [0.12.31] - 2026-11-19

### Added

- `SeriesColumns::nodes`: nodes a columns read folds; bench `series-sweep` times it over every octave of window (CORE-50).

### Changed

- Series columns fold merged groups of 2 to 8 nodes kept per block: warm reads under 0.3 ms at any zoom (CORE-50).

## [0.12.30] - 2026-11-19

### Added

- Sums of 128-item blocks kept apart from chunk bodies: zoomed-in cuts read no chunk beyond the cache (CORE-91).
- `VerdictTable::group_sums`, `GroupSumsStats` and `GROUP_SUMS_BYTES_MAX`: what that store holds (CORE-91).
- `StoreOptions::group_sums_bytes_max` bounds that store; `Store::group_sums` shows it beside the chunk cache (CORE-91).

## [0.12.29] - 2026-11-19

### Changed

- Built on ww_tape 0019463: a piece file that won't open or read is `StoreError::Read` holding `FsError` (CORE-19).
- Off unix a reader reopens each kept piece file at a look: no file identity tells a replaced one (CORE-19).

## [0.12.28] - 2026-11-19

### Added

- `eventfull_datagen::can`: seeded CAN traffic with ids, data, warnings and errors; frame 2's 120 s run (BUILD-5).
- The gallery's Series row page: frame 4's four panels, with a channels switch; each panel pans and zooms (TL-45).
- `eventfull_samples`: seeded runs written to a store: frame 2's CAN run and frame names, frame 4's series on any clock (BUILD-5).
- `eventfull_view::series`: a series row's layout: summary envelopes, sample lines with dots, restarts, rescale pills, lanes (TL-45).
- `eventfull_datagen::series`: frame 4's phase currents and microphone level as stretches; any block of a long run (BUILD-5).
- `SeriesWriter::restart(tick, scale)`: a new stretch after a gap at another scale, in one step (CORE-36).
- `eventfull_timeline::series`: the series row's painter and value axis, both orientations; frame 4 snapshots (TL-45).
- `eventfull_benchmarks series-row`: a series row over 10 h of three 48 kHz channels at five zooms (TL-45).
- `SeriesTrack::refresh` and `RangeRule`: a growing track's range widens with a mark, or stays fixed (TL-45).
- Series rows give the value at the cursor: the sample on its tick, or both neighbours marked as between (TL-45).

### Changed

- `RowDef` keeps a row's channels and range rule; struct literals need the two fields (API-2).

### Fixed

- Sample runs are written once into a shared cache and opened read-only, so test processes no longer leak them (BUILD-5).
- A series row's columns are fixed sets of samples, so a pan never changes an envelope (TL-45).
- Series columns folded from samples lie on the store's grid: a pan at any scale moves whole columns (TL-45).
- Zoomed out, a series row draws the store's columns, a power of two samples wide, read in one call (TL-45).
- Series rows leave NaN and infinite samples out of envelopes, lines and ranges; they are counted and marked (TL-45).
- A series lane clips what it draws; samples past its range are marked at its edge, never drawn in another lane (TL-45).

## [0.12.27] - 2026-11-19

### Changed

- `EventCount` says lost ordinals apart (`lost`, `lost_stretches`, `lost_spans`, `lost_at_ends`) and `tail_damage`; no longer `Copy` (CORE-86).
- A follower's count names damage after a track's last chunk, as a file reader's does (CORE-89).
- `Damage` names a chunk's items (`ordinals`); breaking: construct it with `Damage::new` (CORE-86).

## [0.12.26] - 2026-11-19

### Added

- `ChunkLoc::unit`: a sealed events chunk's unit hash as its writer stated it in the index (CORE-19).

### Changed

- Built on ww_tape b3b6172 (core split S2, C1): file types come from ww_tape_fs; `StoreError::Write` holds its `FsError` (CORE-19).
- A piece file recovery or a follower can't open or read is `StoreError::Read` holding `FsError`, with its path (CORE-19).

## [0.12.25] - 2026-11-19

### Added

- `Segments::items_decoded`: the items a segments cut decoded, only under blocks of 16 items (CORE-81).

### Changed

- `EventReads::segments` cuts below leaf blocks from chunk sums of 128 and 16 items, under 1 ms at 2000 columns (CORE-81).
- The chunk cache counts the block sums a parsed chunk keeps, about 2.3 bytes an item (CORE-81).

### Fixed

- Zoomed out, segments over a salvaged chunk read no other chunk and agree with the count (CORE-81).

## [0.12.24] - 2026-11-19

### Changed

- Built on ww_tape 2bfdd07 (core split S1): `StoreError::Write` holds `WriteError<FsError>` (CORE-19).
- `RunFinished::events` and `series` list `FinishedPiece`: the piece's path and ww_tape's `Finished` (CORE-19).
- Each piece being written keeps its lock file `NAME.lock` open beside it: two descriptors per piece (CORE-19).
- ww_tape's sync, checkpoint and cut intervals run on the live log's clock, `LiveClock::Manual` included (CORE-19).

### Fixed

- Reads of the open chunk's items are twice as fast again: their path is inlined (CORE-82).
- A piece's lock file never changes a run's stamp: a timeline keeps its reader of an unchanged run (CORE-19).
- Journal compaction removes the lock files stopped sessions left beside their journals (CORE-19).

## [0.12.23] - 2026-11-19

### Added

- `EventsOptions::window` and `RunWriter::add_events_track_with`: a reorder window per events track (CORE-85).
- `TrackSnapshot::stable_items`: items whose ordinals are final, sealed or open (CORE-85).
- `TrackSnapshot::durable_items`: stable items also in the files, kept by a crash of the writer (CORE-85).
- Late items counted per track: `TrackSnapshot::late_items`, `RunFinished::late_items` (CORE-85).
- `REORDER_WINDOW_MAX` (4096): a larger window is refused, `Refused::WindowAboveMax` (CORE-85).

### Changed

- An item starting before the newest final item is late, though its chunk is open: W places, not a chunk (CORE-85).
- A state track's put before its newest stays in the run and is counted late (CORE-85).

### Fixed

- `eventfull_store` builds on its own again: its writer lock needs rustix's `std` feature (CORE-84).

## [0.12.22] - 2026-11-19

### Added

- `SeriesReads::columns` and `ChainReader::series_columns` fold summary nodes into columns on the level's node grid (CORE-50).
- `SeriesReads::visit` hands out summary nodes as `NodeView`, borrowed, no allocation per node (CORE-50).

### Changed

- Readers keep series summary blocks decoded, up to `SERIES_BLOCKS_KEPT`: repeated summary reads read no file (CORE-50).
- Series summary blocks have verdicts in the run root's table; `SeriesReads::verify` checks them too (CORE-50).

## [0.12.21] - 2026-11-19

### Fixed

- A run's writer lock is the process's, not a descriptor's. A child forked while a writer lived no longer keeps a
  recovery or a straighten from taking the run after the writer is dropped (CORE-84).

## [0.12.20] - 2026-11-19

### Added

- `EventReads::pieces_taken`, `EventReads::checks` and `Segments::visits` count and show what summaries and cuts take (CORE-81).

### Changed

- `EventReads::segments` cuts on ordinal-aligned blocks and answers zoomed out from block summaries, reading no chunk (CORE-81).
- Segments are often narrower than the window; strict end segments are clipped to the range (CORE-81).
- Overview segments zoomed out read no chunk: whole blocks, the end ones reaching past the range (CORE-81).
- Overview segments zoomed in read only the range's chunks, items reaching in included, and cut like strict (CORE-81).
- **Breaking:** `Segment::flags` returns `Option<u32>`; new `Segment::Entries` gives unread chunks without leaf nodes (CORE-81).
- Segments find the items reaching into the range lazily, without collecting them first (CORE-81).
- `EventReads::node` takes summaries of aligned blocks: at most two per size, not every leaf node (CORE-81).

## [0.12.19] - 2026-11-19

### Added

- `InputCheckpoint` and `OpenRead`: an input of a run read up to a point, with the range hash of the chunks read (CORE-83).
- `RunRecord::aliases`: the ids a copied run had; older records read with none (CORE-83).

### Changed

- `RunRecordOwned` gains `aliases`: callers that build one add `aliases: Vec::new()` (CORE-83).
- The run id of a deterministic rerun may change once at this version. A record with no aliases encodes to other
  bytes where the empty list doesn't fit its last byte's padding.
- The store's test record's run id goes from `84b97220..` to `55ebbd7a..`; runs of the old ww_tape layout don't read
  anyway (CORE-83).

## [0.12.18] - 2026-11-19

### Added

- `ChainReader::verify_pieces`: the first source with a finished piece that doesn't verify (CORE-81).
- `RunRefused::OtherLayout` and `Refused::OtherLayout`: a run or piece of ww_tape's layout before its format change
  (CORE-81).

### Changed

- eventfull_store takes ww_tape 046e724 (its format change, still format 1). `TrackDefOwned` gains `owner` and
  `relations`, written as zeros and none: callers (IOWeaver, RockFace) that build one add `owner: [0; 32],
  relations: Vec::new()` (CORE-81).
- A straighten verifies every finished piece first (content hash, index against the walk): one that doesn't is
  `RunRefused::NotWhole` (CORE-81).
- Runs written by v0.12.17 and earlier no longer read: refused as `RunRefused::OtherLayout`; regenerate them (CORE-81).
- A salvage read of two good blocks of one seq with other bytes takes neither and marks both as damage (CORE-81).
- The journal is locked by ww_tape's per-file writer lock, no longer by a lock of the store's own (CORE-81).

## [0.12.17] - 2026-11-18

### Changed

- The gallery's Ruler page is a ladder of twelve rulers, simplest to drifting clocks, with fold and drift knobs (TL-47).
- Ruler labels and landmarks fade with their distance from the ends and from taken room; nothing pops while panning (TL-47).
- Folds close in proportion to their idle stretch in view, so the scale beside a fold never jumps (TL-50).
- A device comb keeps one tick level across map segments and shows only real jumps; `ClockComb::rates` (TL-47).
- The ruler has its own size, `RulerSize` 85 to 150 %, apart from the app zoom (S30, TL-47).
- `TimeAxis::with_folds` takes `FoldOptions`; `LabelFit::new` adds `fade_px`; ruler outputs carry an `alpha` (TL-47, TL-50).

### Fixed

- A vertical cursor flag rewritten past the edge label's prefix no longer covers a landmark (TL-47).
- Device comb and offset labels pick their level from their longest text, not one near zero (TL-47).

## [0.12.16] - 2026-11-18

### Added

- `EventReads::residency` and `SeriesReads::residency`: per column, chunks in RAM, on disk, unread or damaged (CORE-80).
- `ResidencyVersion`, `ChunkCache::changes`: a view asks again only when what residency depends on changed (CORE-80).
- `PieceSources::in_memory`, provided, false: pieces whose bytes are in memory read as in RAM (CORE-80).

## [0.12.15] - 2026-11-18

### Added

- `eventfull_view::TimeAxis`: true-time pieces and folded idle stretches along an undirected axis; `IdleMode` in `ViewState` (TL-50).
- `eventfull_view::ruler`: the ruler's layout in three styles, exact to each clock's tick, UTC dates above a day (TL-47).
- `eventfull_benchmarks ruler`: times the ruler's layout per frame against its 0.2 ms budget (TL-47).
- `ViewState::offset_reference`: offsets from the cursor else the window start, always the window start, or a pinned tick (S26, TL-47).
- `eventfull_timeline::ruler`: the ruler's painter in both orientations, the A B C switch, the second clock's comb (TL-47).
- `eventfull_view::Spans`: idle and data stretches sorted and apart, found by bisection each frame (TL-50).
- `ruler::DateStyle` (S29): dates read "18 Nov 2026" by default, ISO 8601 as the other value (TL-47).
- Gallery page Ruler: the ruler live with its switches, pan, zoom, cursor, selection, idle and device comb (TL-47).

### Changed

- The ruler's cursor flag shows the tick exactly, two lines vertically; "~" only where the decimal does not end (TL-47).
- The selection's Δ is exact (`fmt_dur_exact`), its rate four significant digits (TL-47).
- The edge label names the tick the window starts in, marked by a bracket; every ruler gets a wall label (TL-47).
- Long years and hours group their digits by three (TL-47).
- The ruler's calendar steps 2, 5, 10 and 15 days between a day and a month (TL-47).
- Folds never draw the true time left more than 8 times as wide (`FOLD_STRETCH_MAX`) (TL-50).
- `theme::Sizes::ruler_down`: 160, 150 and 76 points, the vertical design's widths (TL-59).

## [0.12.14] - 2026-11-18

### Added

- `SeriesReads` and `ChainReader::series_reads`: a series track's samples, summaries and `verify` by chunk verdicts (CORE-79).
- `SummaryRead::unread`: chunks under the nodes no read checked yet; breaks struct literals (CORE-79).

### Changed

- Series samples go through the one chunk check; summaries judge their range's chunks as samples do (CORE-79).
- Summary nodes over a chunk found bad or salvaged are left out, their part uncovered (CORE-79).
- A series overview reads no chunk; strict and verify build the timeline to their range's end (CORE-79).
- Timeline refusals and bad series heads become `Failed` verdicts once a read finds them (CORE-79).

### Fixed

- A salvaging summary no longer gives nodes over samples no chunk holds (CORE-79).

## [0.12.13] - 2026-11-18

### Changed

- Gallery zoom switch: 100 %, 125 %, 150 %, 200 % of the display's native scale, pixels per point beside it (TL-63).
- Gallery frame-time readout refreshes 10 times a second, was every 0.5 s (TL-63).

### Fixed

- Gallery no longer starts at 4 px/pt on a HiDPI display; the first frame has the saved zoom (TL-63).

## [0.12.12] - 2026-11-18

### Added

- Gallery top bar: the build badge, version, SHA and debug or release, from `ve_basics` (TL-63).

### Changed

- Gallery frame-time readout keeps its width: fixed-width fields, refreshed every 0.5 s, each number named (TL-63).

### Fixed

- Gallery Theme page: the 1 px checkerboard draws its ink cells at every scale; before, egui dropped them (TL-63).

## [0.12.11] - 2026-11-18

### Added

- `eventfull-gallery` (`just gallery`): the new UI elements live in a native window, under theme, orientation and scale switches (TL-63).
- `eventfull_timeline::theme::board`: the theme's swatch board as a function, for the gallery and the theme test (TL-59).

## [0.12.10] - 2026-11-18

### Added

- `VerdictTable`, `Verdict`, `ChunkVerdict`, `Backing` and `Store::verdicts`: chunk verdicts, one table per run root and process (CORE-79).
- `eventfull_core::ChunkVerdictRecord` and `ChunkVerdictKind`: a verdict as a record for an application's own track (CORE-79).
- `Verdict::Failed`: a chunk failed its check and no salvaging read tried it yet (CORE-79).
- `EventCount`: what `EventReads::count` found, its items and the chunks counted unread (CORE-79).
- `LeafNode`, `LEAF_ITEMS` and `EventReads::leaf_edge`: level-0 item tree nodes in the chunk directory (CORE-79).
- `ChunkChecks` (`Overview` default, `Strict`) and `EventReads::with_checks`: what `node` checks before using leaf nodes (CORE-79).
- `EventReads::verify` and `Verified`: read a range of chunks again now, intact ones too, keeping nothing parsed (CORE-79).
- `Refused::EntriesDiffer`: a reader whose index says other things of a chunk than another reader's (CORE-79).
- `VerdictTable::forget`, public: an application that restored a run's files byte for byte drops their verdicts (CORE-79).
- `EventSummary::unread` and `Segment::Group::unread`: chunks taken from leaf nodes unchecked; breaks struct literals (CORE-79).

### Changed

- Every chunk read goes through one check, head against index entry included, recording into the store's table (CORE-79).
- A query says of a chunk only what reads found; found damage shows at every zoom and reader (CORE-79).
- A damaged chunk stays damaged; its bytes stay as they are: never repaired, rewritten, truncated or dropped (CORE-79).
- A copy failing its check is dropped and its piece read again; an unmade read is no damage (CORE-79).
- `EventReads::node` takes whole leaf nodes from the directory, reading chunks only outside them (CORE-79).
- `EventReads::segments` asks each run's node once and reads no chunk past its range (CORE-79).
- Reads answer from a chunk's verdict and their mode alone, whatever order reads came in (CORE-79).
- An overview counts unread every chunk no read checked, a chunk this process wrote too (CORE-79).
- Stores and Prefix readers of one run root share its verdict table, kept for the process's life (CORE-79).
- `RunReader::open` in Prefix and `RunFollower::new` use their run root's verdicts; salvaging readers keep their own (CORE-79).
- Deleting, collecting or straightening a run, or making its folder again, drops its verdicts (CORE-79).
- `EventReads::count` returns `EventCount` and gives known damage like `node`; breaks callers using its `u64` (CORE-79).
- Iterators look at a held chunk's verdict before each item, `scan` each batch, the cursor every 128 items (CORE-79).
- Verdicts belong to the piece files read: replaced or rewritten files start unverified; open stale files close (CORE-79).
- Only an unfinished piece may grow within a generation: a finished piece of another size starts unverified (CORE-79).
- A run root's verdict table goes once its path names another folder or none (CORE-79).
- `EventReads::verify` over a snapshot leaves the chunk cache as it was (CORE-79).
- `items()` and column reads no longer build the chunk directory's leaf nodes (CORE-79).

### Fixed

- A chain reader keeps a chunk directory that failed, not making it again at each read (CORE-79).

## [0.12.9] - 2026-11-18

### Added

- `eventfull_view`: view state, shared `ViewContext`, saved `Layout`, rows, command ids and edit intents, no egui (API-1, API-2, IX-12).

## [0.12.8] - 2026-11-18

### Added

- `eventfull_timeline::theme`: light and dark colour tokens, sizes, bundled JetBrains Mono NL and IBM Plex Sans (TL-59).

## [0.12.7] - 2026-11-18

### Added

- `ChunkCache::checks` and `EventReads::parses`: how many chunk blocks were checked (CORE-79).
- `eventfull_benchmarks read-path`: snapshot reads, parse budgets, snapshots, timeline, nodes and segments, timed (CORE-79).
- `ITEMS_BATCH_FIRST`: `iter_items` batches start at 16 items and double up to `ITEMS_BATCH` (CORE-79).

### Changed

- Cached chunks are checked once: 20 sealed items from a snapshot 5.1-14 us -> 1.8 us (CORE-79).
- Chunk items decode by group: newest 2000 sealed items 119 -> 30 ns/item, timeline cursor 128 -> 70 (CORE-79).
- `iter_items` past the parse budget takes each chunk once: 6811 -> 34 ns/item (CORE-79).
- Snapshots copy only changed open items, and a seal drops the copies: 256 tracks at 100 items/frame 2186 -> 220 us/frame (CORE-79).
- The chunk directory is shared, kept at each seal in segments of 64, and a failed one stays failed (CORE-79).
- `EventReads::segments` asks each run's node once (CORE-79). 1600 segments over 10 M items: 21 -> 3.1-3.5 ms from a snapshot, 22 -> 13 ms from a finished run.
- `ChunkCache` counts lz4-decoded payloads in its budget (CORE-79).

### Removed

- `ChunkCache::chunk` is no longer public; reads go through snapshots and `EventReads` (CORE-79).

## [0.12.6] - 2026-11-18

### Added

- `EventReads::segments` (iterator `Segments`) and `Segment`: segments for drawing a window, any window size (CORE-4).

## [0.12.5] - 2026-11-18

### Added

- `EventReads`: lower bound, last at or before, get, counts, iteration and `scan` on packed event chunks (CORE-77, CORE-55).
- `ChainReader::event_tree` and `event_tree_levels`: the stored item tree read by level, nodes as `EventSummary` (CORE-77).
- Repeating-sequence detection on store items: streaming `RepeatFinder`, `find_repeats`, `write_repeats` (CORE-7).
- `eventfull_core::RepeatedSequence`: a repeat's sequence and cycle count as an item payload (CORE-7).
- `RepeatFinder` `push_gap`, `peek` and `RepeatEnd`; suspect items as gaps; destinations checked before writing (CORE-7).
- `eventfull_benchmarks event-reads`: packed reads and tree levels on 10 M events, checked and timed (CORE-77).

### Changed

- `StoreError::Damaged`, `Refused::UnorderedTrack` and `Refused::Repeat` are new variants (CORE-77, CORE-7).

### Fixed

- A live log whose first ordinal can't number its items gives no open items (CORE-77).
- Repeat detection compares flags on request; repeats at the end, pairs and long runs are found whole (CORE-15).
- Repeats need two whole cycles; the history held is bounded in bytes (CORE-7).
- Repeat finder: O(depth) per item; the limit counts memory and marks cut repeats; input order checked (CORE-7).

## [0.12.4] - 2026-11-17

### Fixed

- `ChainReader::samples` gives no samples of a chunk the series timeline refuses: damage, as before (CORE-76).

## [0.12.3] - 2026-11-17

### Changed

- Series chunks carry their own time grid and scale (ww_tape TAPE-3); runs with older series chunks don't read (CORE-76).
- A series track is `TrackRepeat::Stream`; a state series track is refused (CORE-76).
- `SeriesWriter::gap` refuses a new grid within a period of the last sample: `SeriesError::GridTooClose` (CORE-76).
- `ChainReader::series_timeline` reads chunk heads and returns the refused chunks as `Damage` (CORE-76).
- `eventfull_core` re-exports `SeriesGrid` in place of `SeriesSegment` (CORE-76).

## [0.12.2] - 2026-11-17

### Added

- `ChainReader::state_at`: a state track's item in force at a tick, not whole where a block of puts was lost (CORE-74).
- `RunRefused::OtherFormat` and `Refused::OtherFormat`: a run or piece of another ww_tape format (CORE-74).

### Changed

- Runs written by v0.12.1 and earlier (ww_tape format 2) no longer read: refused as `RunRefused::OtherFormat` (CORE-74).
- Runs are written in ww_tape format 1: definitions are put before the data that needs them (CORE-74).
- `TrackDefOwned::sticky` is now `repeat: TrackRepeat`; a series track must be `TrackRepeat::State` (CORE-74).
- An events track with `TrackRepeat::State` puts each item; only instants without flags (CORE-74).
- A state track's items show in live snapshots, followers, the timeline and straightened runs (CORE-74).
- A piece defines only the tracks, clocks and maps it holds data of (CORE-74).
- A run's track without data is present and empty in timelines and pointers, not a hole (CORE-74).
- A damaged block of puts is reported as damage and passed over; the piece reads on (CORE-74).
- Dependencies come from their new repos: shrink_wrap, ww_base, ww_tape (CORE-74).

### Removed

- `ChainReader::sticky_event` and `Described::sticky`: read a state track with `state_at` (CORE-74).

## [0.12.1] - 2026-11-17

### Added

- `ItemName` and `ProvisionalItem`: an item still in an open chunk gets no `ItemRef` (CORE-73).
- `Store::resolve`: a provisional item's `ItemRef` once its chunk is sealed, or that it is gone (CORE-73).

### Changed

- `TimelineItem` carries `name: ItemName` and the item's fields; `run`, `item` and `provisional` are gone (CORE-73).
- `JoinBatch` holds `ItemName`s; `JoinRef` is removed (CORE-73).
- A straighten refuses a source item still open with `RunRefused::NotFinished` (CORE-73).

## [0.12.0] - 2026-11-16

### Added

- `StoreOptions::read_alloc_bytes_max`: a timeline read allocates at most about this many bytes, buffers included, default 256 MiB (CORE-71).
- `Cursor::stats` and `TimelineTrack::overlap_depth`: what a read decoded, read and decompressed, and how deep chunks overlap (CORE-71).
- `ChunkList::is_ordered`, `first_tick`, `last_tick` (CORE-71).
- `Store::straighten`: a run's events tracks and backfill runs written again as one ordered run; series stay (CORE-71).
- `Straightened::events`: the tracks a straightened run replaces; item ordinals change there (CORE-71).
- Origin tracks map a straightened run's items to their sources: `Store::item_straightened`, `Store::item_origin` (CORE-71).
- `OriginStretch`, `StoreNote::OriginMap` and `OriginBySource` in eventfull_core: origin track items and notes (CORE-71).
- Origin lookups search origin tracks' chunks under `StoreOptions::origin_cache_bytes_max`, refusing a run not read whole (CORE-71).
- `StoreNote::Straightened`, `RunRefused::NotFinished`, `IsBackfill`, `NotWhole` (CORE-71).
- `RunRefused::OriginTrack`: origin tracks take no pointer and are no timeline tracks (CORE-71).
- A straighten of an aborted or recovered run ends aborted, with `STRAIGHTENED_FROM` and the sources' reasons (CORE-71).
- `JournalKind::Straightened`: `item_straightened` resolves through it after the sources are deleted and collected (CORE-71).
- `RunRecord::run_id_noted`: a straightened run's id hashes its note; a second straighten returns it (CORE-71).
- `GcReport::scratch_removed`: gc removes stopped straightens' scratch folders; the next straighten removes their part runs (CORE-71).
- `StoreOptions::extent_clocks_max`: runs with up to 4096 clocks journal their extent by default (CORE-70).

### Changed

- A run gets at most one backfill run, which takes items in any order; its chunks may overlap (CORE-71).
- `TrackSnapshot::items` and `ChainReader::items` give overlapping chunks' items in order of start; at damage, those before it (CORE-71).
- Readers take extents of up to 65 536 clocks (`EXTENT_CLOCKS_MAX`); gc splits times entries by bytes (CORE-70).
- **Breaking:** a v0.11 build takes an extent of over 64 clocks as damage: its journal is unsure, gc refuses (CORE-70).
- **Breaking:** a v0.11 build takes `JournalKind::Straightened` as unknown: its gc refuses while a straightened run lives (CORE-71).

### Removed

- **Breaking:** `Cursor::chunks_held_max`: `Cursor::stats` gives `parts_held_max` and `bytes_held_max` (CORE-71).
- **Breaking:** `ItemRule::TooLate` and `BACKFILL_DEPTH_MAX`: no item is too late. Nested v0.10.x backfill runs still read (CORE-71).

### Fixed

- A deterministic rerun of a collected run reads its own files, not those this process kept open (CORE-71).
- A recovered backfill run's sticky record is its newest start, not its last-sealed item (CORE-71).
- `Store::set_current` and `set_pointer` take a run's series tracks that have chains of their own (CORE-66).

## [0.11.2] - 2026-11-16

### Added

- `RunWriter::recover`, `Store::recover`: end a stopped writer's run, its logged items sealed, aborted (CORE-72).

### Changed

- A run being written holds `writer.lock` in its folder until the finish (CORE-72).
- Each chain of a run is written by ww_tape's `PieceChain`; eventfull_store keeps no chain logic (CORE-72).

## [0.11.1] - 2026-11-16

### Changed

- Builds on wire_weaver 3ae06ffdc (ww_tape STD-132); prefix reads stop at damage as before (CORE-19).

## [0.11.0] - 2026-11-16

### Added

- `ChainReader::series_summaries`, `series_level`, `series_levels`: zoomed-out reads of stored summary nodes, with uncovered ranges (CORE-50).
- `SeriesWriter::push_flagged`: samples with a flags word; summaries keep the OR of a node's flags (CORE-36).

### Changed

- **Breaking:** `RunWriter::add_series_track` takes `Option<Codec>`; None stores raw samples in an own chain, `default_codec` in the shared one (CORE-36).
- A series seal reuses its column buffer instead of allocating one per chunk (CORE-36).

## [0.10.1] - 2026-11-16

### Added

- `Store::timeline`, `Timeline`, `TimelineTrack`, `Cursor`: current layers merged on read in batches, backfill runs in place (CORE-70).
- `TrackState`, `Missing`, `Hole`: missing and partial layers and damaged chunks are reported, never filled with older data (CORE-70).
- `Timeline::coverage`, `stale`, `join` (`JoinCursor`): owners of sub-ranges, stale inputs per track and range, overlap join (CORE-70).
- `TrackSnapshot::clock`, `LiveTrack::clock`, `ChunkList::end`, `RUN_READERS_MAX` (CORE-70).
- `JournalKind::Extent`, `JournalKind::Times` (`RunTimes`, `RunExtent`): run extents, starts and finishes in the journal (CORE-70).
- `StoreNote::Backfill`: the note a store writes into a backfill run's files (CORE-70).

### Changed

- `Store::set_pointer` refuses tracks and ranges on another or an unknown clock: `RunRefused::OtherClock`, `UnknownClock` (CORE-70).
- A backfill run, known by its `StoreNote::Backfill`, is kept and deleted with its run; alone once its run is gone (CORE-70).
- An instant range reads the items that contain its tick, items starting at it included (CORE-70).
- gc's journal compaction keeps each run's start and finish: unranged stale checks stay decided (CORE-70).
- A failed part load ends a `Cursor` batch with what was found; the next call retries it (CORE-70).
- Parts out of order of first start fail a read for good: `Refused::PartsOutOfOrder` (CORE-70).
- A missing run's hole is bounded by its whole extent journaled at finish, else every tick (CORE-70).
- An opened run not finished is read again once its files change, not when the journal does (CORE-70).
- Holes come in start order with the items; a damaged chunk's hole is cut to the ticks its layer owns (CORE-70).

## [0.10.0] - 2026-11-16

### Changed

- **Breaking:** what one producer wrote in one go is a run, not a result: `ResultId` -> `RunId`, `ResultWriter`, `ResultReader`, `ResultDir`, `ResultManifest`, `ResultOptions`, `ResultFinished`, `ResultFollower`, `ResultRefused`, `ResultSnapshot`, `ResultState`, `ResultStatus`, `HeldResult`, `begin_result` -> `begin_run`, `StoreError::Results` -> `Runs`, `Change::Result` -> `Run`, `StoreRoots::results` -> `runs`, journal and item fields `result` -> `run`, `results` -> `runs`. Callers rename; ids keep their bytes. The `eventfull_core` bundle and ApiHash change with the type names (wire `w0`). ww_tape's own names are unchanged (CORE-66).

## [0.9.0] - 2026-11-16

### Added

- `Store::set_pointer`, `set_current`, `pointer`, `pointers`: current pointers in the store journal, merged across sessions (CORE-66).
- `Store::delete` and `Store::gc`: gc removes deleted results nothing keeps, and only with the root to itself (CORE-67).
- `Store::hold`, `HeldResult`: reads and snapshots keep their results' files from this store's gc (CORE-67).
- gc compacts the journal: other sessions' files merge into one snapshot (CORE-67).
- `Store::collect_forced` and `Store::missing_inputs`: remove a large input on request; readers report it missing (CORE-67).
- `Store::run_record`; `StoreSnapshot::pointers` and `missing`; `Change::Journal` for pointer and deletion changes (CORE-66).
- `Aborted`: pointers refuse aborted results unless allowed, and results missing a chain always (CORE-66).

### Changed

- **Breaking:** `InputRead` lists each track read as `TrackRead { identity, range }`; result ids of runs with inputs change (CORE-66).
- **Breaking:** `JournalEntry` gains `lamport`; `JournalKind::SetPointer` names many `tracks`; `Format` and `Snapshot` kinds added (CORE-66).
- A store opened only to read writes no journal file; a session number opens again and appends (CORE-66).
- **Breaking:** `Store::snapshot` returns a `Result`; `Store::read_result` returns a `HeldResult` (CORE-67).
- **Breaking:** `ResultRefused::Kept { why }` replaces `Pointed`, `Input` and `Writing` refusals (CORE-67).
- **Breaking:** `rust-version` is 1.89 for std file locks.
- Takes wire_weaver at bba7e122: track keys come from name paths (ww_tape STD-125), `TrackDef` gains `keys`.
- A deterministic store journals the same bytes: the journal's run tag comes from its session.

## [0.8.0] - 2026-11-16

### Added

- `EventsWriter` and `SeriesWriter`: a write handle per track, so worker threads write their tracks at once (CORE-68).
- `LiveTrack::try_snapshot` and `LiveResult::snapshot_ready`: readers take free tracks first, busy ones last (CORE-68).
- `SeriesChain` and `ResultOptions::own_chain_bytes_per_s`: slow series share the events chain (CORE-69).
- `ResultReader::chain_of`: the chain holding a track, shared or its own (CORE-69).

### Changed

- **Breaking:** `add_events_track` and `add_series_track` return handles; `push`, `push_samples` move onto them (CORE-68).
- **Breaking:** `series_gap` and `series_rescale` become `SeriesWriter::gap` and `rescale` (CORE-68).
- **Breaking:** `finish` takes `&mut self` and refuses with `Refused::TrackHeld` while a handle is out (CORE-68).
- **Breaking:** `abort` takes `&mut self` and always ends the result; handles still out refuse with `Refused::Ended` (CORE-68).
- **Breaking:** `StoreWriter::finish` and `abort` take `&mut self`; a refused finish keeps the result registered (CORE-68).
- Chains write describe records added since they last wrote, the whole set only at piece heads (CORE-68).
- **Breaking:** `series_tracks_max` and `Refused::SeriesTracksMax` become `own_chains_max` and `OwnChainsMax` (CORE-69).

## [0.7.0] - 2026-11-16

### Added

- `eventfull_legacy` `event_generator::Generator`: a synchronous stream that appends a batch per `step` call (CORE-8).
- `eventfull_legacy` `Track::id` and `Track::header`.

### Changed

- **Breaking:** `TimelineView::ui` takes the host's tracks as `&Track`s and draws rows in that order (TL-13).
- **Breaking:** `repeating_sequences_worker` becomes `repeating_sequences_track`, returning the new track (CORE-7).
- **Breaking:** event generator `Settings` loses `paused` and `generator_step`; the caller decides when to step (CORE-8).

### Removed

- **Breaking:** `eventfull_legacy` `SharedTrack`, `Track::into_shared` and `Timeline`; the store shares tracks (CORE-5).
- **Breaking:** `eventfull_legacy` `TrackSink` and its dispatcher; `sink_blocking` callers write to the track or the store (CORE-6).
- **Breaking:** the async `event_generator` loop; use `Generator` (CORE-8).
- **Breaking:** `eventfull_legacy` no longer depends on tokio or re-exports `postage`; depend on postage directly.

### Fixed

- Row order of the timeline is the host's, no longer random between runs (TL-13).

## [0.6.0] - 2026-11-16

### Added

- `eventfull_store` events items may come out of order: a reorder window of 64 items before a chunk is sealed (CORE-51).
- `eventfull_store` items later than the newest sealed one go to a backfill result naming the live one (CORE-48).
- `eventfull_store` `ResultWriter::live` and `LiveResult::snapshot`: readers in the writer's process, without its locks (CORE-51).
- `eventfull_store` `ResultFollower`: follows a result another process writes, from its files (CORE-51).
- `eventfull_store` `Store`: result and user roots, a journal per session; following other processes' results is opt-in (CORE-51).
- `eventfull_store` `Store::subscribe`: coalesced changes of results and tracks, waits and wakers without tokio (CORE-51).
- `eventfull_store` `ResultOptions::series_tracks_max` (256): more series tracks per result are refused, each holds a file open (CORE-19).
- `eventfull_store` `TrackSnapshot::sealed_items`: ordinals below it are final, open items' are provisional (CORE-51).
- `eventfull_store` live log of slow tracks: open items reach other processes and survive a crash; `ChainReader::unsealed` (CORE-51).
- `eventfull_core` `LiveLogMark`, the live log's switch record (CORE-51).
- `eventfull_core` `StoreNote`; `eventfull_store` notes a float series in every chain's describe set, `Described::notes` (CORE-19).

### Changed

- **Breaking:** `eventfull_store` `ItemRule::StartsBefore` is gone: an earlier start is reordered or goes to the backfill result (CORE-51).
- **Breaking:** `eventfull_store` writes ww_tape's format provisions revision: per-chain piece ids, run tags, describe set marks (CORE-65).
- `eventfull_store` sticky records of events tracks carry end and flags (ww_tape `EventRecord`); `ChainReader::sticky_event` reads them (CORE-65).
- `eventfull_store` prefix reads take a damaged head describe set from its copy instead of stopping the piece (CORE-65).
- `eventfull_store` float series default to ww_tape's ALP codec instead of Gorilla (CORE-65).
- `eventfull_store` builds on wire_weaver adb4940a (ww_tape hardening); `StoreError::BlockWrite` for refused record blocks (CORE-65).

## [0.5.0] - 2026-11-15

### Added

- `eventfull_core` `Abort` item and `ResultId::to_tape` / `from_tape` onto ww_tape's 32-byte result id (CORE-19).
- `eventfull_core` `ResultManifest`: the chains of a result and their tracks by id, carried by every chain (CORE-19).
- `eventfull_store`: results as folders of ww_tape piece chains; `ResultWriter` writes event and span tracks (CORE-19).
- `eventfull_store` `ChainReader`: chain check, chunk directory, items by range, crash recovery and salvage of damage (CORE-19).
- `eventfull_store` readers open piece files only while reading, a bounded set per result (`OpenFiles`) (CORE-19).
- `eventfull_store` prefix reads return items or samples up to the first damage and say where they stopped (CORE-19).
- `eventfull_store` series tracks: a chain per track, segments, sample codecs, summaries across scale changes; `ResultReader`, `ChainReader::samples` (CORE-19).

### Removed

- **Breaking:** `eventfull_core` `Finish`, `Outcome`, `TrackTotals` and `TrackDef`: ww_tape's finish block and `TrackDef` replace them (CORE-19).
- **Breaking:** `eventfull_core` track kinds and `SampleFormat`: it re-exports ww_tape's `TrackKind`, `SeriesDef`, `SeriesSegment` and `Element` (CORE-19).

## [0.4.0] - 2026-11-15

### Added

- `eventfull_core` contract types as wire_weaver types: identity, track definitions, run records, journal, user log, media (CORE-63).
- `eventfull_core` on wire_weaver wire `w0.0` with the evolution test, its embedded bundle and ApiHash (CORE-63).
- `eventfull_core` takes `TypeRef`, `TypedItem`, `Dimension`, `track_id` and `track_key` from ww_tape (CORE-63).
- `eventfull_time` feature `shrink_wrap`: wire forms of its own types, `ClockSpan`, `ClockDef`, `ClockMapDef` (CORE-62).

### Changed

- **Breaking:** the in-memory engine (`Track`, `Timeline`, `Ty`, `BinaryFormat`) moved to `eventfull_legacy`; consumers rename the dependency (CORE-63).

## [0.3.8] - 2026-11-15

### Added

- `eventfull_time`: clocks with exact rate and resolution, ticks, spans, periods, epochs and axis anchors (CORE-62).
- `eventfull_time` clock maps: error bounds, exact inverse, outward query spans, composition along a path (CORE-28).

## [0.3.7] - 2026-11-15

### Added

- `eventfull_benchmarks simd`: hand-written NEON unpack and i64 decode kernels for both bit layouts on aarch64 (BUILD-6).

## [0.3.6] - 2026-11-15

### Added

- `eventfull_benchmarks simd`: hand-written AVX2 unpack and decode kernels for the horizontal group layout (BUILD-6).

## [0.3.5] - 2026-11-15

### Added

- `eventfull_benchmarks simd`: hand-written AVX-512 unpack and decode kernels for three group layouts (BUILD-6).

### Changed

- `eventfull_benchmarks` requires Rust 1.89, for the AVX-512 intrinsics (BUILD-6).

## [0.3.4] - 2026-11-14

### Added

- `eventfull_benchmarks`: benchmarks of event time codecs, live append, SIMD layouts and row rendering (BUILD-6).

## [0.3.3] - 2026-11-14

### Added

- `eventfull_datagen`: seeded synthetic event and span workloads for tests, demos and benches (BUILD-5).

## [0.3.2] - 2026-10-22

### Added

- `just test --changed` runs only the workspace crates changed against main and their dependents (nextest's `rdeps()`); plain `just test` runs everything, as `just test-all` does.

## [0.3.1] - 2026-10-22

### Changed

- `just install` comment says why it is only a build check: eventfull has no binary crate to put on PATH.

## [0.3.0] - 2026-10-13

### Added

- `justfile` with `test` (nextest, then doctests), `lint` (fmt check, clippy `-D warnings`; checks only),
  `snapshots`, `install` and `deploy` (BUILD-1).
- egui_kittest UI tests for `eventfull_timeline` (`crates/eventfull_timeline/tests/ui`): pan, zoom, per-track rows,
  tooltip/event-paint/colorizer hooks, segmented rendering on a large track, float plot, three image snapshots. Known
  bugs are `#[ignore]`d tests (TL-11, TL-7, TL-13, TL-14).
- `eventfull_core::event_generator::fill_track`, a synchronous, deterministic counterpart of the async generator
  loop (CORE-18).
- `.github/workflows/ci.yml` (fmt, clippy, nextest, doctests, kittest on a software renderer), **manual
  (`workflow_dispatch`) only**: no paid GitHub plan to run it; the checks run locally with `just lint` and
  `just test` (BUILD-2).

### Changed

- `egui_kittest` is a dev-dependency of `eventfull_timeline` (`[workspace.dependencies]`, features `snapshot`,
  `wgpu`); it pulls in wgpu for test builds only.
- Build defaults: `split-debuginfo = "unpacked"` for dev and test, `[profile.deploy]` (release, incremental) (BUILD-1).

### Known bugs found by the new tests (not fixed)

- `Settings::start_from` is ignored by the async `event_generator` (CORE-17).
- Double-click "reset view" does nothing (TL-12).
- Row order of tracks is random between runs (TL-13).
- Narrow neighbouring groups stack their tooltips (TL-14).
- Grid overflow at extreme zoom-out (TL-7, already known).

## [0.2.0] - 2026-10-08

### Changed

- Split `eventfull_core` and `eventfull_timeline` out of IOWeaver into their own repo, with history, as a
  standalone two-crate workspace. IOWeaver and RockFace now take it as a git dependency.
- Grafted the pre-IOWeaver prototype history (Aug 2024 - Apr 2025) back onto this repo as real ancestry. The
  full history from the original prototype is reachable from `main`.
- **Breaking:** `egui` 0.33 -> 0.36 in `[workspace.dependencies]`; `eventfull_timeline` crosses the `egui`
  boundary, so consumers (IOWeaver, RockFace) need the matching `egui` version (TL-10). Dropped
  `ui.visuals_mut().clip_rect_margin = 0.0`, removed from egui 0.36 (the new default is already 0 (TL-10).

### Fixed

- `Track::sink_blocking()`'s dispatcher task never actually ran: the spawned future wasn't awaited, so
  `TrackSink` sends were silently dropped (CORE-11).
- Cleaned up the rest of the pre-existing `cargo clippy --workspace --all-targets -- -D warnings` warnings in
  `eventfull_core` and `eventfull_timeline` (CORE-11).
