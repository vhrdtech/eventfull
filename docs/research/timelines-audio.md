# Audio-workstation UI/UX ideas for the eventfull timeline (ranked)

Read-only research; no files changed. FEATURES.md read in full (CORE, TL, TBL, BUILD).

**Verification:** each idea cites a source I fetched or got as a search snippet this session. Anything stated from memory only is marked **UNVERIFIED**. Three sources I could not open: the Reaper user guide PDF (404), the Cockos wiki (bot check) and the iZotope RX 9 page (403; RX 8 used instead). Reaper detail therefore rests on Sound On Sound, tutorials and changelog snippets.

**Coverage gaps:** FL Studio, Descript, Hindenburg, Adobe Audition and trackers yielded nothing verifiable; Studio One and WaveLab yielded only thin snippets.

**Overall finding:** FEATURES.md is strong on what to draw (density, annotations, jump navigation, overview, groups) and nearly silent on the interaction model. Missing: a selection model, snapping, view history, follow-mode rules, rulers as controls, view-state recall, visibility management, configurable input, and a command list. That is where audio tools are best, and where most ideas below land.

Classes: EXPECTED (users will assume it), DIFFERENTIATOR, DELIGHT.

## Ranked ideas

### 1. Time selection as a first-class object, separate from event selection
- **Source:** Ableton Live (https://www.ableton.com/en/manual/arrangement-view/), Sonic Visualiser (https://www.sonicvisualiser.org/doc/reference/4.5/en/), Pro Tools (https://www.soundonsound.com/techniques/navigating-pro-tools-ease).
- **How it works:**
  - Click on the background sets an insert point (a thin cursor line). Drag selects a time span. Clicking an item selects the item instead.
  - Shift+click extends the selection to the click point; Shift+arrows grow or shrink it (Ableton).
  - In Sonic Visualiser the selection is "a time extent across all layers", drawn through every pane.
  - Pro Tools restricts the span to a set of tracks: `P` and `;` move the insertion up and down tracks, Shift+P / Shift+; extend it across tracks. "Link Track and Edit Selection" makes the header selection and the range selection the same thing.
- **Translation:** direct. The selection is the "from here to here" that everything else consumes: zoom to it, measure it, count events per track in it, export it, filter the table to it, add a range comment. Restricting it to some tracks gives "stats for CAN1 and CAN2 only in this window".
- **Class:** EXPECTED.
- **Status:** NEW. TL-24 mentions range comments and measurements, but no item defines the selection model they need.

### 2. Zoom to selection plus a zoom-back stack
- **Source:** Ableton (same manual), Logic Pro (https://help.apple.com/logicpro/mac/10.1/en.lproj/lgcp665bbccc.html, https://help.apple.com/logicpro/mac/9.1.6/en/logicpro/usermanual/chapter_4_section_6.html), Cubase/Nuendo (https://archive.steinberg.help/nuendo/v12/en/cubase_nuendo/topics/project_window/project_window_zoom_history_c.html), Ardour (https://manual.ardour.org/ardours-interface/the-zoom-controls/), Audacity (https://manual.audacityteam.org/man/zooming.html).
- **How it works:**
  - Ableton: `Z` zooms fully into the selection. `X` reverts to the previous zoom state and can be pressed repeatedly to step back through several zoom changes.
  - Logic: `Z` toggles "zoom to fit selection or all contents". Shift-Z stores a navigation snapshot; Option-Z / Option-Shift-Z go back and forward. Ctrl-Option-drag rubber-bands a zoom area; Ctrl-Option-click returns to the previous level, up to three levels.
  - Cubase: Undo Zoom / Redo Zoom menu items.
  - Ardour: "Toggle Zoom State" reverts to the last zoom state "even if edits have been made in between".
  - Audacity: Ctrl+E zoom to selection, Ctrl+F fit project, Shift+Z toggles between two user-set presets.
- **Translation:** direct. Keep a view-history stack of (time range, vertical scroll, optionally track heights), separate from data undo. Push on discrete jumps (zoom to selection, go-to, jump to marker, search hit), not on every wheel tick. Back and forward work like a browser.
- **Class:** EXPECTED for zoom to selection; DIFFERENTIATOR for the history.
- **Status:** NEW. TL-15 lists "keyboard shortcuts, buttons" generically. TL-12 is the dead double-click reset. Nothing covers view history.

### 3. Ruler and overview as drag-to-zoom surfaces
- **Source:** Ableton (same manual), Bitwig (https://bitwig.com/userguide/latest/the_arrange_view_and_tracks).
- **How it works:**
  - Ableton: on the beat-time ruler and on the overview strip, dragging horizontally scrolls and dragging vertically zooms, in one gesture, anchored at the press point. Double-clicking the ruler zooms to the selection, or to the whole arrangement if nothing is selected.
  - Bitwig: the cursor becomes a magnifying glass over the ruler's bar numbers; drag up zooms in, down zooms out.
- **Translation:** direct. One-handed navigation with no modifier, very good on trackpads. Give the ruler two bands: the top band drags to zoom and scroll, the lower band holds markers and range selection.
- **Class:** DIFFERENTIATOR. Logic analyzers and Wireshark-style tools do not have it.
- **Status:** partly TL-15 ("a proper time strip") and TL-21. The two-axis drag, the double-click behaviour and the cursor change are missing from both.

### 4. Follow mode with explicit suspend and resume rules
- **Source:** Ableton (same manual), Sonic Visualiser (same reference), Bitwig (same guide), Audacity (https://manual.audacityteam.org/man/timeline.html), Logic catch modes (search snippet from Apple help).
- **How it works:**
  - Ableton: Follow pauses when you edit, scroll horizontally or click the ruler. It resumes when playback restarts or when you click in the arrangement or scrub area.
  - Sonic Visualiser: follow is set per pane, as Page (jump when the playhead reaches the edge), Scroll (continuous) or Off.
  - Bitwig: a global choice between "scroll by pages" (default) and "continuously scroll".
  - Audacity: a pinned head mode, where the head stays fixed and the data moves under it.
  - Logic: a Catch button, with preferences "Catch when Logic starts" and "Catch when moving playhead".
- **Translation:** this is the live-capture tail. The rule to copy: any user pan or zoom suspends follow immediately and visibly (the Follow button changes state, and a "Live" pill appears at the right edge). One click or key resumes. While following, zoom anchors at the live edge, not the pointer. Offer Page and Smooth; a pinned "now" at about 85% of the width leaves room to see new data.
- **Class:** EXPECTED.
- **Status:** NEW. TBL-1 has "stick to the end" for the table and TL-29 has pause/resume for rollback; the timeline itself has no follow item.

### 5. Snapping: magnetic, to data, with a hold-to-bypass key and a visible guide
- **Source:** Sonic Visualiser (same reference), Reaper (https://untidymusic.com/reaper-tutorials/reaper-snap-to-grid-snap-settings-snap-bypass, https://www.homebrewaudio.com/simple-awesome-reaper-snap-setting/), Ableton (same manual).
- **How it works:**
  - Sonic Visualiser: selection edges snap to the features of the current layer (existing instants in an instants layer, FFT hops in a spectrogram, sample frames in a waveform). Holding Shift defeats snapping.
  - Reaper: an optional snap distance makes snapping magnetic, engaging only near a target. Targets are grid, markers, items and cursor. Shift bypasses while held. "Grid snap settings follow grid visibility" means you snap only to grid lines you can see.
  - Ableton: Ctrl+4 toggles snapping. Holding the modifier inverts the current state (bypass if on, enable if off).
- **Translation:** the cursor, selection edges, measurement cursors and marker drags snap to event starts and ends on the track under the pointer, then to markers, then to visible grid lines, within about 6-8 px. Draw a guide line and a small badge naming the target ("CAN1 #48211 end"). One modifier inverts snapping for the gesture. Snapping to edges of the hovered track is what makes delta measurement exact.
- **Class:** EXPECTED in principle; DIFFERENTIATOR when done at this quality.
- **Status:** NEW. TL-35 is hover snapping for tooltips, a different thing.

### 6. Tab to next edge on the focused track
- **Source:** Pro Tools Tab to Transient (https://apps.avid.com/proToolsFirstHelp/version12.0/enu/Pro%20Tools%20First%20Help/ed3.selections.25.22.html), Sonic Visualiser Page Up/Down (same reference), Audacity (https://manual.audacityteam.org/man/label_tracks.html).
- **How it works:**
  - Pro Tools: Tab moves the insertion point to the next transient on the track holding the cursor, so you set selections "without having to zoom in". Shift+Tab extends the selection to it; Option+Tab goes backwards (the last two are UNVERIFIED this session, long-standing behaviour).
  - Sonic Visualiser: Page Up/Down jump to the next or previous instant or ruler mark.
  - Audacity: Alt+Right/Left move to the next or previous label.
- **Translation:** the best keyboard idea for this domain. Tab moves the cursor to the next event edge on the focused track. With Shift it extends the time selection, so two keystrokes select "from this frame to the next one" and the info bar shows the exact delta.
- **Class:** DIFFERENTIATOR.
- **Status:** TL-27 covers next/previous jumps. Missing there: jumps as cursor movement that can extend the selection, and the focused-track concept.

### 7. Saved views (memory locations) that recall more than a time
- **Source:** Pro Tools (https://www.soundonsound.com/techniques/pro-tools-using-markers-memory-locations, https://www.production-expert.com/home-page/2012/4/26/memory-locations-in-pro-tools-have-other-uses.html), Ardour (same manual), Reaper screensets (https://www.soundonsound.com/techniques/setting-screen).
- **How it works:**
  - Pro Tools: a memory location is a marker, a stored selection, or neither. Each can also recall, per checkbox, zoom settings, track show/hide, track heights, group enables and window configuration.
  - Created with numpad Enter; recalled by typing `.` number `.` on the numpad. `.`+`+` and `.`+`-` step to next and previous.
  - The Memory Locations window filters by type, ruler, colour and text, with five filter presets.
  - Ardour: Save View / Go to View store the horizontal and vertical position.
  - Reaper Track Views store, per checkbox, cursor position, scroll position, horizontal zoom and track panel status (heights, visibility). F-keys recall and Shift+F-keys save. "Auto-save when switching screensets" keeps each set as you left it.
- **Translation:** a bookmark is the view of a finding: time range, which tracks are shown, their heights, optionally the selection and filter. "Bus-off at T+12.4 s, only CAN1 and the power rail visible, zoomed to 2 ms" becomes one numbered slot, shareable inside the capture file. Per-property checkboxes matter: a height-only preset recalls a layout without moving in time.
- **Class:** DIFFERENTIATOR.
- **Status:** NEW. TL-24 has comments and jumping between them; no item stores view state. CORE-19 would need to carry it.

### 8. Marker lanes: several named marker rulers plus range markers
- **Source:** Pro Tools (same SOS marker article), Cubase/Nuendo (https://archive.steinberg.help/cubase_pro/v12/en/cubase_nuendo/topics/project_window/project_window_zoom_cycle_markers_t.html, https://steinberg.help/nuendo/v12/en/cubase_nuendo/topics/markers/markers_marker_attributes_r.html), Audacity (labels page), WaveLab (https://steinberg.help/wavelab_pro/v12/en/wavelab/topics/markers/markers_marker_types_c.html).
- **How it works:**
  - Pro Tools: up to five marker rulers with custom names ("Structure", "Comments"). Clicking a ruler targets it, and new markers go to the targeted one.
  - Cubase: cycle markers are ranges on a marker track. Alt+double-click zooms to one; a pop-up beside the zoom control lists all of them as zoom targets. Nuendo markers carry attribute columns, two of which can be shown on the marker itself.
  - Audacity: a label track holds point and region labels. A point is a region with equal ends, and adjacent regions share a boundary that drags as one.
  - WaveLab: typed markers, several of them in start/end pairs (region, loop, error, exclusion).
- **Translation:** separate lanes for "my notes", "test steps" (injected by the test script), "triggers" and "decoder errors", each hideable. Typed markers give a colour and icon per kind. Range markers double as zoom targets and export ranges.
- **Class:** EXPECTED for one lane; DIFFERENTIATOR for several typed lanes.
- **Status:** TL-24 covers instant and range comments, TL-25 user events, TL-39 "notes at a time". Missing: lanes, marker types, the target lane, range marker as zoom target.

### 9. Marker and region manager table
- **Source:** Reaper Region/Marker Manager (search snippet from the Reaper guide), Pro Tools Memory Locations window (same SOS article), Nuendo Markers window (https://steinberg.help/nuendo/v12/en/cubase_nuendo/topics/markers/markers_marker_window_r.html), Audacity Label Editor (labels page).
- **How it works:**
  - A dockable table with one row per marker or region: number, name, start, end, length, colour and custom attributes.
  - Click a row to jump (Pro Tools has an "unlink" button to select without jumping).
  - Filter by text; Nuendo filters per column header. Multi-select for batch delete or recolour.
  - Reaper clears the selection of filtered-out rows unless Shift or Ctrl is held.
  - Audacity exports labels as tab-delimited text.
- **Translation:** direct, and it is the report of a debugging session: export as CSV or Markdown with timestamps.
- **Class:** EXPECTED once markers exist.
- **Status:** NEW. TBL-1 is the event table; TL-24 does not include a list view.

### 10. Type-to-annotate and tap-to-mark while live
- **Source:** Audacity (labels page), Sonic Visualiser (same reference), Ableton (same manual).
- **How it works:**
  - Audacity: Ctrl+B labels the selection, Ctrl+M labels the playback or record position without stopping. "Typing creates new labels": with the label track focused, just type. Tab and Shift+Tab move to the next or previous label and open it for editing.
  - Sonic Visualiser: `;` or keypad Enter during playback drops an instant into the active instants layer.
  - Ableton: Set Locator works during playback or recording; Ctrl+R renames.
- **Translation:** press `M` during a live capture to drop a marker at "now". The name field opens inline, typing never pauses the capture, Enter commits. With a selection, the same key makes a range marker.
- **Class:** DELIGHT; near-EXPECTED for lab work.
- **Status:** TL-25 covers the drop by click or key. Inline naming, the range variant, Tab-through editing and the "never pauses capture" rule are missing.

### 11. Info bar with selection start, end and length, editable
- **Source:** Adobe Audition Selection/View panel (https://helpx.adobe.com/il_en/audition/desktop/editing-audio-files/selecting-audio.html), Audacity bottom toolbar (https://www.audacityteam.org/manual/bottom-toolbar), Praat (https://www.fon.hum.uva.nl/praat/manual/SoundEditor.html).
- **How it works:**
  - A fixed readout with Start, End and Duration for the selection and for the view. Typing a number moves the selection or view; the fields being editable is UNVERIFIED (only their existence was confirmed).
  - Praat prints the selection duration and its inverse in Hz above the selection, and the visible, before and after durations in bars under the window (UNVERIFIED in detail; the bars were confirmed as playback buttons).
- **Translation:** cursor time, selection start, end and delta, and 1/delta as a frequency (period to baud rate or bus frequency is constant mental arithmetic). Add the event count in the selection on the focused track and the view span. Editable fields give Go To and "select exactly 10 ms".
- **Class:** EXPECTED.
- **Status:** TL-22 has the time-mode indicator. Selection readouts, 1/delta and editable fields are missing.

### 12. Measure tool with live delta readout
- **Source:** Sonic Visualiser (same reference).
- **How it works:** a tool (key `6`). Drag a rectangle and the pane shows the span in the data's own units (time delta, value delta). The exact drawing was not in the fetched text; the function was.
- **Translation:** a throwaway measurement that is not the selection. Drag from edge A to edge B, snapped per idea 5, and see delta-t, 1/delta-t and, on analog tracks, delta-value and slope. Pinning it turns it into an annotation.
- **Class:** EXPECTED (logic analyzers have cursors).
- **Status:** TL-24 lists "measurements" as one word. The gesture, the two-axis readout and pin-to-annotate are missing.

### 13. Track visibility agents (rule-based show and hide)
- **Source:** Cubase/Nuendo (https://steinberg.help/nuendo/v8/en/cubase_nuendo/topics/mixconsole/mixconsole_showing_channels_with_specific_properties_r.html, https://archive.steinberg.help/nuendo/v12/en/cubase_nuendo/topics/project_window/project_window_showinghiding_individual_tracks_c.html).
- **How it works:**
  - One-click filters: show tracks with data, with data at the cursor position, with data between the locators, plus selected tracks and show all (the last two UNVERIFIED this session). All are assignable to keys.
  - The Visibility tab lists every track with a dot to toggle. Select several and press Return to toggle them together. Shift+click a dot shows that track exclusively.
  - A "Find tracks" search exists.
- **Translation:** very strong here. "Only tracks with events in the current selection", "only tracks with errors in view", "only tracks with data at the cursor". With 60 tracks and a 2 ms window, this is how you see what happened.
- **Class:** DIFFERENTIATOR.
- **Status:** NEW. TL-17 is a side panel listing tracks, TL-19 collapsible groups, TBL-2 a track table; none has rule-based visibility.

### 14. Solo and mute as show-only-this and dim
- **Source:** Cubase Shift+click exclusive show (same page), Praat channel mute icons (same SoundEditor page). Audio solo/mute semantics are common knowledge.
- **How it works:** per-track S and M buttons. Solo is exclusive-or-additive: click solos, Ctrl+click adds. A global "unsolo all" lights up while any solo is active, so users never wonder where their tracks went.
- **Translation:** S shows only the soloed tracks; M dims or collapses a track to a thin strip without removing it. The always-visible "N tracks hidden, show all" indicator is the important part.
- **Class:** EXPECTED by anyone from audio or video; DELIGHT otherwise.
- **Status:** NEW. TL-28 is highlight and dim for events, not track-level controls.

### 15. Track height presets, resize-all modifier, fit-to-window
- **Source:** Pro Tools (same SOS navigation article), Ableton (same manual), Ardour (same manual).
- **How it works:**
  - Pro Tools: seven preset heights, from micro to extreme plus fit-to-window, from the header menu. Ctrl+Up/Down steps through them on the tracks holding the cursor. Alt applies a change to all tracks, Alt+Shift to selected tracks; the same modifiers apply when dragging a border.
  - Ableton: `H` fits all tracks into the window height, `W` fits the width. Alt while resizing one track resizes all.
  - Ardour: "Fit Selection (Vertical)".
- **Translation:** direct. Stepped heights also solve "plain scaling versus changed layout" in TL-16: each step is a defined layout (micro is a density strip, small is one line, medium is decoded labels, large is labels plus bytes or plot).
- **Class:** EXPECTED.
- **Status:** TL-16 and TL-6 cover the resize. Presets, the all/selected modifier and fit-to-window are missing.

### 16. Zoom toggle: one key into a detail view and back
- **Source:** Pro Tools (https://pcaudiolabs.com/zoom-toggle-in-pro-tools/, same SOS navigation article).
- **How it works:** `E` zooms the selection to fill the window horizontally and expands its tracks (to "fit to window" by preference). `E` again restores exactly the previous state. It stores horizontal zoom, vertical zoom, track height, track view and grid setting.
- **Translation:** select a frame or burst on two tracks, press one key, and those tracks fill the window at that time range with the detailed renderer. Press again to return to the overview. It is ideas 2 and 15 combined into the most-used gesture.
- **Class:** DELIGHT.
- **Status:** NEW.

### 17. Overview strip with draggable window edges and its own vertical scale
- **Source:** iZotope RX (https://s3.amazonaws.com/izotopedownloads/docs/rx8/en/spectrogram-waveform-display/index.html), Ableton (same manual), Pro Tools Universe (same SOS navigation article), Sonic Visualiser (same reference).
- **How it works:**
  - RX: the overview shows the whole file. Drag the highlighted region to scroll, drag its edges to change zoom, double-click to zoom out fully. The wheel over it scales its amplitude without touching the main view.
  - Ableton: horizontal drag scrolls, vertical drag zooms, double-click shows everything.
  - Pro Tools Universe: a miniature of all tracks and time, where one click scrolls both axes.
  - Sonic Visualiser: double-click in the overview jumps there.
- **Translation:** the overview should show density from the segmentation counts, error flags as ticks, markers and capture gaps, not just a rectangle. The Universe variant, a 2D minimap with tracks as rows, suits 50+ tracks.
- **Class:** EXPECTED.
- **Status:** TL-21 covers the strip with handles. What it draws, double-click, vertical-drag zoom, click-to-jump and the 2D variant are missing.

### 18. Configurable mouse modifiers per context
- **Source:** Reaper (https://ask.audio/articles/new-features-in-reaper-4-pitch-envelopes-and-mouse-modifiers, plus a tutorial snippet).
- **How it works:** a preferences page with a context dropdown (track panel, media item, item edge, envelope segment, ruler, empty arrange area and more) and a table with one row per modifier combination. Each row is a dropdown of behaviours for left click, left drag or double click. Per context you decide what plain drag, Shift+drag or Ctrl+drag do. Users cite it as the reason Reaper feels right to people arriving from any other DAW.
- **Translation:** people arrive with muscle memory from Saleae, PulseView, Wireshark, GTKWave, oscilloscopes and DAWs. For a library this means the widget maps (context, button, modifiers, gesture) to an action through a table the host app can replace, with shipped presets. Wheel conventions differ most, so they must be in the table.
- **Class:** DIFFERENTIATOR.
- **Status:** NEW. TL-15 does not mention configurability.

### 19. Action list and command palette
- **Source:** Reaper (https://www.audeobox.com/learn/reaper/custom-actions-guide/, https://daniel-gergely.itch.io/reaper-command-palette).
- **How it works:**
  - Everything the program can do is a named action in one searchable list with a filter box.
  - Shortcuts are bound there and are context-sensitive (the same key differs per focused window).
  - Custom actions chain several actions into a macro bound to a key or toolbar button.
  - A third-party fuzzy-search palette exists, which shows the demand.
- **Translation:** every widget operation (zoom to selection, next error, solo track, add marker, recall view 3) is a named command with an id. The host app can list, bind, put on toolbars and chain them. It also gives tests and scripts one entry point.
- **Class:** DIFFERENTIATOR.
- **Status:** NEW.

### 20. Wheel and trackpad conventions, and a zoom-focus setting
- **Source:** Ardour (same manual), Audacity (zooming page), Ableton (same manual), Bitwig (same guide), Pro Tools (same SOS navigation article), Sonic Visualiser (same reference).
- **How it works:**
  - Ardour's zoom focus chooses what stays fixed when zooming: left edge, right edge, centre, playhead, mouse or edit point.
  - Audacity: Ctrl+wheel focuses on the pointer, but near a selection edge it focuses on that edge.
  - Ableton: Ctrl+wheel zooms around the selection; Alt+wheel over a track zooms that track vertically. Pinch works.
  - Bitwig: pinch zoom in all timeline editors; middle-button drag pans.
  - Pro Tools: plain wheel scrolls tracks vertically, Shift+wheel scrolls time, Alt+wheel zooms time.
  - Sonic Visualiser: plain wheel zooms time.
- **Translation:** there is no single convention, so make it a setting (idea 18). Good defaults: the pointer as focus, the live edge as focus while following (idea 4), a keyboard zoom that focuses the cursor. Always support pinch and two-finger pan.
- **Class:** EXPECTED.
- **Status:** TL-15 mentions trackpad gestures and tests pointer-anchored zoom. Focus options, the selection-edge and live-edge rules and vertical zoom on a track are missing.

### 21. Per-track vertical value zoom with the scale as a control
- **Source:** iZotope RX (same page), Audacity (https://manual.audacityteam.org/man/spectrogram_view.html), Ableton (same manual), Sonic Visualiser (same reference).
- **How it works:**
  - RX: each ruler (amplitude, frequency, colour map) is itself draggable to shift its range, and the wheel over it changes the range size. Right-click picks the unit (dB, normalised, 16-bit, percent) or the scale type.
  - Audacity: click on the vertical scale to zoom in; right-click for a zoom and scale menu.
  - Sonic Visualiser: layers sharing a unit auto-align their vertical scales by default, configurable per layer.
- **Translation:** on analog tracks the value axis in the header is the control: drag to pan the range, wheel to zoom, double-click to autoscale, right-click for linear/log and units. The unit-alignment rule is excellent for several voltages or currents: same unit, same scale, unless unlinked.
- **Class:** EXPECTED for analog; DIFFERENTIATOR for unit alignment.
- **Status:** TL-20 lists "auto and manual limits, scaling". The interaction and unit alignment are missing.

### 22. Layers: several representations of one track stacked in one row
- **Source:** Sonic Visualiser (same reference, panes and layers).
- **How it works:**
  - A pane holds any number of layers sharing time zoom and scroll, each with its own vertical scale.
  - Layers are data (waveform, spectrogram) or annotation (instants, time values, regions, text, boxes).
  - One layer is active. `{` and `}` cycle layers, `[` and `]` cycle panes.
  - Each layer has a tabbed property box with a show/hide toggle.
- **Translation:** a row is a pane and the things drawn in it are layers: the raw signal, the decoded frames from it, error instants from a checker, a derived numeric value, a user annotation layer. This puts decode results on the signal they came from and several analog values on one chart. A derived layer is the result of a transform over a source, which matches CORE-47 and CORE-37.
- **Class:** DIFFERENTIATOR.
- **Status:** TL-20 has "several values on one chart" and TL-33 a timing overlay. No general layer model exists; it would unify TL-20, TL-33, TL-24 and TL-28.

### 23. Annotation layer kinds as built-in generic renderers
- **Source:** Sonic Visualiser (same reference).
- **How it works:** a small closed set of generic annotation types:
  - time instants (vertical bars with labels);
  - time values (points with a value, drawn as points, stems, curve or lines);
  - regions (span plus value);
  - boxes (time by value rectangles);
  - text labels; images.
  Each imports and exports CSV, and each opens in a spreadsheet-like Layer Data Editor with one row per item. Edits are undoable, and a toggle makes the table follow playback.
- **Translation:** exactly the generic vocabulary TL-39 needs. Boxes are new: a time-by-value rectangle for "voltage must stay within this window during this interval", which is TL-33. CSV import of instants and regions lets an external script annotate a capture.
- **Class:** DIFFERENTIATOR.
- **Status:** TL-39 lists bytes, text and logs, states, notes. Instants, time values, regions and boxes as a named set, and a per-layer data editor, are missing (TBL-1 is close to the editor).

### 24. Discontiguous multi-range selection
- **Source:** Sonic Visualiser (same reference), ocenaudio (https://ocenaudio.com/features, https://www.kvraudio.com/forum/viewtopic.php?p=4726249).
- **How it works:**
  - Ctrl+drag adds another time range without dropping the first.
  - Ocenaudio draws small handles at the bottom of each range to adjust it, and playback plays the ranges as if the rest were omitted.
  - Ocenaudio can save the current selections as regions.
- **Translation:** select several occurrences of a pattern, then compare their stats, export just those, or view them with the gaps removed. That last item connects to the "table mode that removes gaps" in TL-31.
- **Class:** DELIGHT.
- **Status:** NEW.

### 25. Razor areas: per-track rectangular selections independent of the time selection
- **Source:** Reaper (https://www.reaper.fm/userguide/WhatsNewReaper7Summary_r2.pdf, tutorial snippets).
- **How it works:** Alt+right-drag draws a tinted area over part of one or more tracks. It is neither the time selection nor an item selection. Several can exist on different tracks at different times. Copy and cut actions prefer razor areas over the time selection.
- **Translation:** "this stretch of CAN1 and that stretch of UART" as an input to compare or export. Lower value than idea 1 in a viewer; mainly worth it if compare, export or align features are built.
- **Class:** DELIGHT.
- **Status:** NEW.

### 26. Aligned boundaries across tiers
- **Source:** Praat TextGridEditor (https://www.fon.hum.uva.nl/praat/manual/TextGridEditor.html, https://fonetika.ff.cuni.cz/working-in-praat/), Audacity adjacent region labels (labels page).
- **How it works:**
  - Praat: where the cursor line crosses each tier, a small circle appears at the top of that tier. Clicking it inserts a boundary on that tier at exactly the cursor time.
  - Shift-dragging a boundary also moves the boundaries at the same time on other tiers.
  - Audacity: adjacent region labels share a boundary that drags as one.
- **Translation:** for user annotation and state lanes, add a boundary at the cursor on any lane with one click, and move coincident boundaries together. It also suits TL-23 alignment handles.
- **Class:** DELIGHT.
- **Status:** NEW; refines TL-24.

### 27. Grid that adapts to zoom, with user override
- **Source:** Ableton (same manual), Bitwig (same guide), Reaper (same snap tutorial).
- **How it works:**
  - Ableton: the grid is zoom-adaptive or fixed (Ctrl+5 toggles). Ctrl+1 and Ctrl+2 narrow and widen it.
  - Bitwig: `/` toggles the adaptive grid; `,` and `.` change the resolution.
  - Reaper: a minimum pixel spacing between grid lines (UNVERIFIED as a named setting; "snap follows grid visibility" was confirmed).
- **Translation:** adaptive 1-2-5 decade steps by default. Add a fixed grid at a user period with an offset: the bit time of a bus, a 1 ms control-loop tick, a frame period anchored at a chosen event. A grid anchored to an event, not to t=0, is the engineering equivalent of a tempo grid; with snapping it gives "jump one bit at a time".
- **Class:** EXPECTED for adaptive; DIFFERENTIATOR for the anchored fixed-period grid.
- **Status:** TL-7 is the grid overflow bug and TL-32 is striping. The anchored grid is NEW.

### 28. Several rulers at once, with a unit menu on the ruler
- **Source:** Pro Tools (several marker rulers confirmed in the SOS marker article; simultaneous time rulers UNVERIFIED this session), iZotope RX (right-click a ruler to change units, same page), Audacity (right-click the timeline to switch formats, timeline page).
- **How it works:** rulers stack above the tracks, each toggled from a menu. Right-clicking a ruler changes its unit. One ruler is the main one and drives the grid and counters.
- **Translation:** stack a relative ruler (T+ since capture start), a wall-clock ruler, a "since marker M" ruler, a device uptime ruler and a bit or sample index ruler. With clock domains (CORE-28) each domain can own a ruler.
- **Class:** DIFFERENTIATOR.
- **Status:** TL-22 covers time modes as an indicator. Simultaneous stacked rulers and the right-click unit menu are missing.

### 29. Blend slider between two renderings of the same data
- **Source:** iZotope RX (same page), Audacity Multi-view (spectrogram view page).
- **How it works:**
  - RX: one slider cross-fades the waveform over the spectrogram in the same pixels.
  - Audacity: Multi-view shows both in one track, split 50/50 with a draggable divider.
- **Translation:** blend the density heat (TL-30) with decoded events, or raw analog with its min/max envelope, or a logic signal with decoded frames. The slider avoids a mode switch; the divider gives both at full contrast.
- **Class:** DELIGHT.
- **Status:** NEW; relates to TL-30 and TL-20.

### 30. Min/max plus RMS drawing, with dots at sample level
- **Source:** Audacity (https://doxy.audacityteam.org/_wave_data_cache_8h_source.html, https://forum.audacityteam.org/t/efficient-rendering-of-waveforms/19082, zooming page), Sonic Visualiser (waveform "peak and mean" display, same reference).
- **How it works:**
  - Audacity keeps summaries per 256 and per 65536 samples, each with min, max and sum of squares. It picks the level by samples per pixel column and draws a vertical min-to-max line per column, with a lighter inner band for RMS.
  - At maximum zoom, individual samples appear as dots.
- **Translation:** the drawing recipe for analog tracks: a min-max column per pixel, an inner band for mean or RMS, then a line with sample dots once samples are more than about 4 px apart. The dots matter: they tell the user they are seeing real samples, not interpolation. A third tier above 64k is needed for long captures.
- **Class:** EXPECTED.
- **Status:** CORE-50 has min/avg/max per bucket in tiers. The drawing rule, the sum of squares and the dot threshold are missing from TL-20.

### 31. Loop brace and range arithmetic keys
- **Source:** Ableton (same manual).
- **How it works:** a brace on the ruler. Drag its ends to resize and its bar to move. With it selected:
  - Left/Right nudge by the grid;
  - Up/Down shift by the range's own length;
  - Ctrl+Left/Right shorten or lengthen by the grid;
  - Ctrl+Up/Down double or halve the length.
  "Loop to Next Locator" sets it between two adjacent markers.
- **Translation:** apply these keys to the time selection. Shifting by its own length steps through a periodic signal window by window (frame N, N+1, N+2), with stats updating as you go. Selecting between adjacent markers is a one-click selection. If replay (IOWeaver TX-7) arrives, the same brace is the replay range.
- **Class:** DELIGHT.
- **Status:** NEW.

### 32. Linked views and a global scroll/zoom toggle
- **Source:** Praat Group button (SoundEditor page), Sonic Visualiser (same reference).
- **How it works:**
  - Praat: tick "Group" in each editor window you want synchronised; they then share the time window and cursor.
  - Sonic Visualiser: panes share the centre time by default. A global scroll/zoom toggle unlinks them, and follow mode is per pane.
- **Translation:** two timeline widgets (two captures, or a timeline and a table) share the cursor and view when linked, and can be unlinked to hold a zoomed-out context above a zoomed-in detail. For a library this means view state is a shareable object, not private widget state.
- **Class:** DIFFERENTIATOR.
- **Status:** NEW. TBL-1 has "click a row to jump on the timeline" only.

### 33. Aligning two recordings and switching between them
- **Source:** Sonic Visualiser (same reference, MATCH plugin alignment).
- **How it works:** load several recordings of the same material and click Align File Timelines. Each non-reference pane's position is then mapped through the alignment, so the cursor shows the corresponding moment in each. The selection is mapped too.
- **Translation:** compare a good run with a bad run. Align on a chosen event (reset, first frame), or stretch between two anchors (CORE-28 already plans stretching), then scrub both with one cursor.
- **Class:** DIFFERENTIATOR.
- **Status:** CORE-28 and TL-23 cover clock domains and stretch. Capture-to-capture comparison with a mapped cursor is NEW.

### 34. Track versions: alternative contents for the same row
- **Source:** Cubase/Nuendo (https://archive.steinberg.help/nuendo/v12/en/cubase_nuendo/topics/track_handling/trackhandling_duplicating_trackversions_t.html, https://ask.audio/articles/trackversions-and-track-visibility-in-cubase-75).
- **How it works:** a track holds several versions, chosen from a drop-down on the track name. Versions have ids; with several tracks selected, picking a version on one switches the others to the version with the same id.
- **Translation:** the same row shows run 1, run 2 or run 3 of a test, or the same bytes under decoder settings A and B. Switching all rows to "run 2" at once is the shared-id behaviour. Also relevant to CORE-30, which keeps the last run.
- **Class:** DELIGHT.
- **Status:** NEW.

### 35. Overlay verbosity levels on one key
- **Source:** Sonic Visualiser (keys 8/9/0, same reference).
- **How it works:** three keys switch all on-canvas text between all, basic and none.
- **Translation:** one key cycles the amount of text drawn: nothing, labels, labels plus values plus debug. Useful for screenshots and dense views.
- **Class:** DELIGHT.
- **Status:** NEW; TL-34 debug overlay would be the top level.

### 36. Track manager table
- **Source:** Reaper (https://dlz.reaper.fm/userguide/REAPER%20main%20changes%20669%20to%20673.pdf, https://reaper.blog/2015/07/showhide-tracks-in-the-mixer-with-custom-actions/).
- **How it works:** a table of all tracks with show/hide columns per view (click a cell to toggle). It has a text filter, with an option to hide children only if the parent is hidden. Double-clicking a row scrolls the track into view. Selection is mirrored with the main view, with auto-scroll. Drag rows to reorder; right-click the header to choose columns.
- **Translation:** direct; filter by name or protocol, toggle by clicking or sweeping down a column.
- **Class:** EXPECTED at 30+ tracks.
- **Status:** TBL-2 covers the table of tracks with stats. Show/hide cells, filter, scroll-into-view, mirrored selection and reorder-by-drag are missing.

### 37. Hover preview before the click (peek)
- **Source:** Sonic Visualiser (Alt+Left/Right "peek" scrolls without moving the playhead, same reference), Audacity quick-play on the ruler (timeline page).
- **How it works:** a way to look elsewhere without losing your place: scroll the view while the cursor stays, then return.
- **Translation:** hold a key to peek at a marker or search hit and release to snap back. It pairs with the history stack.
- **Class:** DELIGHT.
- **Status:** NEW.

### 38. Sync-lock groups for time shifts
- **Source:** Audacity (labels page).
- **How it works:** with Sync-Lock on, any length-changing operation on one track of a group applies to all tracks in it, including the label track. A small icon in each header shows membership.
- **Translation:** the header badge showing "these tracks move together" suits clock domains: timeshift one track and the rest of its domain follows.
- **Class:** EXPECTED once time shift has a UI.
- **Status:** TL-23 already says "highlight the tracks on the same clock"; this adds only the badge and group-shift behaviour. Low novelty.

### 39. Help text for the element under the pointer
- **Source:** Ableton Info View. **UNVERIFIED** this session (from memory: a bottom-left panel showing the name and a description of whatever the pointer is over, toggled with `?`).
- **Translation:** the host app can show "Ruler: drag vertically to zoom, double-click to fit selection" for the hovered part. It makes hidden gestures (ideas 3, 5, 18) discoverable. The widget only needs to expose a hovered-element id and help string.
- **Class:** DELIGHT.
- **Status:** NEW.

### 40. Undo history panel for view and annotation changes
- **Source:** iZotope RX. **UNVERIFIED** this session (the docs page did not yield it; from memory, a list of steps where clicking any step returns to that state).
- **Translation:** a visible, clickable history for annotations and layout (marker added, track hidden, range renamed), separate from the navigation history in idea 2.
- **Class:** DELIGHT.
- **Status:** NEW.

## What audio users hate (avoid)

1. **The view moving under the user.** Auto-scroll that jumps while someone is zooming or inspecting, or snaps back to the playhead on stop or click. A long Premiere thread (https://community.adobe.com/t5/premiere-pro-discussions/timeline-jumps-back-to-playhead-anytime-i-click-while-playback-i-press-play-or-stop/td-p/12764121/page/5) and a Studio One thread ("autoscroll is still a bummer", https://lr.sudovanilla.org/r/StudioOne/comments/1g1046g/autoscroll_is_still_a_bummer) are about this. Follow must yield to any user navigation and never resume on its own.
2. **Follow that re-enables itself.** Logic users ask how to stop it (https://discussions.apple.com/thread/2010149); it needed dedicated preferences. Make the state visible and sticky.
3. **Page-jump scrolling as the only follow mode.** Users of tools without continuous scrolling keep asking for it (same Studio One thread).
4. **Zoom that focuses the wrong thing.** Cubase threads on cursor versus locator focus (https://forums.steinberg.net/t/zoom-behaviour-cursor-vs-locators/96659). Ardour avoids this by making focus a setting.
5. **A zoom tool mode.** Sound On Sound calls the Pro Tools Zoom Tool "too slow for actual zooming" (same navigation article). Modal tools for navigation lose to wheel, ruler drag and keys. Keep any tool palette for annotation only.
6. **Coarse or awkward track heights.** Ableton users complain that heights jump between fixed sizes, that there is no easy all-tracks vertical zoom, that group tracks will not shrink, and that mixed heights waste space with no reset (https://forum.ableton.com/viewtopic.php?p=1715022, https://forum.ableton.com/viewtopic.php?p=1395150, https://forum.ableton.com/viewtopic.php?p=1808798). Offer presets, free drag, apply-to-all and reset-all.
7. **Layout that is not saved with the project.** Ableton's overview height is not restored with the set (https://forum.ableton.com/viewtopic.php?p=1759722). Persist every layout property.
8. **Ambiguous small handles.** Audacity's manual warns that dragging a point label by its chevron instead of its circle silently turns it into a region (labels page). Give handles distinct hit zones, cursors and hover highlights, and make a resize need a modifier or a minimum drag.
9. **No drag threshold.** Sonic Visualiser deliberately adds resistance before an edit drag starts (same reference). Without it a click becomes an accidental move.
10. **Focus-dependent shortcuts with no indication.** Pro Tools single-key commands only work with "Command Focus" on, and the tutorial has to explain workarounds (same navigation article). If keys depend on focus, show the focus clearly.
11. **An unreadable overview in one theme.** The Pro Tools Universe selection is hard to see in dark mode (same article). Test the overview window rectangle in both themes.
12. **Markers that cannot be multi-selected, filtered or renumbered.** Sound On Sound notes multi-select and filtering only arrived recently in Pro Tools and renumbering is still awkward (same marker article). Build the manager with batch operations from the start.
13. **Hidden tracks with no indication.** UNVERIFIED as a cited complaint; it follows from the need for Cubase's "Find tracks" search. Always show an "N hidden" indicator with a one-click show-all.

## Suggested new FEATURES.md items

Grouped by what the list lacks:

- **Selection and cursor model:** ideas 1, 6, 24, 25, 31.
- **View state:** ideas 2, 7, 16, 32, 37.
- **Follow mode:** idea 4.
- **Snapping and grid:** ideas 5, 27.
- **Rulers and overview as controls:** ideas 3, 17, 28.
- **Track management:** ideas 13, 14, 15, 36.
- **Input mapping and commands:** ideas 18, 19, 20.
- **Layer model:** ideas 22, 23, 29, with TL-20, TL-24, TL-33 and TL-39 as its parts.
- **Marker lanes and manager:** ideas 8, 9, 10, extending TL-24 and TL-25.

