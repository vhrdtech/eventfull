# Tracing / profiling / observability timelines: what eventfull's FEATURES.md is missing

Read-only research, no files changed. FEATURES.md was read in full (CORE-1..51, TL-1..41, TBL-1..2, BUILD-1..4).

## How well this is sourced

- **Read directly as primary text** (full manuals, not summaries): Tracy manual v0.14.1 (ch. 5), SEGGER SystemView UM08027 v4.10 (Mar 2026), Vampir user manual.
- **Fetched docs pages** (summarised by the fetch tool, so less exact): Perfetto, Chrome DevTools, Trace Compass, Speedscope, rerun, Grafana, Honeycomb, Tracealyzer, WPA Regions of Interest, Jaeger, Unreal Insights.
- **Issue trackers**: top-upvoted issues of google/perfetto, wolfpld/tracy, rerun-io/rerun and EmbarkStudios/puffin, pulled with `gh`.
- **Not reached at all**: Instruments (one search snippet only), Superluminal, Orbit, Optick, KUtrace, magic-trace, lttng tools, `perf timechart`, Android Studio profiler, Unity profiler, Splunk, Kibana, Lightstep, Legion Prof Viewer design (its README only covers build), Firefox Profiler beyond its timeline tour, Sentry/Datadog beyond search snippets.
- Anything from memory is marked **UNVERIFIED**.

Source keys used below:
- [Tracy] https://github.com/wolfpld/tracy/releases/latest/download/tracy.pdf (section numbers given)
- [P-UI] https://perfetto.dev/docs/visualization/perfetto-ui
- [P-auto] https://perfetto.dev/docs/visualization/ui-automation
- [P-debug] https://perfetto.dev/docs/analysis/debug-tracks
- [P-deep] https://perfetto.dev/docs/visualization/deep-linking-to-perfetto-ui
- [P-large] https://perfetto.dev/docs/visualization/large-traces
- [Chrome] https://developer.chrome.com/docs/devtools/performance/reference
- [Chrome-ann] https://developer.chrome.com/docs/devtools/performance/annotations
- [TC] https://archive.eclipse.org/tracecompass/doc/stable/org.eclipse.tracecompass.doc.user/LTTng-Kernel-Analysis.html
- [TC2] https://archive.eclipse.org/tracecompass/doc/stable/org.eclipse.tracecompass.doc.user/Trace-Compass-Main-Features.html
- [SV] https://www.segger.com/downloads/jlink/UM08027
- [Vampir] https://www.olcf.ornl.gov/wp-content/uploads/2017/08/vampir-user-manual.pdf
- [Speedscope] https://github.com/jlfwong/speedscope/blob/main/README.md
- [rerun] https://rerun.io/docs/reference/viewer/timeline and https://rerun.io/docs/concepts/timelines
- [G-state] https://grafana.com/docs/grafana/latest/panels-visualizations/visualizations/state-timeline/
- [G-ann] https://grafana.com/docs/grafana/latest/dashboards/build-dashboards/annotate-visualizations/
- [G-ts] https://grafana.com/docs/grafana/latest/panels-visualizations/visualizations/time-series/
- [G-trace] https://grafana.com/docs/grafana/latest/explore/trace-integration/
- [Honeycomb] https://docs.honeycomb.io/investigate/analyze/identify-outliers/
- [Tracealyzer] https://percepio.com/hands-on-using-view-fields/
- [WPA-ROI] https://learn.microsoft.com/en-us/windows-hardware/test/wpt/regions-of-interest
- [Jaeger] https://www.jaegertracing.io/docs/latest/frontend-ui/
- [Unreal] https://dev.epicgames.com/documentation/en-us/unreal-engine/timing-insights-in-unreal-engine-5

## Ranked findings

### 1. Selection model: hover cursor, event selection and area selection as three separate things — EXPECTED, NEW
- **Who**: Perfetto [P-UI], Trace Compass [TC2], Tracy 5.2.4, Instruments (search snippet only).
- **How**:
  - Perfetto: click selects an event; plain drag over the canvas makes an *area selection* = start time + end time + list of tracks. `R` turns the selected event into an area with the event's bounds. Esc or a click on empty space clears. A bottom drawer (`Q` toggles) shows "Current Selection" and per-track-kind aggregations of the area.
  - Trace Compass keeps *selection range* and *window range* as two separate synced values; Shift+click or Shift+arrows extend the selection.
- **Why**: every aggregate, measurement, export and "limit to" needs one notion of "these tracks, this interval". FEATURES.md has no selection at all (TL-12 notes that clicks do nothing).
- **In FEATURES.md**: only loosely CORE-23 aggregate-operators (the engine) and TL-24 comments-annotations ("measurements"). The selection model itself is missing.

### 2. Aggregated details of an area selection, linked panel — EXPECTED, NEW (engine partly CORE-23, CORE-41)
- **Who**: Perfetto [P-UI]; Chrome Summary / Bottom-up / Call tree / Event log tabs scoped to the selection, filterable by name and minimum duration [Chrome]; Vampir summary charts recompute for the zoomed interval (manual 3.3); Unreal panels "linked to the selected time range" [Unreal].
- **How**: the selection drives a table per track kind: count, total and mean duration per event kind, and for counters min / max / avg / delta. An "event log" tab lists the raw events in the range chronologically.
- **Missing in FEATURES.md**: a selection-details panel API, and the rule that every analysis view can be scoped to selection or to the window.

### 3. Drag-to-measure, time reference, snapping — EXPECTED, partial
- **Who**: Tracy 5.2.4 (left-drag shows the time measurement of the dragged region); Vampir 4.1 (Ruler is on during every zoom drag; Shift+drag measures without zooming); SystemView (`R` toggles the selected event as *time reference*, later events show time relative to it, several references allowed, Ctrl+Shift+R clears; hover on an activity shows a ruler marking its span).
- **Complaint behind it**: Perfetto issue #154 "Snap to region boundaries".
- **Why**: "how long between this edge and that frame" is the most common question on a protocol trace.
- **In FEATURES.md**: TL-24 comments-annotations names "measurements", TL-22 time-modes-indicator names "M+ since a marker". Missing: the gesture, snapping to event edges, persistent measurement cursors, and delta-to-reference in the event table (TBL-1 event-table-view).

### 4. A visual language for "too small to draw" — EXPECTED, partial
- **Who**: Tracy 5.2.3 and 5.2.3.4; Perfetto mipmap commits (https://flutter.googlesource.com/third_party/perfetto/+/1eae2b1826d48b2a286e371d15fb51ede1c6eae8 and .../+/7c8d0847dca8a2be90da1be4c05c1889fd1d96d2); Vampir 4.1.1.
- **How**:
  - Tracy: collapsed items get a preset minimum width, a zig-zag pattern, and the *number* of merged zones printed in place of the name. Messages are an outline triangle, filled when several share a spot. Plot points are small rectangles, filled when several coincide.
  - Tracy gotcha (seen in a commit note via search): the size used for the collapse decision must not be clamped to the viewport, or items flicker into collapse at the screen edges.
  - Perfetto: sub-pixel slices are quantised to 1 px, and per pixel the slice with the *largest duration* is the one drawn.
  - Vampir: aggregated messages are a "burst" circle, larger and darker with more messages; clicking it marks the receivers. Coinciding markers of different types are a tri-coloured triangle.
  - Tracy locks: contended regions always draw over uncontended ones when zoomed out, so severity wins a merge.
- **In FEATURES.md**: CORE-4 segmentation counts per window, TL-30 density-view, TL-35 hover-snapping. Missing: one consistent "this is aggregated, zoom in" glyph with the count, the representative-pick rule (longest or most severe, not first), and the edge-stability rule.

### 5. Counter and analog drawing with a min / avg / max envelope — EXPECTED, partial
- **Who**: Vampir 4.1.3; Tracy plots 5.2.3.4; Perfetto "CounterMipmap" (https://flutter.googlesource.com/third_party/perfetto/+/5045687984fb3e60bbbb3a2ff7a910066b9ec723).
- **How**:
  - Vampir: when several samples fall on one pixel, a max line (red), an avg line (yellow) and an optional min line (blue) are drawn; they merge into one when zoomed in; real data points can be switched on.
  - Tracy: the plot label shows y-range and number of visible points; min and max of the *visible* window are printed on the axis; a global plot-height slider.
  - Grafana: connect-nulls Never / Always / Threshold, soft min/max, log and symlog [G-ts].
- **In FEATURES.md**: CORE-50 bucket-downsampling holds the data, TL-20 analog-track the plot. Missing: envelope drawing, y-range following the visible window versus fixed, point markers when sparse, gap policy, step versus linear.

### 6. A concrete keyboard map — EXPECTED, partial
The de-facto standard across this family:
- `W`/`S` zoom, `A`/`D` pan: Perfetto, Chrome, Tracy 5.2.4, Trace Compass, Speedscope. Trace Compass: W/S centred on the cursor, A/D move a quarter window [TC].
- `F`: fit or centre the selection [P-UI].
- `.` and `,`: next / previous event on the same track (Perfetto), next / previous marker (Trace Compass).
- Left/right arrows: previous / next state change; Shift+arrows extend the selection; up/down change row [TC].
- `+`/`-` zoom; Ctrl+`+`/`-` vertical zoom [TC]. `0` fits everything [Speedscope]. `G` toggles gridlines [TC]. `?` lists hotkeys [P-UI].
- Ctrl+F find, Enter / Shift+Enter next / previous [Chrome, Speedscope].
- Tracy: Ctrl makes wheel zoom finer, another modifier makes it faster (the key glyph was lost in the PDF text).
- SystemView: `F` = forward to the next activity of the same context, Ctrl+G go to event number, Ctrl+Shift+G go to timestamp, zoom presets in 1-2-5 steps from 10 µs to 100 s.
- **In FEATURES.md**: TL-15 pan-zoom-controls says only "keyboard shortcuts"; TL-27 jump-navigation covers the jumps. Missing: this map, and zoom presets.

### 7. Mouse and trackpad schemes, a user-selectable navigation style — EXPECTED, partial
- **How**:
  - Chrome ships two styles: "Classic" (wheel zooms, Shift+wheel scrolls vertically) and "Modern" (wheel scrolls vertically, Shift+wheel horizontally, Ctrl/Cmd+wheel zooms) [Chrome].
  - Perfetto: Ctrl+wheel zooms, Shift+drag pans, plain drag selects.
  - Tracy: right-drag pans both axes, middle-drag selects a range to zoom to, Ctrl+middle-drag zooms out, middle-click on an item or label zooms to its extent.
  - Trace Compass: right-drag zooms to a region, middle-drag or Ctrl+left-drag pans, Shift+Ctrl+wheel zooms vertically.
  - Grafana: double-click zooms out to twice the range [G-ts].
- **Why**: users arrive with muscle memory from one tool; the tools disagree on whether a plain drag pans or selects.
- **In FEATURES.md**: TL-15 names "trackpad gestures". Missing: the pan-versus-select choice, zoom-to-dragged-range, zoom-to-item, vertical zoom.

### 8. Zoom history — DELIGHT, NEW
- **Who**: Vampir 3.3 (Ctrl+Z / Ctrl+Shift+Z undo and redo of zoom, the menu names the action to be undone); Chrome breadcrumbs (after zooming into a selection a breadcrumb chain builds up; click one to return) [Chrome]; Tracy 5.23 ("Add annotation" in the list saves the current viewport as a named annotation with a Zoom button).
- **Why**: deep zooming across nine orders of magnitude loses context all the time; "back" is the cheapest fix.

### 9. Links between events (flows, causality arrows) — DIFFERENTIATOR, NEW as data model and drawing
- **Who**: Perfetto (arrows drawn only when one end is selected) [P-UI]; Chrome (user-made links, see 20); Trace Compass [TC]; Tracy 5.2.3.4; SystemView 3.2; Unreal task-relation arrows.
- **How**:
  - Trace Compass: arrows toggle, "Follow CPU forward / backward" jumps along the arrow, and an "optimise" action reorders rows to minimise arrow length.
  - Tracy: hovering a thread draws one line connecting all its slices across CPU cores, plus lines starting with a filled circle for wake-ups, coloured by wait reason; a click locks the highlight so the view can be panned.
  - SystemView: context switches drawn as connection lines.
- **Demand**: Tracy issue #149 "Flow events support" is still open.
- **Why here**: request to response, write to ACK, IRQ to handler to log line, decoder-output event to its source bytes on another track.
- **In FEATURES.md**: CORE-44 causality-analysis is inference only; TBL-1 event-table-view has "races". Missing: a link primitive in core (event ref to event ref, typed), arrows on selection or hover only, follow-link navigation, lock-highlight-while-panning.

### 10. Nested slices and depth on one track — EXPECTED in this family, NEW
- **Who**: Tracy 5.2.3.4; Chrome [Chrome]; Speedscope; Unreal (event depth limit).
- **How**:
  - Tracy: child zones stack in lanes below the parent. A row of dots under the track label limits displayed depth: hover a dot to preview the cut line, middle-click to apply or remove.
  - Chrome: `H` hides a function, `C` hides its children, `R` hides repeating children, `U` resets.
  - Speedscope: `R` collapses recursion; "left heavy" and "sandwich" are aggregated views of the same data.
- **Why here**: transaction > frame > field > bit, or a defmt span > nested logs.
- **In FEATURES.md**: nothing. CORE-7 repeating-sequence-detection writes groups to another track; TL-16 resize-tracks mentions "a changed layout for richer data". Missing: parent/child lanes inside one row, auto row height from depth, a depth-limit control.

### 11. Pinned tracks — EXPECTED, NEW
- **Who**: Perfetto (pin icon in the track shell pins to the top; drag-and-drop between the pinned and scrolling areas, per commit https://flutter.googlesource.com/third_party/perfetto/+/e7b32e55e3155deb54358fcf4f71e5df365fd648); Instruments pins to the bottom (search snippet).
- **Complaint**: Perfetto #384, the pinned area needs its own scrollbar when it grows.
- **In FEATURES.md**: TL-17 track-side-panel, TL-18 reorder-tracks and TL-19 track-groups don't mention pinning.

### 12. Track finder, filter, auto-hide of empty tracks — EXPECTED, NEW
- **How**:
  - Perfetto: Ctrl+P opens a fuzzy track finder; a filter box takes comma-separated name terms, is non-destructive, and has "Clear All Filters" [P-UI].
  - Tracy 5.4: tracks with nothing to show at the current zoom are hidden by default ("Draw empty labels" off). A visible-threads list has drag reorder and Sort. An orange reminder icon in the notification area appears for each kind of thing that is hidden; clicking it re-enables (5.2.1.1).
  - Trace Compass: "Hide Empty Rows", "Show Active Threads Only" [TC]. Tracealyzer: "Hide Inactive Actors" [Tracealyzer]. Firefox: hide / isolate track from a context menu.
- **Why**: IOWeaver with per-ID sub-tracks and RockFace with tracks per MCU will pass 50 rows quickly.

### 13. Every action a named command: palette, hotkeys, macros, startup commands — DIFFERENTIATOR, NEW
- **Who**: Perfetto [P-auto].
- **How**: Ctrl+Shift+P, or `>` in the omnibox, opens a fuzzy palette. Commands have reverse-domain ids and string arguments (`PinTracksByRegex`, `AddDebugSliceTrack`, `CreateWorkspace`, `CopyTracksToWorkspaceByRegexWithAncestors`, `RunQueryAndShowTab`). *Startup commands* are a JSON array run on every open; *macros* are named sequences. Both can be shared from a server and passed in a URL.
- **Complaint**: Perfetto #3085, macro sharing was awkward before that.
- **Why here**: one command registry gives the host app hotkey rebinding, a palette, scripted set-up ("open this capture with these tracks pinned"), and kittest tests that drive commands rather than pixels.

### 14. Workspaces and saved layouts — DIFFERENTIATOR, NEW
- **Who**: Perfetto workspaces: alternative track trees built by copying tracks, including by regex with ancestors [P-auto]. rerun blueprints: view layout kept separate from data, settable from code — UNVERIFIED, the docs page returned 404.
- **Complaint**: Tracy #712 "Ability to save profiler config/options?"; Tracy 5.4 added "Save current options as defaults".
- **Missing in FEATURES.md**: a serialisable layout (order, heights, pinned, hidden, groups, colour mode) separate from the capture, with several named layouts per capture.

### 15. Time-range limits as named scopes — DIFFERENTIATOR, NEW
- **Who**: Tracy 5.3, 5.24.
- **How**: Ctrl+left-drag marks an extent with a blue striped pattern and opens a menu: "Set time range for: Find zone / Statistics / Flame graph / Wait stacks / Memory / Frame statistics" or "Add annotation". Right-click on a zone, section or frame does the same with that item's extent. Each analysis window has its own limit, drawn as a striped region in a matching colour and only while that window is open. Edges are draggable. The limits window offers Focus, "Limit to view", "Copy from annotation / section / another limit".
- **Why**: "statistics only for the time after the reset", without losing the view.

### 16. Duration and period histogram with two-way link to the timeline — DIFFERENTIATOR, partial
- **Who**: Tracy 5.7.
- **How**: pick an event kind, get a histogram of the duration of all occurrences.
  - Options: log count axis, log time axis, "cumulate time" (bars are total time, not count), minimum values per bin to cut outliers.
  - Left-drag on the histogram selects a duration range: the occurrence list is filtered, and on the timeline the in-range occurrences are highlighted bright blue and the rest yellow. Right-click resets.
  - Group by thread / user text / parent; clicking a group overlays it on the histogram.
  - Stats: mean, median, mode, σ, coefficient of variation, P75, P90, P99, P99.9; mean and median drawn as vertical bars.
  - Hovering an occurrence on the timeline pulses its histogram bin.
- **Why here**: jitter of a periodic CAN message, response-time distribution, "show me the 0.1% slowest".
- **In FEATURES.md**: CORE-41 kind-statistics has counts and frequency, CORE-23 aggregate-operators the basics. Missing: distributions of duration and of inter-arrival time, percentiles, and the histogram-to-timeline link.

### 17. Intervals defined by start / stop event pairs — DIFFERENTIATOR, partial
- **Who**: WPA Regions of Interest: an XML file names a region by a start event and a stop event, with regex support, and the regions appear as their own graph; overlapping definitions conflict [WPA-ROI]. Tracealyzer "interval field" for intervals and state machines, and "actor instances" (one execution from trigger to finish, used for timing statistics) [Tracealyzer, plus a search snippet]. Tracy sections with reconstructed hierarchy (5.2.3.3). Chrome `performance.measure` spans.
- **In FEATURES.md**: CORE-45 state-tracks, CORE-47 virtual-events, CORE-46 structural-search. Missing: the simple declarative form (event A ... event B, matched on a field, becomes an interval with a label; nestable; saved with the layout), and using the result as a selection source, a limit (see 15) and a histogram input (see 16).

### 18. Cycle and frame markers with a per-cycle overview bar — DIFFERENTIATOR, NEW
- **Who**: Tracy 5.2.2 and 5.2.3.2; Trace Compass marker sets [TC2].
- **How**:
  - Tracy: "frame sets" are a row under the ruler. Label text degrades with width: "Frame 312 (6.99 ms)", then only the time, then nothing, then zig-zag. Frame separators are projected down over all tracks. Middle-click zooms to a frame.
  - The frame-time graph is one bar per frame: height = duration, colour by target (blue under half the target time, green under target, yellow under twice, red beyond), target lines drawn. When zoomed out, a column takes the *max* of the merged frames. A violet box marks the frames currently visible; click or drag navigates.
  - "Draw frame targets" paints the overrun part of a frame red on the timeline.
  - Find-zone can recolour the bars with the time one event kind took per frame (5.7.2).
  - Trace Compass: periodic marker sets from an XML file (period, offset, sub-markers) drawn over time graphs.
- **Why here**: control-loop ticks, CAN SYNC cycles, a sample period; "jump to the worst cycle" is one click.
- **In FEATURES.md**: TL-32 striping and TL-33 timing-overlay are near; CORE-36 periodic-data-tracks is storage. The cycle ruler and the overview bar are not there.

### 19. Live "follow" semantics and trigger-driven display — EXPECTED, partial
- **How**:
  - Tracy 5.2.1: Pause / Resume, where Resume offers "newest three frames" or "use current zoom level"; any timeline action except a zoom change pauses following. The message list auto-scrolls, stops when the user scrolls up and resumes when scrolled back to the end (5.5).
  - SystemView 3.12: Manual scroll, Auto scroll (selection updated every 100 ms), *continuous trigger* (always select the latest event matching a condition in a chosen context) and *single trigger* (fire once, then fall back to manual). The cursor can be fixed at 0-100% of the window width in 10% steps, keys `0`-`9`.
  - rerun: follow and playback controls [rerun].
- **In FEATURES.md**: TL-29 rollback-slider, TBL-1 "stick to the end", CORE-43 triggers. Missing: what breaks and restores follow, keep-zoom while following, where "now" sits in the window, and trigger modes that drive the *view* like a scope.

### 20. Annotations: what the list item doesn't say — EXPECTED, partial (TL-24 comments-annotations)
- **Chrome** [Chrome-ann]: three kinds. Double-click an entry and type to label it; double-click the first entry, click the arrow next to it, then click a second entry to connect the two; Shift-drag labels a time range. A sidebar tab lists them (hover to delete, double-click to edit, "Hide annotations" checkbox). They are saved *inside* the trace file.
- **Tracy** 5.3.1, 5.22, 5.23: a new annotation gets a random name so it is distinguishable; colour per annotation; the list has visible / edit / zoom / remove (remove needs Ctrl held); stored in a *sidecar* file, not the trace.
- **Grafana** [G-ann]: Ctrl/Cmd+click for a point, Ctrl/Cmd+drag for a region, tags, tag filters (match all / any), and *annotation queries* that produce annotations from a data source, drawn as vertical lines on every panel.
- **Trace Compass**: bookmarks with colour, a marker axis lane where clicking a marker selects its range, `.` / `,` to step [TC].
- **Perfetto**: `M` marks the selection, Shift+M makes it persistent, a click on the ruler drops a flag with editable text and colour — UNVERIFIED, not found in the fetched docs.
- **Missing in TL-24**: the three anchors (event, instant, range), a marker lane under the ruler, a list panel, tags, annotations generated by a query or search, and the decision file versus sidecar (ties to CORE-19 save-load-file-format).

### 21. One shared time cursor, selection and hover across all views — EXPECTED, NEW as API
- **How**:
  - Tracy: a vertical line under the pointer across all tracks (5.2.4); hovering a row in the message list highlights it on the timeline; a click centres the timeline (5.5).
  - Trace Compass: all time-based views of a trace share window range and selection; "Follow time updates from other traces" is opt-in; views can be pinned to a trace or cloned to show another range [TC2].
  - SystemView: timeline, events list, CPU load and contexts windows always sync; the label of the context under the marker is highlighted.
  - Grafana shared crosshair / tooltip across panels — UNVERIFIED, a dashboard setting not on the fetched page.
- **In FEATURES.md**: TBL-1 has click-row-to-jump only. Missing: a small shared state object (cursor time, hovered event, selection, window) that several `TimelineView`s, the table and the app's own widgets read and write; two timeline views of the same data at different zooms.

### 22. Playhead with play / speed / loop that drives "state at time T" — DIFFERENTIATOR, partial
- **Who**: rerun time panel: play, pause, step, speed multiplier, loop the whole recording or only the selected time range; views show the latest value at the playhead [rerun]. Tracy frame-image playback with "Sync timeline", Loop and "Limit frame range" copied from an annotation (5.20).
- **In FEATURES.md**: TL-29 rollback-slider is a virtual end of capture. Missing: playback speed, step by event, loop over a selection, and a "latest value at T" query for the app's register viewer and gauges.

### 23. Search UI contract — EXPECTED, partial
- **How**:
  - Chrome: Ctrl+F; Enter / Shift+Enter; toggles for match case, regex, whole word [Chrome].
  - Trace Compass: `/` opens a filter with regex and `&&`, `||`, `!`; non-matching events are *dimmed*; up to four filters can be saved [TC2].
  - Tracy message filter: comma-separated terms, a leading `-` excludes, plus severity and thread toggles (5.5).
  - Grafana Tempo and Jaeger: span filters with "show matches only" and next / previous [G-trace].
  - Result ticks on the overview or scrollbar — UNVERIFIED for Perfetto and Chrome.
- **In FEATURES.md**: CORE-24 query-filter, TL-27 jump-navigation, TL-28 highlight-and-dim. Missing: the find bar with "n of m", a dim-versus-hide toggle, saved filters, exclusion syntax, result ticks on the overview (TL-21).

### 24. Hover highlights all events of the same kind — DELIGHT, partial
- **Who**: Tracy: hovering a zone outlines every zone with the same source location in white; hovering a lock highlights it in all threads (5.2.3.4). Unreal highlights same-name events [Unreal]. Chrome "Dim 3rd parties" checkbox [Chrome].
- **In FEATURES.md**: TL-28 highlight-and-dim is search-driven; hover dimming exists. Missing: instant same-kind outline on hover (same CAN id or I2C address), with the kind key supplied by the decoder.

### 25. Runtime-switchable colour modes with rules — EXPECTED, partial
- **How**:
  - Tracy 5.4: zone colours Disabled / "Thread dynamic" (thread id + depth) / "Source location dynamic" (name + depth); "Ignore custom" forces the scheme over colours set in code; "Inherit parent colors" passes a colour down to children, slightly darker.
  - Vampir 4.1.4: a counter metric overlaid on the master timeline as colour, with an opacity slider and a custom colour scale.
  - Grafana state timeline: colour from value mappings or thresholds, legend built from them [G-state].
  - Colour by name hash in Perfetto and Speedscope — UNVERIFIED.
- **In FEATURES.md**: TL-40 colour-by-event-type, TL-2. Missing: the user switching the mode per track at run time (by kind hash, by flags, by duration, by a numeric field with a scale), a legend, depth shading, a severity-wins rule when merging.

### 26. Label fitting and name shortening — EXPECTED, NEW
- **Who**: Tracy 5.4 "Zone name shortening": Disabled / Minimal length / Only normalize / As needed / As needed + normalize, where steps are applied only until the name fits. Frame labels degrade in four steps (see 18). Grafana "Show values: Auto / Always / Never" and alignment [G-state].
- **Complaint**: Perfetto #142 wanted the untruncated name and timing on hover.
- **For eventfull**: the decoder returns several label lengths ("0x123 [8] 01 02..", "0x123", "123") and the widget picks the longest that fits.

### 27. State-track rules — EXPECTED, partial (TL-39 builtin-track-renderers, CORE-45 state-tracks)
- **Grafana** [G-state]: merge equal consecutive values; "Connect null values" Never / Always / Threshold; "Disconnect values" above a threshold, so a state stops being drawn when no update came for too long; row height as a fraction; pagination of rows.
- **Tracy** context-switch strip: green running, red waiting, blue waiting and migrating, bronze in the run queue; dotted region for suspended (5.2.3.4).
- **SystemView** 3.2: ready-but-not-running is a light grey bar until execution starts; a task's lifetime has a light background from creation to termination; rows ordered by priority; first row is a "unified" row with all activity; last row is idle.
- **Missing**: hold / timeout policy for a state, an "unknown" look, pending states, lifetime background.

### 28. What a collapsed group or compact track draws — EXPECTED, partial (TL-19 track-groups)
- **Who**: SystemView unified first row. Tracealyzer scheduling field in Gantt / compact / merged modes; collapsed fields stay as a single column [Tracealyzer]. Unreal compact mode. Tracy: labels collapse, and middle-click on a label zooms to the extent of its contents. Perfetto collapsed-process summary track — UNVERIFIED.
- **Missing**: a merged summary lane for a collapsed group (activity or density, worst flag), and a compact row height per track.

### 29. Collapsing dead time on the axis — DIFFERENTIATOR, partial
- **Who**: rerun detects discontinuities on the active timeline, draws them as zig-zag cuts and skips them during playback; options are a pending request [rerun]. Tracy dims where no profiling was done (5.2.3).
- **In FEATURES.md**: TL-26 capture-ranges draws ranges, TL-31 transpose-waterfall has a gap-less table mode. Missing: a broken time axis on the horizontal timeline for sleep / wake devices and long idle captures, and what the ruler and measurements say across a cut.

### 30. Several time axes for the same events, including a sequence axis — DIFFERENTIATOR, partial
- **Who**: rerun: every row can carry several timelines (`log_time`, `log_tick` as a sequence, user ones such as `frame_idx` or `sensor_time`); the viewer switches which one is the X axis; static data belongs to all [rerun concepts]. SystemView: "Display Target Time" versus "Display Recording Time".
- **In FEATURES.md**: CORE-28 clock-domains, CORE-29 wall-clock-timestamps, CORE-27 sub-ns-timebase, TL-22, TL-23. Missing: one event holding both device time and host receive time, a pure order axis (event index, equal spacing), and switching the whole view between them.

### 31. Compare and align two captures — DIFFERENTIATOR, NEW
- **Demand**: the most upvoted Perfetto issue by far, #2780 "comparing two different traces in the UI" (63 👍, open); #1018 merging traces; Tracy #203 multiple traces in one window (open).
- **How**:
  - Vampir 6.3: traces stacked in one view; Ctrl-drag a trace in the navigation bar for coarse shift, Ctrl-drag in the timeline for fine shift; "Set / Reset Time Offset" in the context menu.
  - Tracy 5.8: open a second trace as reference; overlaid histograms (yellow current, red reference); "link selection" picks the same kind in both; "Normalize values" for unequal counts; differences as absolute and relative, with "less / more" coloured by significance; each trace limited to a range copied from annotations.
- **In FEATURES.md**: CORE-28 can shift domains; comparing a good run with a bad run isn't there.

### 32. Ruler labelling for deep zoom — EXPECTED, partial (TL-22 time-modes-indicator)
- **Tracy** 5.1, 5.2.3.1: the leftmost ruler label is the absolute time of the window start ("+13.76 s"), the ticks are offsets from it ("20 µs, 40 µs"); labels are dropped when there is no room; hovering the ruler shows the exact timestamp. Values adapt (123 ns, 123.45 µs, 1:23.4, 1d12:34:56), and where precision matters an alternative form joins h:m:s with full ns and digit grouping: "1:23 456,789,012 ns".
- **Missing in TL-22**: the origin-plus-offset scheme and digit grouping. A grid rewrite along these lines also covers the TL-7 overflow.

### 33. Overview strip: content and gestures — EXPECTED, partial (TL-21 overview-track)
- **Vampir** 3.4: the zoom toolbar shows a summary of the whole trace with the current window as a rectangle; drag its edges to resize, drag the body to move, wheel to zoom, double-click to reset.
- **Tracy** frame graph: left click or drag focuses, right-drag scrolls, wheel zooms. Chrome: drag in the overview to select a portion; hover shows a screenshot. Speedscope minimap: drag to set the range. Jaeger minimap [Jaeger].
- **Missing in TL-21**: what is drawn there (density, worst flag per column, annotations, search hits, capture gaps) and the reset gesture.

### 34. Tracks from a query, with pivot — DIFFERENTIATOR, partial
- **Who**: Perfetto debug tracks [P-debug]: any query result with ts + dur + name becomes a slice track, or ts + value a counter track; columns are mapped by dropdown; zero duration becomes an instant; "Pivot on" a column creates one track per distinct value; new tracks appear pinned at the top.
- **In FEATURES.md**: CORE-25 sql-query, CORE-47 virtual-events, CORE-37 expression-tracks. Missing: "result set to track" as a one-step action, the pivot (one track per CAN id from a single query), and a counter track from a query.

### 35. Rendering architecture notes not in FEATURES.md — partial
- **Perfetto**:
  - Queries run in a separate engine (WASM in the browser, about 2 GB limit, or a native `trace_processor` over HTTP / WebSocket RPC on port 9001) [P-large].
  - Tracks ask a mipmap operator backed by a segment forest for "one item per pixel bucket" (commits in 4 and 5).
  - Stale data is drawn stretched while a fetch is pending, and bucket sizes are quantised so results are reused during zoom — UNVERIFIED, from memory of the UI source.
- **Tracy**: per-kind draw toggles are the documented answer "when profiler performance drops" (5.4); pulsing dots show background work still running (5.2.1.1); frame columns take the max when merged.
- **In FEATURES.md**: CORE-4, CORE-26, CORE-33, CORE-42, TL-5. Missing: (a) the per-bucket *representative* (longest or most severe) as part of the segmentation result, not only a count; (b) track data prepared off the UI thread with the last result kept for drawing; (c) bucket widths snapped to a fixed ladder so cache hits survive zoom animation; (d) a visible "still computing" state.
- **Legion Prof Viewer** tile-based loading: UNVERIFIED, could not reach a design text.

### 36. Shareable view state and stable event references — DIFFERENTIATOR, NEW
- **Who**: Perfetto URL parameters `visStart` / `visEnd` (ns), `ts` + `dur` to select an event ("deliberately NOT by slice ID because slice IDs are not stable"), `query`, `startupCommands`, and an `appStateHash` restoring zoom and selection [P-deep]. Jaeger URL flags for embedding (`uiTimelineHideMinimap`, `uiTimelineCollapseTitle`) [Jaeger].
- **Complaint**: Perfetto #525 deep linking, #2551 link sharing for third parties.
- **For a library**: a serialisable view state (window, layout, selection, annotations) plus an event reference of (track, start, duration) that survives a reload. The host app turns it into a link or pastes it into a bug report.

### 37. Outlier explanation, "BubbleUp" — DELIGHT, NEW
- **Who**: Honeycomb [Honeycomb].
- **How**: draw a box around odd points on a heatmap; for every field the tool charts the value distribution inside the selection (yellow) against the baseline outside (blue), ranks fields by how much they differ, and a click on a value adds a filter.
- **Why here**: select the slow responses or the error frames and get "all of them have DLC=3 / come after ID 0x2A0". A concrete, cheap form of CORE-44 causality-analysis.

### 38. Log messages on a track: glyph and list link — partial (TL-39)
- **Tracy** 5.2.3.4, 5.5: a message is a triangle on the thread separator line, filled when several coincide; the list has columns time / thread / message; hover highlights on the timeline, click centres; filter by text, thread, severity (Trace / Debug / Info / Warning / Error / Fatal). Unreal draws log markers and bookmarks as vertical lines [Unreal].
- **Missing in TL-39**: the thin marker lane, severity filter, two-way hover with the log table.

### 39. Critical path in a span tree — DELIGHT, NEW, low priority
- **Who**: Grafana Tempo: the critical path is a darker segment in the span bar, with a "Show critical path only" filter [G-trace]. Jaeger `criticalPathEnabled` [Jaeger]. Only relevant once links (9) and nesting (10) exist.

### 40. Export of the view as an image — DELIGHT, NEW
- **Who**: Trace Compass exports the time graph as PNG [TC]. rerun #2305 "API for saving screenshots and animations" had 17 👍. CORE-49 import-export-formats covers data only.

### 41. Per-view time range for plots — partial
- **Who**: Grafana time series: drag to zoom, drag the X axis to pan [G-ts]. rerun "visible time range" per view — UNVERIFIED for details; rerun #723 shows it is hard to get right.
- **For TL-20 analog-track**: decide whether a separate plot canvas follows the timeline window, shows a trailing window, or shows everything.

### 42. Label generation and assistants — FYI
- Chrome offers "Generate label" for an annotation from the stack context [Chrome-ann]. Tracy ships "Tracy Assist", a chat that searches the manual and reads profile data (manual ch. 6). Not a widget feature; the command registry (13) and query engine (CORE-24, CORE-25) are what would make it possible later.

## Common complaints about these tools (do better)

From issue trackers and the tools' own docs:
- **No comparison of two traces**: Perfetto #2780 (63 👍, by far the top issue), #1018 merge traces, #2781 traces from different machines; Tracy #203 (one trace per window).
- **No snapping when measuring or selecting**: Perfetto #154.
- **Truncated names with no way to read the full text**: Perfetto #142.
- **Pinned area that grows past the screen and can't scroll**: Perfetto #384; a commit also notes tall pinned tracks hid their own unpin button.
- **Track and process ordering felt random or broken**: Perfetto #378, #555, #764. eventfull's TL-13 random-row-order is the same class.
- **Automation and settings hard to share or keep**: Perfetto #3085 (macros), Tracy #712 (options).
- **Links that don't survive**: Perfetto #525, #2551; event ids not stable across versions [P-deep].
- **Browser memory ceiling of about 2 GB**, in-memory size 2-4x the file [P-large].
- **No flow / causality arrows in Tracy**: #149 open since early on; #398 and #936 for fibers and coroutines.
- **No "limit everything to this zone"** as a quick action: Tracy #729.
- **Annotations live in a sidecar**, so they get lost when a trace is passed on (Tracy 5.3.1). Chrome puts them in the file.
- **Drawing slows on busy views**, and the documented answer is to switch element kinds off (Tracy 5.4).
- **puffin**: project looks unmaintained (#242, top issue), merged child scopes give a skewed timeline (#106), no thread relationships (#174), no text logs (#171).
- **rerun**: visible time range is unreliable (#723), no log scale (#6773), no arbitrary X axis in plots (#8286); gap-collapsing options still pending per its docs.
- **SystemView**: buffer overflows lose events during continuous recording (FAQ in the manual), and where data was lost needs to be shown clearly (CORE-48 late-events-backfill and TL-26 capture-ranges are the right place).

UNVERIFIED (from experience, no source fetched):
- Perfetto's plain wheel not zooming and plain drag not panning trips up new users.
- Tracy leans on the middle mouse button, awkward on trackpads.
- Chrome DevTools slows on long recordings.
- Trace Compass carries the weight of the Eclipse workbench.

## Local scratch files

Manual text used for the quotes, in RAM scratch space: `/tmp/tlres/tracy.txt`, `/tmp/tlres/sv.txt`, `/tmp/tlres/vampir.txt` (and the PDFs beside them).

