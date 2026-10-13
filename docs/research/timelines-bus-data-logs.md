# What is missing from eventfull FEATURES.md: findings from protocol analyzers, automotive/robotics tools, log viewers and timeline widget libraries

Read-only research; no files changed. FEATURES.md read in full first. Each finding gives: how it works, why it matters, class (EXPECTED / DIFFERENTIATOR / DELIGHT), and status against FEATURES.md (ID plus the missing detail, or NEW). Anything I could not confirm from a fetched source is marked UNVERIFIED.

Biggest gap overall: FEATURES.md lists many single features but has no item for the shared model that ties them together (one cursor / selection / hover / visible range that every view reads and writes), and no item for the widget's public API (events, programmatic navigation, limits). Findings 1, 2 and 6 cover that.

## Ranked findings

### 1. Shared cursor, selection and hover across all views (two-way)
- Tools: CANoe (ESA/Vector slides, https://indico.esa.int/event/162/contributions/1184/attachments/1162/1375/Analysis_and_Test_of_CAN_Applications.pdf), Ellisys (https://ellisys.com/technology/een_bt02.pdf), Tracealyzer (https://percepio.com/tracealyzer/features-capabilities/), Grafana (https://grafana.com/docs/grafana/latest/visualizations/dashboards/build-dashboards/modify-dashboard-settings/), Foxglove, Ozone (https://blog.segger.com/correlating-and-visualizing-data-sampling-current-consumption-and-program-execution-via-ozones-timeline-window/).
- How:
  - CANoe: selecting a row in Trace puts a blue measurement cursor in Graphics at that time; moving the cursor in Graphics marks the matching Trace row.
  - Ellisys: "all views/panes are linked"; selecting in the Overview highlights the packet in Instant Timing; a special cursor in Instant Timing drives the topology view.
  - Grafana: three levels, off / shared crosshair / shared crosshair plus tooltips on every panel.
  - Tracealyzer: double-click a plot point or a statistics outlier and the trace view jumps to it.
  - Ozone: the selected row in the sample table follows the timeline's sample cursor.
- Why: with millions of events nobody finds things in one view; they find in a table or plot and look in the timeline.
- Class: EXPECTED.
- Status: TBL-1 only says "click a row to jump on the timeline". NEW as a core concept: a `ViewLink`/context object (cursor time, selected event, hovered time, selected range, visible range) shared by timeline, table, plot and detail, with per-view opt-out.

### 2. Linked X range between views, plus "pin" to unlink
- Tools: Foxglove "Sync with other plots" (https://docs.foxglove.dev/docs/visualization/panels/plot), Trace Compass "Align Views" and "Pin View" (https://help.eclipse.org/latest/topic/org.eclipse.tracecompass.doc.user/doc/LTTng-Kernel-Analysis.html), uPlot cursor sync keys (https://github.com/leeoniya/uPlot/tree/master/docs).
- How: a per-view toggle makes pan/zoom apply to all synced views. Trace Compass also aligns the left edge of the time axes in pixels so stacked views line up. Pin freezes one view on a trace or range for side-by-side comparison. uPlot uses a string key: charts with the same key share the cursor.
- Class: EXPECTED.
- Status: NEW (belongs with finding 1).

### 3. Time reference (zero point) and time column modes
- Tools: Wireshark (https://www.wireshark.org/docs/wsug_html_chunked/ChWorkTimeFormatsSection.html), CanKing (https://kvaser.com/lesson/can-trace/).
- How:
  - Wireshark formats: absolute date+time, time of day, seconds since capture start, since previous captured packet, since previous displayed packet (after filtering), epoch. Precision is separate: auto, s, ds, cs, ms, us, ns, padded or truncated.
  - Set a time reference on any packet: its Time cell shows `*REF*`, all later packets count from it, several references allowed, cumulative counters reset there. Reference packets are never hidden by a display filter.
  - Complaint in the source: references are lost on file close.
  - CanKing: delta is to the last message with the same CAN id.
- Why: "how long after X" is the most asked timing question; delta-to-same-kind shows the period directly.
- Class: EXPECTED.
- Status: TL-22 has T+, M+ and human time. Missing: delta to previous, delta to previous visible (filtered), delta to previous of the same kind, several references at once, a precision setting, references saved in the file, references immune to filters.

### 4. Measurement cursors: drag to measure, two cursors with delta, values at cursor
- Tools: Ellisys Instant Timing (https://ellisys.com/technology/een_bt02.pdf), CANoe Graphics window, Simulink Data Inspector (https://www.mathworks.com/help/simulink/slref/simulink.sdi.setnumcursors.html), Trace Compass, asammdf (https://asammdf.readthedocs.io/en/latest/gui.html), Saleae timing markers (https://discuss.saleae.com/t/logic-2-ux-is-a-regression-from-logic-1/2752).
- How:
  - Ellisys: dragging in the packet area creates a measurement cursor; works between any two events on any tracks (air packet to logic edge to HCI), 125 ns resolution.
  - Trace Compass: left-click sets T1, shift-click or drag sets T2, status bar shows T1, T2 and delta; shift+arrow extends the range to the next state change.
  - Simulink: one or two cursors, value of each signal at each cursor, difference in seconds.
  - asammdf: arrow keys step the cursor sample by sample; `R` turns on a range showing deltas for the selected channels; `Y` locks the range.
  - Saleae markers show the delta and 1/delta as frequency.
- Class: EXPECTED.
- Status: TL-24 mentions "measurements" in one word. Missing: the gesture, snapping to event edges, cross-track measurement, delta and frequency readout, keyboard stepping, several persistent measurements, lock.

### 5. Time-range selection with a summary of the selected span
- Tools: Ellisys Instant Channels ("a summary of the selected span shows a count and percentage of categorized packets"), Trace Compass statistics view scoped to the selected range, asammdf range statistics (`M` panel), Kibana histogram brush (https://www.elastic.co/guide/en/kibana/7.14/discover.html).
- How: drag a range; a panel shows per-kind counts, percentages, errors, min/max/avg/delta for numeric tracks, rate. `Z` (Trace Compass) zooms to the selection. Kibana: drag on the histogram to narrow the time filter; the drag must start on the chart background.
- Why: turns "look at it" into numbers without a query.
- Class: EXPECTED for selection, DIFFERENTIATOR for the summary.
- Status: CORE-23 has aggregates over a range; CORE-41 per-kind counts. NEW on the widget side: the range-select gesture and the summary panel.

### 6. Widget API: events, programmatic navigation, limits
- Tools: vis-timeline (https://visjs.github.io/vis-timeline/docs/timeline/), uPlot.
- How (vis-timeline):
  - Navigation: `setWindow`, `getWindow`, `fit`, `focus(id)`, `moveTo(time)`, `zoomIn/Out`, with animation.
  - Limits: `min`/`max` clamp panning; `zoomMin`/`zoomMax` clamp the visible span.
  - Queries: `getVisibleItems`, `getEventProperties(event)` returns what is under the pointer (item, group, time, axis or background).
  - Events: `rangechange` (while dragging), `rangechanged` (after), `select`, `itemover`/`itemout`, `click`, `doubleClick`, `contextmenu`, `timechange`/`timechanged` for custom time bars, `markerchange`.
  - `rollingMode { follow, offset }` keeps "now" at a fixed position.
  - uPlot: hooks (`setCursor`, `setSelect`, `setScale`, `draw`), `posToVal`/`valToPos`, `batch`.
- Why: IOWeaver and RockFace both need to drive the view (go to, follow, select) and react to it; today only function-pointer decoders exist.
- Class: EXPECTED for a library.
- Status: NEW. `zoomMin`/`zoomMax` would also close TL-7 (overflow when zoomed far out) by design. TL-12 (dead double-click reset) is the same gap.

### 7. Colouring rules: ordered filter expressions, first match wins
- Tools: Wireshark (https://www.wireshark.org/docs/wsug_html_chunked/ChCustColorizationSection.html), Ellisys Colorize, Chipmunk (https://raw.githubusercontent.com/esrlabs/chipmunk/master/README.md), klogg (https://github.com/variar/klogg/blob/master/DOCUMENTATION.md).
- How:
  - Wireshark: a list of (name, filter, fg, bg); the first matching rule colours the row, so specific rules go above general ones. Rules can be enabled/disabled, imported/exported. The matched rule's name appears in the frame details.
  - Temporary rules: Ctrl+1..9 on a selected packet colours its whole conversation for the session.
  - Ellisys: the Search dialog's action button switches between Search, Count and Colorize.
  - klogg: Ctrl+Shift+1..9 colour labels for the selected text.
- Class: EXPECTED.
- Status: TL-40 covers colour by event type through a `Colorizer`. Missing: user-defined rules based on CORE-24 filter expressions, ordering, quick temporary colours by key, "which rule coloured this", import/export.

### 8. Filter-as-you-type with validity feedback; filter built by clicking
- Tools: Wireshark (https://www.wireshark.org/docs/wsug_html_chunked/ChUseFilterToolbarSection.html), Ellisys Instant Filters, Trace Compass.
- How:
  - Wireshark: the field background turns red while the expression is invalid or incomplete and green when valid; recent list, bookmarks, and filter buttons on the toolbar (labels with `//` nest into a menu).
  - Ellisys: a filter box per column, suggestions while typing, numeric ranges, yellow underline on a column with a filter installed, favourites; right-click a cell at a row/column to build the filter from its value.
  - Trace Compass: typing in a table header row is a search (matches highlighted, the rest dimmed); Ctrl+Enter converts it into a filter.
- Class: EXPECTED.
- Status: CORE-24 covers the engine and click-to-filter-out. Missing: validity state returned by the parser for live feedback, completion of field names, per-column filters, saved filter buttons, search-to-filter promotion.

### 9. Search versus filter as two modes over the same query, data never dropped
- Tools: Total Phase LiveFilter / LiveSearch (https://www.totalphase.com/blog/2022/08/data-center-software-series-real-time-debugging-with-livedisplay-livesearch-livefilter/), klogg, Wireshark display versus capture filters.
- How:
  - Total Phase: everything is captured whether a filter is on or not; one click flips between filtered and unfiltered to see what happened around a hit. LiveSearch highlights without hiding, so context stays.
  - klogg: the full log on top, the filtered result below, both scrolling together; the filtered pane can show matches, marks or both.
- Why: after filtering, the first question is "what was just before this".
- Class: EXPECTED.
- Status: CORE-24 mentions filtered-only views (N#92). Missing: the one-click flip that keeps position and selection, and the split main-plus-filtered layout. A capture-time (drop on ingest) filter is not listed at all: NEW, lower priority.

### 10. Overview strip that carries information (errors, search hits, bookmarks, loaded ranges)
- Tools: lnav (https://docs.lnav.org/en/latest/ui.html), Wireshark intelligent scrollbar (https://www.wireshark.org/docs/wsug_html_chunked/ChUsePacketListPaneSection.html), klogg match overview, Foxglove playback bar (https://docs.foxglove.dev/docs/visualization/playback), LeCroy Navigator (UNVERIFIED detail).
- How:
  - lnav: the scrollbar is red/yellow where errors/warnings sit, with left ticks for search hits and right ticks for bookmarks.
  - Wireshark: the scrollbar is a minimap, one pixel row per packet in its colouring-rule colour.
  - klogg: red lines for matches, blue for marks.
  - Foxglove: darker sections show which parts are buffered; events appear on the bar.
- Class: DIFFERENTIATOR.
- Status: TL-21 is only a window with handles. Missing: layers on it (density, error flags, search hits, markers, capture/loaded ranges, cursor) and click-to-jump.

### 11. Follow mode for live data that survives zoom
- Tools: Foxglove x-axis modes (automatic / sliding / fixed), vis-timeline `rollingMode`, PCAN Plotter "zoomed and scrolled freely, even during recording" (https://www.peak-system.com/products/software/analysis-software/pe6-plotter-add-in-6/), klogg `f` follow.
- How: Foxglove "sliding" follows the playhead with a configurable window length and playhead position; "automatic" is the last 30 s for live data and the full range for files.
- Complaint: in Wireshark's I/O graph any zoom or drag stops autoscroll and pins the X axis; users ask for "last 5 minutes, keep updating" (https://ask.wireshark.org/question/2358/zoom-and-autoscroll-in-io-graph, unanswered).
- Design implication: follow is a state (right edge anchored to now, span fixed). Zoom changes the span and keeps following; pan left leaves follow; a visible "jump to live" control returns.
- Class: EXPECTED.
- Status: TBL-1 has "stick to the end" for the table; TL-29 covers pause/resume. NEW for the timeline as an explicit state with these rules.

### 12. Playback: play/pause, speed, step, loop a selection, scrub
- Tools: Foxglove (https://docs.foxglove.dev/docs/visualization/playback), rerun (https://rerun.io/docs/reference/viewer/timeline), Simulink Data Inspector, SavvyCAN Flow View (https://www.savvycan.com/docs/flowview.html).
- How:
  - Foxglove: Space toggles; arrows seek ±100 ms, Shift ±10 ms, Alt ±500 ms; Home/End; Shift+Up/Down changes speed. "Message latching": after a seek each panel shows the latest value at or before the cursor.
  - rerun: play / pause / step / loop; loop the whole recording or a selected sub-range; speed multiplier.
  - Simulink: replay at 1 s/s by default; arrows or typed value for speed; the cursor sweeps all subplots.
  - SavvyCAN: step one frame back/forward, play back/forward, speed slider, "seek" that stops playback when a byte reaches a target value.
- Class: EXPECTED in robotics tools, DIFFERENTIATOR in protocol analyzers.
- Status: TL-29 rollback-slider has the virtual end and pause/resume. Missing: speed, step by event versus by time, loop selection, key bindings, stop-on-condition, and the "value at or before cursor" query per track.

### 13. Value-at-cursor readout next to each track
- Tools: Foxglove legend values at hover, PlotJuggler time tracker (https://github.com/facontidavide/PlotJuggler; legend detail UNVERIFIED), Simulink cursors, asammdf.
- How: the track label column shows each track's value at the cursor: last event at or before it. Foxglove draws it muted when it is not an exact sample.
- Why: reading 30 tracks at one instant without hovering each.
- Class: EXPECTED.
- Status: NEW. Belongs with TL-17 track-side-panel; needs a cheap "last at or before t" query in CORE-2.

### 14. Hierarchical events: collapse a transaction, expand into sub-events
- Tools: Ellisys Overviews (Group Transactions toggle; a summary line with hints of what is underneath), Total Phase Block View (https://totalphase.com/blog/2022/01/data-center-software-series-block-view), LeCroy CATC trace (UNVERIFIED detail).
- How:
  - Ellisys: the top line is the transaction (for example ATT write plus response) with a parenthesised summary; opening the tree shows request, response, then lower-layer packets. A protocol toolbar switches between "All layers" and a single layer (ATT only, L2CAP only), each with its own column set.
  - Total Phase: a SETUP transaction expands to SETUP, DATA0, ACK blocks, colour-coded by packet type.
- Why: I2C/CAN-TP/UDS and defmt frames are layered; one row or shape per transaction with drill-down keeps millions of low-level events readable.
- Class: EXPECTED in protocol analyzers.
- Status: NEW. CORE-7/CORE-38 group repeats, not parent/child. Needs a parent link in storage, expand-in-place on the timeline, and a layer selector.

### 15. Drag a field from the decoded detail to make a column or a plot
- Tools: Ellisys (drag a field from Details onto the Overview, a column appears instantly; filters work on fields even when not shown), Foxglove (dragging a field to a panel generates the path expression, https://docs.foxglove.dev/docs/visualization/message-path-syntax), CANoe (drag symbols into the Graphics window), asammdf (drag channels between windows; drop on empty space makes a new window). Wireshark "Apply as Column" is the same idea by menu (UNVERIFIED here, its doc page returned 404).
- Class: DIFFERENTIATOR, and people love it.
- Status: TL-20 has a "quick graph" button on a numeric value. Missing: a field-path address for any decoded field (the thing that is dragged), drag targets (table column, plot, state track, filter box), and Foxglove-style path syntax with slices and filters.

### 16. State / enum track details
- Tools: Foxglove State Transitions (https://docs.foxglove.dev/docs/visualization/panels/state-transitions), Tracealyzer intervals and state machines.
- How:
  - Foxglove: one row per series; coloured bars with the label of the state. "Labels and colors" override per value; "continuous value indicators" map numeric ranges to named states. A series that resolves to an array of {label, value} creates one row per label automatically (capped at 100). Labels can be hidden to compress rows. Hover shows the state and a yellow line plus a marker on the playback bar; click seeks.
  - Tracealyzer: the user defines an interval as "from event A to event B" across tasks, gets a state row plus statistics, and a directed graph of state transitions.
- Class: EXPECTED.
- Status: CORE-45 and TL-39 cover state tracks. Missing: value-to-label/colour mapping, thresholds turning a numeric track into states, auto rows per label, interval definition from two events, time-in-state statistics, the transition graph.

### 17. Period and jitter statistics per kind, with click-to-outlier
- Tools: Tracealyzer (statistics report and actor instance graphs; clicking an extreme value navigates to that instance), Wireshark I/O Graphs (https://www.wireshark.org/docs/wsug_html_chunked/ChStatIOGraphs.html), CANoe Statistics window (bursts, burst time, error statistics), PCAN-Explorer cycle-time columns (UNVERIFIED).
- How:
  - Wireshark I/O graph: each row is a filter plus a function (COUNT, SUM, MIN, MAX, AVG, LOAD, THROUGHPUT of a field) per interval, with a moving-average period, log Y, time-of-day X; clicking the graph selects the packet.
  - Tracealyzer: a plot of response time per instance over time; the min/max in the report are links.
- Class: EXPECTED for cycle time min/avg/max; DIFFERENTIATOR for histogram plus click-to-outlier.
- Status: CORE-41 has counts, frequency, previous/next. Missing: inter-arrival min/max/avg/stddev, a period histogram, a plot of period over time, jump to worst case, "filter plus function per interval" as a general derived plot, burst detection.

### 18. Period / timing violation highlighting
- Tools: Ellisys ("timing allocations and violations at a glance", https://www.indes.com/embedded/nl/news/2011/8/84_Bluetooth-LE_Analyzer/), SavvyCAN sniffer (id turns red when not seen for 5 s, then disappears, https://www.savvycan.com/docs/sniffer.html).
- How: an expected period with tolerance per kind; late, early or missing events are drawn as a marked gap or flagged event, counted in the error overview, and reachable by "next violation".
- Class: DIFFERENTIATOR.
- Status: TL-33 timing-overlay is one line. Missing: the rule (period plus tolerance, timeout), learning the period from data, missing-event markers, feeding flags and the overview.

### 19. Error and warning overview (expert info)
- Tools: Wireshark (https://www.wireshark.org/docs/wsug_html_chunked/ChAdvExpert.html), Ellisys (severity icon plus status column; hidden fields auto-shown when wrong).
- How: Wireshark severities Chat/Note/Warn/Error with fixed colours and groups (checksum, malformed, sequence...). A dialog lists them grouped by severity or by summary text with counts, text filter, "limit to display filter", click to jump. A status-bar dot shows the worst severity in the capture; an optional column shows the worst per packet.
- Class: EXPECTED.
- Status: CORE-31 (track error notes) and TBL-2 ("whether there are errors") are adjacent. NEW: a severity model beyond flags, a grouped summary with counts and jump, and a worst-severity indicator.

### 20. Bookmarks and comments: ranges with colour, saved, navigable, with attachments
- Tools: Trace Compass (bookmark over a selection with colour and transparency; a marker axis under the time axis; next/previous marker, shift extends the selection to it), Grafana (https://grafana.com/docs/grafana/latest/dashboards/build-dashboards/annotate-visualizations/), LeCroy markers (https://www.manualsdir.com/manuals/353647/teledyne-lecroy-usb-protocol-suite-user-manual-voyager_advisor-t3_mercury.html?page=106), Foxglove events, lnav.
- How:
  - Grafana: Ctrl/Cmd+click adds a point annotation, Ctrl/Cmd+drag a region; text plus tags; shown as lines on all panels; filter by tag.
  - LeCroy: a marker can sit on a whole packet, a cell, or a single value inside a cell, and carries attachments (text, files, audio/video, URLs).
  - Foxglove: Shift+Alt+Left/Right snaps an event's start/end to the playback position.
  - lnav: `m` marks a line, Shift+m a range, `u`/`U` jump between marks.
- Class: EXPECTED.
- Status: TL-24 covers comments on an instant or range, colours, jump. Missing: the creation gestures, tags, a marker row, markers on a field of an event, attachments, snapping to the cursor, shown in every linked view.

### 21. Jump navigation additions
- Tools: Wireshark (https://www.wireshark.org/docs/wsug_html_chunked/ChUseMainWindowSection.html), lnav (https://docs.lnav.org/en/latest/hotkeys.html), Trace Compass.
- How:
  - Wireshark: Alt+Left/Right walks the selection history; Ctrl+. and Ctrl+, go to the next/previous packet of the same conversation.
  - lnav: `e`/`E` next/previous error, `w`/`W` warning, `s`/`S` next/previous slow-down in message rate, `o`/`O` next message with the same operation id, `r`/`R` repeat the last relative time jump, digits for 10-minute steps.
  - Trace Compass: left/right arrows go to the previous/next non-empty state on the row.
- Class: EXPECTED (history), DELIGHT (rate slow-down jump).
- Status: TL-27 is rich. Missing: selection history back/forward, jump to a rate change or gap, repeat last relative jump.

### 22. Overwrite / fixed-position table with change highlighting
- Tools: CANoe Trace "Fixed Position" versus "Chronological" mode, CanKing Fixed Position, SavvyCAN Sniffer.
- How: one row per id, updated in place; expanding shows decoded signals (CANoe, CanKing with a DBC).
  - SavvyCAN: bytes that rose are green, fell are red (200 ms update cycle); "fade" lets unchanged bytes fade to white; a bit-view mode shows each bit as a block.
  - "Notch" remembers the bits that changed in the last window and stops highlighting them, cumulative, so that pressing a button on the device reveals only the bits it affects.
- Class: EXPECTED for CAN users (fixed mode), DELIGHT (notch).
- Status: TBL-1 does not have it. NEW: latest-per-kind table mode, change colouring with fade, notch.

### 23. Bit-level change view for one kind with a reference frame
- Tools: SavvyCAN Flow View.
- How: an 8x8 bit grid for one id: white 0, black 1, green newly set, red newly cleared against a reference frame (static, or "auto reference" which uses the previous frame), plus a graph of the 8 bytes around the current position and the playback controls of finding 12.
- Class: DELIGHT (reverse engineering).
- Status: NEW; probably app-side, but the "diff against a reference event" primitive belongs here.

### 24. Layout presets and profiles
- Tools: Wireshark profiles (https://www.wireshark.org/docs/wsug_html_chunked/ChCustConfigProfilesSection.html), rerun blueprints (https://rerun.io/docs/concepts/visualization/blueprints), asammdf display files, Ellisys per-protocol column sets, PlotJuggler layouts.
- How:
  - Wireshark: a profile holds columns, colouring rules, filters, pane sizes; switched from the status bar; export/import as zip; "auto switch filter" picks a profile by matching a filter against the first packets of a file.
  - rerun: `.rbl` file, drag-drop to load, built from code, "reset to heuristic" versus "reset to default".
- Class: EXPECTED.
- Status: NEW. The widget needs a serializable view state: track order, heights, groups, colours, rules, time mode, markers.

### 25. Multi-source merge and time alignment UI
- Tools: Wireshark Time Shift (https://www.wireshark.org/docs/wsug_html_chunked/ChWorkShiftTimePacketSection.html), Foxglove multi-file (https://foxglove.dev/blog/announcing-local-multi-file-playback), asammdf, Chipmunk, lnav.
- How:
  - Wireshark: shift all by an offset; or set one packet to a known time (constant offset); or set two packets (linear correction for drift); undo all; the applied shift is visible as a field on each packet.
  - asammdf: Shift+Left/Right nudges the selected channels in time.
  - Chipmunk and lnav: detect timestamp formats and merge files into one time-ordered view.
- Class: EXPECTED.
- Status: CORE-28/TL-23 cover domains, shift and stretch. Missing: the two-anchor workflow as UI (pick an event in each domain and declare them the same instant), key nudging, undo, the offset shown per event.

### 26. Compare two captures
- Tools: Foxglove comparison mode (rows per source with A/B/C slot badges), Simulink Data Inspector compare runs (UNVERIFIED detail), SavvyCAN File Comparison, CANoe 10 "Compare Mode", ETAS MDA (same configuration applied to different measurements, UNVERIFIED detail).
- How: load a second recording as an overlay; tracks pair by name; each row shows A and B, aligned on a chosen reference event; a diff lists ids or values present in one only.
- Class: DIFFERENTIATOR.
- Status: NEW.

### 27. Gap collapsing on the time axis
- Tools: rerun ("automatically detects discontinuities... a zigzag cut in the timeline", skipped during playback), vis-timeline `hiddenDates`.
- Why: captures with hours of silence between bursts are unusable on a linear axis.
- Class: DIFFERENTIATOR.
- Status: TL-31 mentions "a table mode that removes the gaps". Missing: automatic detection with a threshold, a drawn cut mark with the skipped duration, measurements that still report real time, a toggle.

### 28. Alternative X axes: time, sequence index, another clock
- Tools: rerun timeline selector (log time, frame index, user timelines), Foxglove (timestamp source per series: log time, header stamp, custom field, publish time), SavvyCAN (timestamp or frame number).
- Class: DIFFERENTIATOR.
- Status: CORE-27/CORE-28 cover time bases. Missing: choosing which timestamp field of an event drives the axis (receive time versus device time), and index mode as a first-class axis.

### 29. Derived tracks: filter plus function, and series transforms
- Tools: Foxglove (`.@derivative`, `.@integral`, `.@delta`, `.@timedelta`, `.@abs`, `.@mul(n)`), PlotJuggler (custom transforms in Lua and Python), asammdf (`Ins` adds a computed channel), Chipmunk (a regex with a capture group over log text becomes a live chart).
- Class: EXPECTED (derivative, delta, scale), DELIGHT (regex to chart).
- Status: CORE-37 expression tracks is an idea (💡). Worth promoting: a small fixed set (delta, time delta, derivative, integral, moving average, scale/offset) covers most use without a scripting language; regex capture to numeric track is NEW and fits RockFace logs.

### 30. Plot details
- Tools: Foxglove Plot, asammdf, uPlot.
- How:
  - Foxglove downsampling keeps min/max/first/last per pixel column; the tooltip lists all series; step or linear interpolation; secondary Y axis; reference lines; right-click exports the plotted data as CSV.
  - asammdf: `F` fit, `S` stack all channels so they don't overlap, Shift+F/S for the selected ones; per-channel hex/bin/physical/raw display; value ranges with colours; `H` a fixed 0.1 s/cm zoom.
  - uPlot: bands between two series.
- Class: EXPECTED.
- Status: TL-20 lists limits, scaling, styling. Missing: step interpolation for sampled digital values, min/max-preserving decimation as a stated rule (CORE-50), stack/fit commands, value ranges to colours, per-track number format, fixed scale presets, min/max band.

### 31. Zoom and pan gesture set
- Tools: Trace Compass, Foxglove, Ellisys, asammdf.
- How:
  - Trace Compass: Ctrl+wheel zoom, W/S zoom at the pointer, A/D scroll a quarter window, right-drag zooms to a box, dragging the ruler zooms with a fixed start, `Z` zoom to selection, +/- zoom around the selection, middle-drag pans.
  - Foxglove: wheel zooms X, Shift Y only; `z` zoom tool; `r` or double-click resets.
  - Ellisys: wheel, Up/Down keys, a zoom bar; drag the scale to pan.
- Complaints (Saleae thread): wheel zoom "really slow"; keyboard zoom centres on the screen, not the pointer; small activity needs several drag-zooms.
- Class: EXPECTED.
- Status: TL-15 says "keyboard shortcuts, buttons, trackpad gestures" without content. Missing: the concrete set, zoom-to-selection, zoom-to-fit one event or track, pointer-anchored keyboard zoom, zoom history (undo zoom).

### 32. Flow / sequence chart and arrows between tracks
- Tools: Wireshark Flow Graph (https://www.wireshark.org/docs/wsug_html_chunked/ChStatFlowGraph.html), Trace Compass arrows and "follow CPU forward/backward", Wireshark related-packet marks in the list gutter.
- How:
  - Flow Graph: a vertical line per endpoint, an arrow per packet, a time column on the left; click selects the packet; limit to the display filter.
  - Wireshark gutter: bracket for first/last of a conversation, arrows for request/response, a tick for the ack of the selected packet.
  - Trace Compass: arrows drawn between rows for hand-offs; a "follow" button moves the selection along the arrow; "hide arrows".
- Class: DIFFERENTIATOR.
- Status: TBL-1 "races" covers the list gutter. NEW on the timeline: links between events on different tracks (request to response, cause to effect), follow-the-link navigation, a sequence-chart view.

### 33. Semantic zoom
- Tools: Ellisys Instant Timing (throughput and statistics drawn when zoomed out, individual packets when zoomed in), Trace Compass ("small dots indicate incomplete regions requiring zoom"), rerun (streams as dots or density).
- Class: DIFFERENTIATOR.
- Status: TL-30 density-view covers the drawing. Missing: an explicit "more here than drawn" mark, and showing rate/throughput/error-ratio for a group instead of only a count (lnav's timeline shows error/warning ratio sparklines).

### 34. Hide noise by default, show it when it is wrong
- Tools: Ellisys Details view: valid CRCs, lengths and reserved fields are hidden unless "All fields" is on, and shown automatically when incorrect. Instant Timing has display presets to hide establishment and idle traffic (polls, nulls, empty packets).
- Class: DELIGHT.
- Status: NEW: a "boring" attribute on fields and events from the decoder, a toggle, and automatic override on error.

### 35. Tooltip rules
- Tools: vis-timeline (`followMouse`, `overflowMethod` cap/flip, `delay`, template), Ellisys ("automatic packet detail quotes"), Trace Compass (name, state, duration, extra fields).
- Class: EXPECTED.
- Status: TL-35 and TL-14 cover snapping and stacking. Missing: delay, flip at screen edges, pin a tooltip to keep it open and copy from it, duration and delta-to-previous always present.

### 36. Row pivot: choose what a row means
- Tools: Ellisys Instant Timing "by master device" mode (one row per master with its slaves), Foxglove dynamic series (one row per label), SavvyCAN (one row per id).
- How: split one track into rows by a field (source address, CAN id, log module, severity) without changing the storage.
- Class: DIFFERENTIATOR.
- Status: NEW. RockFace TL-7 "split the defmt track" is the app-side instance; a generic "split by key" in the widget would cover it.

### 37. Export of a selection, and copy
- Tools: Foxglove (CSV of the plot; trim the playback range by handles or typed times; copy a link to the range), Wireshark I/O graph (save as image or CSV; copy values), Flow Graph (PDF/PNG/ASCII), PCAN Plotter (EMF/PNG).
- Class: EXPECTED.
- Status: CORE-49 export formats and CORE-19 save. Missing: scope (selected range, visible, filtered, marked only), copy rows as text, image export of the timeline, a shareable range string.

### 38. Retention / ring buffer for live capture
- Tools: CANoe "Global Buffer" (data history sized by disk, up to a 200 GB swap file, or none), rerun memory limit (UNVERIFIED), CORE-43 triggers pair with it.
- How: keep the last N seconds or bytes, drop the oldest, show the dropped range as "no longer held"; a trigger keeps a pre/post window.
- Class: EXPECTED for long runs.
- Status: NEW in CORE (the storage is append-only with no eviction); TL-26 can draw the evicted range.

### 39. Histogram of events over time, stacked by level
- Tools: lnav HIST view (stacked bars by log level and bookmarked), Kibana Discover histogram, Trace Compass histogram view (shows both the selection and the window range).
- Class: EXPECTED for logs.
- Status: TL-30 mentions a tiny histogram per clump. Missing: a stacked-by-severity or by-kind histogram as an overview layer, clickable.

### 40. Log text features
- Tools: lnav, klogg, Chipmunk.
- How: level filter; several saved searches at once, each with its own colour (Chipmunk); highlight of the matched text inside the line; sticky context header (lnav Ctrl+S); elapsed-time column (lnav `T`); breadcrumb for the current time and source; search-hit count and "hit n of m" in the status bar.
- Class: EXPECTED.
- Status: TL-39 has "text and log lines with level and module". Missing: several coloured concurrent searches, hit counter, match highlighting inside text, level threshold filter.

### 41. Timing detail inside one event
- Tools: Total Phase Details window: bit-level timing of I2C/SPI transactions, transaction timestamp and duration to ns (https://www.totalphase.com/blog/2022/03/data-center-software-series-details-window/).
- Class: DIFFERENTIATOR.
- Status: NEW as a hook: a decoder supplies sub-spans of an event (address, data bytes, ack) that the timeline draws when zoomed in and the measurement cursor can snap to. Close to finding 14.

### 42. Editable items and snapping (widget library)
- Tools: vis-timeline: `editable { add, updateTime, updateGroup, remove }`, `onAdd/onMoving/onMove/onRemove` callbacks that can veto or alter, `snap` function, background items, draggable custom time bars with a label.
- Class: DIFFERENTIATOR for an analysis widget (useful for replay/TX scheduling, user events, markers).
- Status: TL-25 covers dropping a user event. Missing: moving/resizing user items with veto callbacks, snap to events or grid, background range items as a public primitive.

### 43. Clustering of overlapping items (widget library)
- Tools: vis-timeline `cluster { maxItems, titleTemplate, clusterCriteria, showStripes, fitOnDoubleClick }`.
- How: the caller can decide which items may merge, the cluster shows a count, and double-click zooms to fit the cluster.
- Status: CORE-4 does the grouping. Missing: double-click a group to zoom to it (pairs with TL-12), and caller-controlled criteria (do not merge errors with normal events).

## Common user complaints (things to do better)

- **Live plus zoom fights**: zooming stops autoscroll and there is no "last N seconds" mode (Wireshark I/O graph, https://ask.wireshark.org/question/2358/zoom-and-autoscroll-in-io-graph).
- **Zoom couples axes**: users want time-only zoom and get both axes (https://ask.wireshark.org/questions/53461/zoom-only-time-scale-on-io-graph).
- **Scaling limits**: I/O graph historically capped at 100k points and "does not scale well with large captures" (Wireshark bug 8460, https://lists.wireshark.org/archives/wireshark-bugs/201304/msg00619.html); filtering a large capture "might take quite a long time" (Wireshark user guide).
- **Session-only state**: Wireshark time references are lost when the file closes.
- **Wheel zoom too slow, keyboard zoom centred on screen instead of pointer, repeated drag-zooms needed to reach small activity** (Saleae Logic 2 thread, https://discuss.saleae.com/t/logic-2-ux-is-a-regression-from-logic-1/2752).
- **Side panel shows only one thing at a time** (analyzers or measurements or markers); inconsistent keys (Esc/Del work on one object type and not another); no click-drag multi-select of channels (same thread).
- **Data not visible until long after capture ends**; processing options that must be chosen before capture and cannot be changed afterwards (same thread: glitch filter).
- **No manual start point for a protocol decoder**; decoder table without custom columns, weak search and filter (Saleae forum, from search results).
- **PulseView performance at small time scales (ns and below)** (from search results; UNVERIFIED beyond the snippet).
- **Limits baked in**: Foxglove State Transitions caps array expansion at 100 rows and has no delta/derivative; one enum per message definition.
- **First-match colouring surprises users**: a general rule above a specific one hides it (Wireshark documents this as a pitfall).
- **Expert info taken as a verdict**: Wireshark has to warn it is "the starting point for investigation"; severity needs context and a way to mute known-benign kinds.

## Coverage notes

- Verified from fetched primary docs: Wireshark, Foxglove, rerun, vis-timeline, uPlot, asammdf, lnav, klogg, Trace Compass, SavvyCAN, Ellisys feature tour (PDF read), CANoe/CANalyzer slides (PDF read), Total Phase, Grafana, CanKing, Tracealyzer feature page, Chipmunk README, LeCroy markers and timing calculator pages.
- UNVERIFIED or thin: CANoe State Tracker and trace delta/reference columns (no accessible help pages), LeCroy Navigator and Bus Utilization interaction details (manual pages returned only headings), PCAN-Explorer cycle-time columns, ETAS MDA, CANape/vSignalyzer, NI DIAdem cursor behaviour (only object names confirmed: band, frame, harmonic, sideband, crosshair), TRACE32 chart views, Ozone timeline gestures, rqt_bag (site blocked), Webviz, Datadog, InfluxDB Data Explorer, BUSMASTER, CSS Electronics, nRF Sniffer (it is a Wireshark plugin, so Wireshark findings apply), PlotJuggler gesture details, Kibana "surrounding documents".
- Scratch files left in `/tmp`: `een_bt02.txt`, `canoe.txt`, `lecroy.pdf` (a failed download, not a PDF).

