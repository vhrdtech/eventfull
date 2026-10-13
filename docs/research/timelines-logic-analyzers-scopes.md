# Missing from FEATURES.md: logic analyzers, scopes, waveform viewers, power analyzers

Read-only research; no files changed. FEATURES.md was read in full. The biggest gap is that it has no cursor, marker-pair or selection concept at all: "measurements" is one word inside TL-24 comments-annotations, and TL-35 hover-snapping covers hover only. Almost every tool in this family is built around those three.

**Verification caveat.** Pages were read through a summarising fetcher, so exact keys are as the summary reported them. Items marked UNVERIFIED come from my own knowledge of the tool, with no page confirmed. Not reachable: Saleae ideas board (vote counts), Digilent WaveForms manual (403), Nordic PPK2 docs (404), Otii manual pages (404), Intel Signal Tap page. Verdi, SimVision and Questa returned nothing usable.

## Sources (referenced by tag below)

- **PV** PulseView manual: https://sigrok.org/doc/pulseview/unstable/manual.html
- **PVW** PulseView wiki: https://sigrok.org/wiki/PulseView
- **SU** Surfer docs: https://docs.surfer-project.org/book/print.html
- **SUC** Surfer changelog: https://gitlab.com/surfer-project/surfer/-/raw/main/CHANGELOG.md
- **GW1** GTKWave main window: https://gtkwave.github.io/gtkwave/ui/mainwindow.html
- **GW2** GTKWave menus: https://gtkwave.github.io/gtkwave/ui/menu.html
- **GW3** GTKWave extras: https://gtkwave.github.io/gtkwave/ui/extras.html
- **SA-M** Saleae measurements and markers: https://www.saleae.com/support/logic-software/viewing-and-analyzing-data/measurements-timing-markers
- **SA-N** Saleae navigation: https://www.saleae.com/support/logic-software/viewing-and-analyzing-data/navigating-your-data
- **SA-T** Saleae time bar: https://www.saleae.com/support/logic-software/viewing-and-analyzing-data/time-bar-settings
- **SA-D** Saleae data table: https://www.saleae.com/support/logic-software/viewing-and-analyzing-data/data-table-and-terminal
- **SA-P** Saleae analyzers: https://www.saleae.com/support/logic-software/viewing-and-analyzing-data/using-protocol-analyzers
- **SA-G** Saleae glitch filter: https://www.saleae.com/support/logic-software/viewing-and-analyzing-data/software-glitch-filter
- **SA-C** Saleae compare FAQ: https://www.saleae.com/support/logic-software/viewing-and-analyzing-data/how-can-i-compare-signals-from-different-captures
- **SA-UX** "Logic 2 UX is a regression" thread: https://discuss.saleae.com/t/logic-2-ux-is-a-regression-from-logic-1/2752
- **SA-POLL** Saleae marker poll: https://discuss.saleae.com/t/your-input-needed-timing-marker-user-interaction-poll/679
- **SA-REL** Saleae 2.3.17 thread: https://discuss.saleae.com/t/logic-2-3-17/872
- **DS** DSView User Guide: https://gotronik.pl/images/DSView_User_Guide.pdf (sections 2.6-2.8)
- **VI-C** Vivado cursors: https://docs.amd.com/r/en-US/ug900-vivado-logic-simulation/Using-Cursors
- **VI-R** Vivado floating ruler: https://docs.amd.com/r/en-US/ug900-vivado-logic-simulation/Using-the-Floating-Ruler
- **VI-M** Vivado markers: https://docs.amd.com/r/en-US/ug900-vivado-logic-simulation/Using-Markers
- **VI-A** Vivado analog: https://docs.amd.com/r/en-US/ug900-vivado-logic-simulation/Using-Analog-Waveforms
- **LC** LeCroy WaveScan: https://teledynelecroy.com/doc/docview.aspx?id=5965
- **PI-D** PicoScope DeepMeasure: https://www.picotech.com/library/oscilloscopes/deepmeasure
- **PI-B** PicoScope buffer navigator: https://www.picotech.com/library/?p=2100
- **PI-F** PicoScope annotation forum thread: https://www.picotech.com/support/viewtopic.php?p=35927
- **JS** Joulescope UI changelog: https://github.com/jetperch/pyjoulescope_ui/blob/main/CHANGELOG.md
- **OT** Otii software: https://www.qoitech.com/software/
- **OT-U** Otii UART sync: https://docs.qoitech.com/en/use-cases/uart-logs-sync-with-power-measurements
- **TEK** Tektronix Wave Inspector guide: https://www.physics.wisc.edu/courses/home/fall2018/623/lab_equipment/MSO2014_scope_manuals/MSO2014_scope-using_advanced_features.pdf
- **RS** R&S RTO history app note: https://scdn.rohde-schwarz.com/ur/pws/dl_downloads/dl_application/application_notes/1td02/1TD02_0e_RTO_History_Mode.pdf
- **KS** Keysight Infiniium display: https://helpfiles.keysight.com/csg/d9300a/Help/Infiniium-UG/Content/Topics/Home/Display_Overview.htm

## Ranked findings

### Cursors, markers, measurement

**1. Snapping main cursor with visible snap state.** EXPECTED. NEW.
- Tools: Vivado (VI-C), DSView (DS 2.7.5), Surfer (SU), GTKWave (GW1).
- How: a click drops one vertical cursor line across all tracks. While dragged it snaps to the nearest event edge on the row under the pointer. Vivado draws a hollow circle on the cursor when it is between transitions and a filled circle when locked to a transition or marker. Snap is on by default, with a setting to turn it off.
- Why: with events one pixel wide, unsnapped cursors give wrong deltas, and the snap indicator tells the user whether the time is exact.
- Gap: TL-35 hover-snapping is hover only. Also needed: snap radius in pixels, snap to start or end edge, a modifier to disable snap, and no jitter across zoom levels (Saleae users report 1-2 px shift, SA-UX).

**2. Cursor pair with delta readout.** EXPECTED. NEW.
- Tools: PulseView (PV), Saleae (SA-M, SA-POLL), Vivado (VI-C), GTKWave (GW1, GW2), DSView (DS 2.7.7), Joulescope (JS).
- How:
  - PulseView: two flags on the ruler; the label between them shows Δt, 1/Δt and sample count, and hover or right-click on the label picks what is shown. Keys `1` and `2` attach each side to the mouse; Esc or click finalises.
  - Vivado: Ctrl+drag or Shift+click places a secondary cursor; clicking empty space hides it.
  - GTKWave: middle button drops a baseline marker; the header toggles between delta time and frequency.
  - DSView: unlimited cursors, and a measurement panel where each row picks any start and end cursor (distance), or start, end and channel (edge count).
  - Joulescope: Δt can be typed in from the context menu, and Ctrl+click moves both markers together.
- Why: "how long between A and B, and how many events in between" is the base question of any timeline.
- Gap: TL-24 comments-annotations only says "measurements". Specify: several pairs, pinned readouts that stay visible (Saleae users asked for exactly this), event count per track between the cursors, and a typed Δt.

**3. Instant measurement on hover.** EXPECTED for logic analyzer users. NEW.
- Tools: DSView (DS 2.7.1-2.7.3); Saleae Logic (UNVERIFIED detail, thread exists at discuss.saleae.com/t/question-about-hover-measurements/1073 but did not load).
- How:
  - Hover: pointing at a pulse pops a box with width, period, frequency and duty of that pulse, no click.
  - Counter: click a start point on a channel, move, and a live box shows rising, falling and total edge counts until the second click.
  - Edge distance: click an edge, move to another edge on any channel, and the time and sample distance are shown.
- For events this would be: duration, gap to the previous and next event of the same kind, the local rate, and click-move-click for the distance between events on two tracks.
- Why: removes the cursor ceremony for the most common question.
- Gap: TL-3 and TL-35 cover tooltips, not derived timing.

**4. Keyboard marker slots, marker list with pairwise deltas.** EXPECTED. Partial (TL-24, TL-27 "jump between comments").
- Tools: Surfer (SU), GTKWave (GW2), DSView (DS 2.7.4-2.7.6), PulseView (PV), Saleae Logic 1 (SA-UX).
- How:
  - Surfer: Ctrl+0-9 sets or redefines a marker at the cursor, plain 0-9 centres the view on it, up to 255 markers, and a marker window shows the differences between all markers and the cursor.
  - GTKWave: named markers A-Z, "lock to lesser / greater named marker", and Move To Time accepts a marker letter.
  - DSView: double-click inserts a cursor; right-click on the ruler lists all cursors, to jump to one or move one here.
  - PulseView: double-click the ruler creates a marker; hovering one shows the time difference to the others.
  - Logic 1 had single-key numbered markers, and their loss is a top complaint against Logic 2.
- Gap: digit-key slots, the delta matrix, the ruler context list, and delete with Esc or Del behaving the same everywhere.

**5. Rebase the ruler to a marker or the trigger.** EXPECTED. Partial (TL-22 time-modes-indicator has an M+ indicator only).
- Tools: Saleae (SA-T), Vivado (VI-R), GTKWave (GW2).
- How:
  - Saleae: right-click the time bar and choose t=0 at capture start, digital trigger, analyzer trigger or the selected marker; or right-click a marker and pick "Set as t0".
  - Vivado: a second, floating ruler appears under the main one, with its zero at the secondary cursor or the selected marker, while the absolute ruler stays.
  - GTKWave: "Define Time Ruler Marks" uses the baseline and primary markers to define a ruler period.
- Why: protocol timing is always relative ("3.2 ms after the request").
- Gap: rebasing the whole ruler, negative times left of zero, and both rulers at once.

**6. Per-instance measurement table, sortable.** DIFFERENTIATOR. NEW.
- Tools: PicoScope DeepMeasure (PI-D).
- How: one row per cycle (up to a million), with columns for cycle time, frequency, widths, duty, rise and fall, min, max, and start and end time. Sort any column to bring outliers to the top; double-clicking a row zooms to that cycle and highlights its bounds. Exports to Excel or MATLAB.
- For events: one row per event of a kind with duration, gap to the previous one, and payload fields, sorted by gap to find the one late frame among a million.
- Gap: CORE-41 kind-statistics holds aggregates per kind, not sortable instances. TBL-1 sorts by time only.

**7. Search by measurement with outlier filters, histogram and overlay.** DIFFERENTIATOR. NEW.
- Tools: LeCroy WaveScan (LC).
- How: search modes include edge, runt, non-monotonic, measurement (e.g. rise time above X), serial pattern and bus pattern. Hits are boxed in red on the waveform and listed in a table whose rows are linked to the zoom view. A filter wizard offers "rarest events" and mean ± 1, 3 or 5 σ. ScanHisto shows the distribution of the measured value; ScanOverlay draws all hits on top of each other, aligned. Scan mode keeps running across acquisitions with an action on find (stop, save).
- Gap: CORE-24 query-filter and CORE-46 structural-search are value and sequence searches. Missing: a "statistically unusual" filter, a histogram of a measure, and an aligned overlay of all hits.

**8. Statistics over a selection, and saved named selections compared.** EXPECTED for power, DIFFERENTIATOR for events. Partial.
- Tools: Otii (OT), Joulescope (JS).
- How:
  - Otii: statistics come in three scopes (active view, selection, whole recording); several selections can be saved, renamed and compared side by side in a statistics view the user configures; units switch between Wh and J, Ah and C.
  - Joulescope: each dual-marker pair shows its own statistics per signal, with the text position selectable (auto, left, right, off); statistics over the visible window carry a Δt indication; there is a "zoom to dual markers" action.
- Gap: CORE-23 aggregate-operators is the engine; the widget has no selection object. Add: selection as a first-class saved item, a compare table, and counts, rate and min/avg/max per track inside it.

**9. Measurement trend and histogram as a derived track.** DIFFERENTIATOR. Partial.
- Tools: Siglent SDS (datasheet snippet only, UNVERIFIED in detail), LeCroy ScanHisto (LC).
- How: any measurement (the period of one id, say) is plotted against time as a new trace locked to the main time axis, or as a histogram. Statistics show current, mean, min, max, standard deviation and count.
- Gap: CORE-41 says "frequency, shown or graphed" and CORE-37 expression-tracks is an idea. Missing: one click "plot the period of this kind as a track", and the histogram panel.

### Zoom, navigation, overview

**10. Zoom to a dragged range.** EXPECTED. NEW (TL-15 pan-zoom-controls does not list it).
- Tools: GTKWave (GW1, GW3), DSView (DS 2.6), Joulescope (JS), Saleae (SA-N), Keysight Infiniium (KS).
- How: GTKWave, DSView and Joulescope use a right-button drag over a time range. Saleae uses Ctrl+drag for X and Alt+drag for XY, and offers it on analog channels only, which users complain about. Keysight opens a popup when the box is released, offering zoom and other operations on that area.
- Gap: also take from SA-UX the wish that a small blip should not need several attempts: after a range zoom, fit to the activity inside it.

**11. Fit-all toggle and view history.** Fit is EXPECTED, history is DELIGHT. NEW.
- Tools: DSView (DS 2.6), GTKWave (GW2), Surfer (SU, SUC), PulseView (PV).
- How: in DSView a double right-click goes to full zoom-out, and again returns to the previous view. GTKWave has Zoom Undo, one level only. Surfer has Shift+F for fit and undo/redo. PulseView's fit button stays latched during capture.
- Why: users overshoot constantly in deep captures.
- Gap: TL-12 double-click-reset-dead is the dead reset. Specify a view back/forward stack (Alt+Left / Alt+Right) over zoom, pan and jumps.

**12. Edge and event stepping.** EXPECTED. Mostly in TL-27 jump-navigation.
- Tools: Saleae (SA-N), Vivado (VI-C), GTKWave (GW2, GW3), Surfer (SU).
- How: Saleae puts "previous edge" and "next edge" buttons at the left and right ends of each channel row, for the next edge that is off screen, plus Ctrl+Left/Right. In Vivado the arrow keys step the cursor on the selected rows, and with several rows selected they go to the nearest transition on any of them. GTKWave uses Alt+wheel for previous and next edge, and has a repeat count for pattern search.
- Missing in TL-27: the per-row buttons at the screen edge, the multi-row "nearest of any" rule, the wheel modifier, and a repeat count.

**13. Search and mark.** EXPECTED on scopes. Partial (CORE-24, TL-27, TL-28).
- Tools: Tektronix Wave Inspector (TEK), GTKWave (GW2).
- How: defining a search marks every hit in the whole acquisition with a white triangle at the top of the graticule. Previous and next buttons jump between marks, Set/Clear adds or removes a manual mark at the centre, and "Copy Trigger Settings to Search" reuses the trigger definition. GTKWave's pattern search leaves vertical marks, with "Remove Pattern Marks" to clear them.
- Missing: hits as ticks in the ruler and the overview, an "n of N" counter, converting hits to markers, and one definition shared by trigger and search (CORE-43 triggers and CORE-24 query-filter should share it).

**14. Overview strip that shows the data.** EXPECTED. Partial (TL-21 overview-track).
- Tools: Surfer (SUC), Joulescope (JS); PicoScope zoom overview and PPK2 minimap UNVERIFIED.
- How: Surfer has an overview widget where a click centres the view and a drag moves it. Joulescope's summary plot draws the whole waveform with min/max, and the x-axis can be panned on it.
- Missing in TL-21: what is drawn in it (a density or envelope of one chosen track), ticks for markers, search hits and triggers, click to centre, and dragging the window edges to zoom.

**15. Live follow modes.** EXPECTED. Partial (TL-29 rollback-slider has pause and resume).
- Tools: PulseView (PV), Joulescope (JS), Otii (search snippet).
- How: PulseView has "sticky scrolling", which keeps the newest samples at the right edge, and "always zoom-to-fit during acquisition". Joulescope pins the x-axis left or right and shows a pinned indication. Otii allows analysis while the recording continues in the background.
- Missing: the explicit states (follow, fit, free), that a user pan drops out of follow, a visible "live" control to return, and that markers and selections stay put while data streams.

**16. Trigger marker and jump to trigger.** EXPECTED. NEW on the widget side (CORE-43 triggers is storage).
- Tools: PulseView (PV), Saleae (SA-T, SA-REL).
- How: PulseView draws a dashed blue vertical line that cannot be moved, one per trigger. Saleae has a trigger icon on the time bar and Ctrl+J; users ask for an automatic jump after capture and for the trigger as t=0.

**17. Typed navigation with units, command palette.** DIFFERENTIATOR. Partial (TL-27 says "Go To").
- Tools: Surfer (SU), GTKWave (GW2), Joulescope (JS).
- How: in Surfer, Space opens a fuzzy-matched prompt with commands such as `goto_time 100ns`, `zoom_to 0us 2ms`, `transition_next`. GTKWave's Move To Time takes a time or a marker letter. Joulescope takes a typed Δt for a marker pair.
- Why: keyboard-only operation, and discoverability of every action.

**18. Auto-pan (play).** DELIGHT. NEW.
- Tools: Tektronix Wave Inspector (TEK), PicoScope (search snippet).
- How: Tektronix play/pause pans the zoomed view hands-free, with speed and direction set by the pan ring. PicoScope's buffer navigator replays captures forwards and backwards at an adjustable speed.
- Different from TL-29 rollback-slider, which hides data after a virtual end.

**19. Gesture overlay.** DELIGHT. NEW.
- Tools: Surfer (SU).
- How: a middle-button drag (Ctrl+primary without a middle button) is a gesture: west or east zooms to the dragged span, north-west fits, north-east zooms out, south-west and south-east go to start and end. An overlay showing the directions appears while the pointer is still near the start, and the zoom gesture shows the duration it spans. Mappings are configurable.

**20. Several views of the same data.** DIFFERENTIATOR. NEW.
- Tools: Surfer (SUC), PulseView (PV), scope zoom windows (KS layout modes).
- How: Surfer has `viewport_add` for several time windows over the same tracks; PulseView has "New View", and views can be rearranged. The scope convention is a full capture on top with a box, and the magnified part below.
- Why: look at cause and effect far apart without losing either place.

### Rendering at scale

**21. Envelope when zoomed out, dots when zoomed in.** EXPECTED. Partial (CORE-50 bucket-downsampling is the data; TL-20 analog-track has no drawing rules).
- Tools: Joulescope (JS), Saleae (search snippet from release threads).
- How: Joulescope draws a mean line with min/max shown as lines, a fill, or off, with a settable fill colour. It adds a dot per sample once zoomed in far enough, and hover snaps to the sample. Saleae shows sample dots once they are separated.
- Specify: the switch-over rule in pixels per sample, and that hover reads min, mean and max of the bucket when zoomed out.

**22. Merged decode bubbles with a count.** EXPECTED. Partial (TL-30 density-view, TL-3).
- Tools: Saleae (SA-P), PulseView (PVW, PV).
- How: in Saleae, neighbouring protocol results merge into one bubble when zoomed out; it lists the decoded data in sequence and carries a counter of how many were merged. PulseView states O(log N) rendering at all zoom levels, and lets the user turn off frequent annotation classes to speed up drawing.
- Missing in TL-30: the merged bubble showing the first values plus a count, and the guarantee that a lone event never disappears (minimum 1 px, error flags win). CORE-4 already propagates flags.

**23. Analog track settings.** EXPECTED. Partial (TL-20 says "auto and manual limits").
- Tools: Vivado (VI-A), GTKWave (GW2), Joulescope (JS), Saleae (SA-N).
- How:
  - Vivado: Y range auto (grows as values arrive) or fixed min/max; interpolation linear or hold; off-scale values hidden, clipped to the edge, or allowed to overlap neighbouring rows; a horizontal reference line at a chosen value; row height 100 px for analog and 20 for digital.
  - GTKWave: auto-scale over "screen data" or "all data", and an extra blank row to make an analog trace taller.
  - Joulescope: log Y, bounded zoom, exact Y range.
  - Saleae: a per-channel hover control with Y zoom in, out and fit.

**24. Threshold view on an analog track.** DIFFERENTIATOR. NEW detail for CORE-45 state-tracks.
- Tools: PulseView (PV).
- How: an analog signal is converted to logic by a threshold or by a Schmitt trigger with two levels (entered as "0.0V" or "0.0V/0.0V"). The high and low regions are shaded in the trace background, and the result is usable by decoders.
- For eventfull: derive a state or event track from a numeric track by threshold with hysteresis, and show the bands.

**25. Segmented history and idle-gap handling.** DIFFERENTIATOR. NEW.
- Tools: R&S RTO history (RS), PicoScope buffer navigator (PI-B), Siglent history (datasheet snippet, UNVERIFIED in detail).
- How: R&S keeps a ring of past acquisitions indexed 0 (newest) down to 1-n, each with an absolute or relative timestamp, stepped through with a "current acq" control. The app note has to use a MATLAB script to pull the list of timestamps, which is a gap in the UI. PicoScope keeps the last 10,000 waveforms, to navigate, replay, and scan with a mask.
- For eventfull: a timeline mode that collapses idle gaps (axis breaks with the skipped duration written on them), and a list of bursts with timestamps.
- Related: TL-31 transpose-waterfall table mode removes gaps, TL-26 capture-ranges draws them; neither is a broken axis.

**26. View-time minimum-duration filter.** DIFFERENTIATOR. NEW.
- Tools: Saleae (SA-G, SA-UX).
- How: the filter is per channel, with a minimum pulse width in ns, µs or ms. It is a pre-capture setting only, and it made live view lag by more than 30 s at 500 MS/s. Users want to tune it after seeing the data.
- For eventfull: a per-track filter, non-destructive and adjustable any time, applied at query time.

### Linking with tables and logs

**27. Two-way link between table and timeline.** EXPECTED. Partial (TBL-1 event-table-view has "click a row to jump").
- Tools: Saleae (SA-D), DSView (DS 2.8.3), Tektronix (TEK), LeCroy (LC).
- How: in Saleae, hovering a row shows an arrow that jumps to the bubble, and hovering a bubble shows the shortcut that jumps to the row. In DSView a click on a row maps to the waveform, and a separate button highlights the row for the current view position. Tektronix highlights the event-table row that matches the display.
- Missing in TBL-1: the reverse direction (view to row), hover cross-highlight, and a "follow view" toggle.
- Also from SA-D: a virtualised table needs Home and End and a truthful scrollbar. Saleae's search is case-insensitive only, skips the Start and Duration columns, and cannot search for a sequence of frames (requested at discuss.saleae.com/t/missing-search-protocols-and-export-search-results/566).

**28. Range selection highlights log rows, and the reverse.** DIFFERENTIATOR, core for RockFace defmt. NEW detail.
- Tools: Otii (OT-U).
- How: marking an area in the graph highlights every UART line inside it. Selecting one or more lines (Shift+click, Shift+Up/Down) highlights their time span on the graph; a single line highlights about 1 µs. Ctrl+C copies the selected lines. The log's timestamp column can show real time, wall time or nothing.

**29. Terminal view of a byte stream.** EXPECTED for UART. Partial (TL-39 builtin-track-renderers).
- Tools: Saleae (SA-D).
- How: a Terminal button shows decoded data as text: ASCII for serial, hex pairs for SPI, address and data for I2C. Limits: 10,000 rows of scrollback, output grouped per analyzer and not in time order, and no click-to-jump (users asked for it, SA-UX).
- Do it better: interleave in time order, and every character jumps to its event.

**30. Stacked decoders with rows that expand and hide.** EXPECTED. NEW on the widget side.
- Tools: PulseView (PV), DSView (DS 2.8.2).
- How: PulseView's "Stack Decoder" builds a chain such as I2C to DS1307; double-clicking a high-level decoder resolves the chain it needs. Each decoder row has an arrow to expand it, with per-row visibility and a choice of annotation classes. DSView example: I2C under a 24xx EEPROM decoder.
- For the widget: a track with child rows (bits, bytes, frames, transactions) that fold, a child-to-parent highlight, and the parent keeping its error flags when folded.

**31. Limit analysis to a region between cursors.** DIFFERENTIATOR. NEW.
- Tools: DSView (DS 2.8.1).
- How: a decoder's start and end can be bound to any cursor, and data outside is not decoded.
- Generalise: search, statistics, export and decoders all accept "between marker A and B".

**32. Export scoped to a range, markers exported too.** EXPECTED. Partial (CORE-49 import-export-formats).
- Tools: Joulescope (JS), PulseView (PV), Saleae requests (ideas.saleae.com/b/feature-requests/export-view-between-markers, discuss.saleae.com/t/export-timing-markers/1271).
- How: Joulescope exports dual-marker data to CSV, JLS or BIN, has "export visible data to CSV", and keeps annotations in separate files. PulseView's annotation export takes a format string such as `%s %d: %1`, and its binary view can save only the selected bytes as raw or hex dump.
- Missing in CORE-49: the scope (visible, selection, between markers), exporting the markers themselves, and the row template.

**33. Compare two captures.** DIFFERENTIATOR. NEW.
- Tools: Saleae lacks it (SA-C); Otii has it (OT); SimVision compare is a search snippet only, UNVERIFIED.
- How: Saleae says it is one of its most requested features. The request is channel N of both captures stacked with linked zoom and pan and an alignment offset. Today's workaround is two app instances resized to the same width. Otii syncs and compares recordings. SimVision highlights mismatches in red and lists them in a sidebar.
- For eventfull: load a second timeline as ghost tracks, align on a chosen event, and show a diff track where the sequence or timing departs beyond a tolerance. CORE-28 clock-domains supplies the offset.

### Layout, formats, sessions

**34. Value at cursor in the side panel, and copy.** EXPECTED. NEW detail for TL-17 track-side-panel.
- Tools: GTKWave (GW1, GW2), Surfer (SUC).
- How: in GTKWave the primary marker is the value pointer for the signal column, and "constant marker update" refreshes the values while dragging. Mouseover can copy values to the clipboard. Surfer copies the focused value or name with Ctrl+C.

**35. Per-track value format and name maps without code.** EXPECTED. NEW (TL-2 covers decoders in code).
- Tools: GTKWave (GW2), Surfer (SU).
- How: GTKWave formats are hex, decimal, signed, binary, octal, ASCII, real, bit reverse, invert, popcount, and fixed-point shift with N bits. A "Translate Filter File" maps values to names from a text file, and "Translate Filter Process" pipes values to an external process. Surfer has mapping translators (a value to text table with an optional colour or kind), decoders, and WASM translators loaded from `.surfer/translators`. Saleae sets radix per analyzer.

**36. Row housekeeping.** EXPECTED. Partial (TL-16 to TL-19).
- Tools: Surfer (SU, SUC), GTKWave (GW2), Vivado (dividers page under the same UG900), PulseView (PV).
- How: dividers with labels, blank and comment rows, alias or rename (F2), group the selection (G), recursive fold, cut, copy and paste of rows, select by regex, alphabetical and natural sort, a per-row colour and a colour cycle, height from the context menu, a resizable label column, and undo/redo of layout changes (Surfer).
- Missing: dividers, rename, multi-select (drag-select was lost in Logic 2, a complaint), regex select, and undo/redo.

**37. View state as a sidecar file.** EXPECTED. NEW (CORE-19 save-load-file-format is the data).
- Tools: PulseView (PV), Surfer (SUC), GTKWave (GW2).
- How: PulseView writes a `.pvs` file with the same base name as the capture, loads it automatically, and it is editable as text; open sessions are restored at start. Surfer detects `.surf.ron` (ask, always or never) and loads a state file dropped on the window. GTKWave's `.gtkw` holds traces, formats, markers and zoom.
- For the library: a serializable `ViewState` (rows, order, heights, formats, markers, selections, zoom) that the apps persist.

**38. Ruler formatting rules.** EXPECTED. Partial (TL-22, TL-15 "a proper time strip").
- Tools: Surfer (SUC), GTKWave (GW2), Joulescope (JS), PulseView (PV), Saleae (SA-T).
- How: Surfer picks the largest unit that needs no fractions. GTKWave has "Zoom Pow10 Snap", "Full Precision", and "Scale To Time Dimension" (s down to fs). Joulescope has absolute, relative-positive and relative-negative modes, a time zone, hover time formats, and a choice of unit for Δt. PulseView shows sample numbers when there is no sample rate. Saleae shows wall-clock time only at the far left of the capture, which is a weakness.
- Specify: the tick algorithm, and a "base time plus small offsets" labelling for deep zoom at large absolute times.

**39. Interactive time shift of one track.** DIFFERENTIATOR. Partial (CORE-3 timeshift, TL-23 clock-domain-ui).
- Tools: GTKWave (GW1, GW2).
- How: select a trace and Ctrl+drag the marker horizontally to shift it. Releasing Ctrl before the button cancels. "Unwarp Marked" and "Unwarp All" reset the offsets.
- Missing: the gesture, the cancel, a badge with the offset on the row, and a reset.

**40. Annotations anchored to data.** EXPECTED. Mostly in TL-24.
- Tools: PicoScope request (PI-F), Keysight (KS, search snippet), Saleae (SA-M), Joulescope (JS).
- How: PicoScope users asked for years for notes and lines that move with the data when zooming. Keysight has bookmarks whose details show on mouse-over, and measurement callouts. Saleae markers take a note and a colour, and there is a capture-wide notes field. Joulescope saves text annotations to a separate file.
- Missing in TL-24: the anchor (track, time, optional value), collapse to a pin when zoomed out, and capture-level notes.

**41. Remote control and scripting of the view.** DIFFERENTIATOR. NEW.
- Tools: Surfer (SU, SUC), GTKWave (GW2), Saleae (discuss.saleae.com/t/when-will-the-scripting-socket-be-added-to-logic-2/645), Otii (OT).
- How: Surfer's WCP server sets the cursor, adds markers and loads scopes from another tool, and it runs command files. GTKWave runs Tcl scripts. An automation API was Saleae's top request. Otii has a JSON API.
- For the library: every UI action is a command value, so the app, tests and an IDE can drive the view. This also serves the kittest suite (TL-11).

**42. Period grid and clock highlighting.** DELIGHT. NEW.
- Tools: Surfer (SUC, SU), GTKWave (GW2).
- How: Surfer marks rising clock edges, configurable as line, cycle or none. GTKWave takes a grid period from two markers.
- For events: a user grid with a period and phase taken from a marker pair (a 10 ms frame, say), with optional cycle numbers on the ruler.

**43. Themes for colour-blind users, UI scale, shortcut help.** EXPECTED. NEW.
- Tools: Surfer (SUC, SU), GTKWave (GW2), PulseView (PV).
- How: Surfer ships two accessible themes based on the Petroff colour sets among others, scales the UI with Ctrl +/-, has configurable key bindings, and shows help on `?`. GTKWave has a black-and-white mode for printing. PulseView has a setting to highlight the mouse position with a vertical line.

## Common complaints to design against

- **Marker workflow too slow** (Saleae, SA-POLL, SA-UX): menu-driven placement, readouts that vanish, no single-key markers, Esc and Del behaving differently for markers and measurements, no panning while placing a pair.
- **Zoom feel** (SA-UX): wheel zoom needs too much scrolling; keyboard zoom centres on the screen middle and not on the pointer; range zoom on analog only; a small blip takes several attempts.
- **Side panels one at a time** (SA-UX): analyzers, measurements or markers, never together, despite free space.
- **Filtering fixed before capture** (SA-G, SA-UX), and a live view that lags tens of seconds behind at high rates.
- **Search too weak** (Saleae forum): string match only, no frame sequences, no protocol-aware filters, results not exportable.
- **Terminal view** (SA-D, SA-UX): not in time order across analyzers, 10,000-row cap, not clickable.
- **Wall-clock time** visible only at the capture start (SA-T).
- **No way to compare two captures** (SA-C).
- **No auto-jump to the trigger** after capture (SA-REL).
- **Annotations that don't stay attached** to the data when zooming (PI-F).
- **History timestamps** need a script to list (RS).
- **GTKWave** (forum and mailing-list snippets from search, not read in full): unintuitive, needs a forced redraw, crashes with tabs, zoom undo is a single level, no protocol-level view of buses, no waveform compare.
- **Table scrollbars** that lie because rows load on demand (SA-D).

## Coverage gaps in this research

- **HDL viewers:** Verdi, SimVision and Questa are represented only by GTKWave, Surfer and Vivado, whose feature sets overlap them heavily.
- **Scope vendors:** Keysight Lister and segmented memory, Tektronix 4/5/6 results tables, Rigol and Siglent are covered only through datasheet snippets.
- **Power tools:** PPK2 and Otii interaction details (crosshair, minimap, shortcut list) were not reachable; Joulescope is from its changelog, not a manual.
- **User votes:** Saleae idea-board vote counts could not be read, so "most requested" rests on Saleae's own FAQ wording and forum threads.

