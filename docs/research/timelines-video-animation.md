# Video / animation / sequencer timelines: ideas missing from eventfull FEATURES.md

Read: `/home/roman/git/eventfull/FEATURES.md` in full. No files changed.

**Verification levels.** Unmarked "how it works" details were confirmed this session from the cited page or its search snippet (snippet-level, not a full manual read). **UNVERIFIED** means I am describing the tool from memory; either no source was retrieved or the fetch failed (Adobe helpx returned 403; Blender and Apple manual pages mostly returned only their table of contents).

**Biggest structural gaps in FEATURES.md.** Three concepts every video tool is built on are absent entirely:
- a **time cursor / playhead** (nothing is parked on the timeline; TL-22 only implies "M+ since a marker");
- a **selection model** (no selected event, track or range);
- **view-state navigation** (fit, frame selection, back/forward).

Most ideas below hang off those three.

## Ranked ideas

### 1. Parked cursor plus hover skimmer (two cursors)
- **Tools:** Final Cut Pro. https://support.apple.com/guide/final-cut-pro/skim-media-vere9ba3609/mac
- **How:** The skimmer is a vertical line that follows the pointer over the timeline with no click, and the viewer shows the content under it. The playhead is a separate line that stays where you last clicked. `S` toggles skimming, with a highlighted button showing state. Space plays from the skimmer position. Clip skimming (Opt-Cmd-S) restricts the skimmer to the one item under the pointer. UNVERIFIED: skimmer and playhead colours beyond "red line"; skimmer snapping to edges with `N`.
- **Translation:** The parked cursor is the reference instant that side views show (register viewer, table, gauges, hex). The skimmer is a thin full-height hover line with a time readout and a live delta to the parked cursor (a free measurement with no clicks). Tables and value readouts preview the skimmer state and revert when the pointer leaves. "Track skimming" limits the readout to the hovered track.
- **Class:** DIFFERENTIATOR (the parked cursor alone is EXPECTED).
- **Status:** NEW. TL-24 "measurements" and TL-22 "M+" assume a cursor, but none is defined.

### 2. Selection model and selection tools
- **Tools:** Blender dope sheet, Premiere, After Effects. https://docs.blender.org/manual/en/4.0/editors/dope_sheet/introduction.html
- **How (UNVERIFIED, from memory):**
  - Blender: box select by drag; `[` / `]` select everything before/after the current frame; column select (`K`) selects all keys at the cursor time across channels; Ctrl-click a channel selects all its keys.
  - Premiere: Track Select Forward (`A`) selects everything from the click to the end.
  - After Effects: Select Label Group selects all items of the same colour label.
- **Translation:** Click selects an event; Shift-click extends; drag on empty canvas makes a time-range selection across tracks. "Select all of the same kind" covers same CAN id or log module. "Column select" selects what happened on every track at this instant. Selection feeds a status line (count, span, rate, min/max via CORE-23), copy/export (CORE-49), frame-selection (#5) and markers (#6).
- **Class:** EXPECTED.
- **Status:** NEW. FEATURES.md has hover only.

### 3. Timeline index (searchable list of everything, linked both ways)
- **Tools:** Final Cut Pro timeline index; DaVinci Resolve Edit Index. https://support.apple.com/guide/final-cut-pro/ver4e30596/mac , https://larryjordan.com/articles/fcp-x-rediscover-the-timeline-index/ , https://cutsio.com/blog/timeline-marker-taxonomy-davinci-resolve-agency-teams
- **How:**
  - Side panel toggled with Shift-Cmd-2, with tabs Clips / Tags / Roles (and Captions).
  - A search field at the top filters the current tab; filter buttons at the bottom pick kinds (markers, keywords, incomplete to-dos, completed to-dos, chapters).
  - The list is chronological. A horizontal playhead line sits between rows and moves down the list during playback.
  - Selecting a row moves the playhead to that item's start and selects it in the timeline.
  - Resolve: filter the Edit Index by marker colour, then "Export Edit Index" to CSV from the options menu.
- **Translation:** One panel with tabs Events / Markers and comments / Tracks / Search results. It is always sorted by time, shows the cursor line in the list, reveals on click and scrolls to the selected item when you select on the timeline.
- **Class:** DIFFERENTIATOR.
- **Status:** Partial, TBL-1 ("click a row to jump"). Missing: the cursor line inside the list, kind tabs and filter chips, markers in the same list, two-way selection sync, CSV export of the filtered list.

### 4. Gap collapse (time-axis breaks for sparse captures)
- **Tools:** Descript "Shorten word gaps"; "Close gaps" / ripple delete in editors; chart time-axis breaks. https://help.descript.com/script-editing/shorten-word-gaps , https://www.infragistics.com/angular-apis/typescript/latest/classes/igniteui_angular_charts.IgxTimeAxisBreakComponent.html
- **How:** Descript takes a rule ("gaps more than X" or "between X and Y") and a target length (for example 200 ms) and shortens every matching gap at once. Editors offer right-click > Close gaps. Chart axis breaks omit a time span from the axis (weekends, for example).
- **Translation:** A view-only rule: "collapse idle time longer than T across all visible tracks to a fixed N px". Each break is drawn as a torn or zigzag column labelled with the hidden duration; click expands that one break; a toggle restores true time. Rulers, measurements and deltas keep reporting real time. Never edit the data, and never do this silently (see Avoid).
- **Class:** DIFFERENTIATOR.
- **Status:** NEW on the axis. TL-31 "table mode removes the gaps" is the list-shaped cousin; TL-26 draws no-capture ranges but does not fold them.

### 5. Fit all, frame selection, and toggle back
- **Tools:** Premiere `\`; Final Cut Shift-Z; Unity Timeline `A` / `F`; Avid `H`. https://helpx.adobe.com/se/premiere/desktop/edit-projects/change-clip-sequence/navigation-controls-in-the-timeline.html , https://docs.unity3d.com/Packages/com.unity.timeline@1.8/manual/tl-options.html , https://resources.avid.com/SupportFiles/attach/70024_MediaComposer_FilmComposer_Keyboard.pdf
- **How:**
  - Premiere `\` zooms to the whole sequence; pressing it again returns to the previous zoom.
  - Final Cut Shift-Z fits everything.
  - Unity: Frame All (`A`) and Frame Selected (`F`), horizontal only.
  - Avid `H` focuses the timeline on the position indicator.
  - UNVERIFIED: Blender Home = frame all, numpad `.` = frame selected.
- **Translation:** Four commands: fit capture, fit selection or in/out range, centre on cursor, and "previous view" as a toggle. Double-click on an event or group could fit that item.
- **Class:** EXPECTED.
- **Status:** Partial. TL-12 (dead double-click reset) and TL-15 (shortcuts unspecified). Missing: frame-selection, toggle-back, focus-on-cursor.

### 6. Markers as first-class objects
- **Tools:** Premiere Markers panel; Resolve; After Effects. https://helpx.adobe.com/premiere-pro-next/organize-media/apply-labeling/about-markers.html , https://www.premiumbeat.com/blog/5-ways-to-use-markers-in-premiere-pro/ , https://forum.blackmagicdesign.com/viewtopic.php?p=741249
- **How:**
  - Premiere panel lists every marker with colour, In, Out and comment. Clicking a row moves the playhead; Up/Down walks markers; filter by colour. Editing In/Out in the panel turns a point marker into a range.
  - Resolve: Option-drag a marker to split it into a range.
  - Teams keep a colour taxonomy (red = error, and so on).
  - UNVERIFIED: `M` adds at the playhead during playback without stopping, `MM` or double-click opens the edit dialog; After Effects Shift+0-9 drops a numbered marker and 0-9 jumps to it.
- **Translation:** `M` drops a marker at the cursor, including during live capture. Alt-drag splits it into a range. Each has colour, name and note. Numbered quick markers (Shift+1..9 to set, 1..9 to jump) work as bookmarks. A markers tab lives in the index (#3). Export/import as CSV or JSON so markers travel with a capture (CORE-19).
- **Class:** EXPECTED (numbered bookmarks: DELIGHT).
- **Status:** Partial, TL-24. Missing: colour taxonomy, split-to-range gesture, list with colour filter, numbered bookmarks, add-while-live, export.

### 7. Review threads on time-pinned comments
- **Tools:** Frame.io. https://help.frame.io/en/articles/9105251-commenting-on-your-media , https://help.frame.io/en/articles/255191-import-comments-into-premiere , https://www.provideocoalition.com/hands-new-frame-io-panel-adobe-premiere-pro/
- **How:**
  - Starting to type in the comment box auto-pauses playback and stamps the current timecode; sending resumes.
  - `I` / `O` or dragging brackets makes it a range comment, drawn as a line on the play bar. Click the range and press Space to loop it.
  - Drawn annotations show only while that comment's card is selected.
  - Replies nest under a comment. A circle checkbox marks it complete.
  - `#hashtags` in the text become filters.
  - Clicking a card seeks. Comments import into the editor as markers carrying author, time and replies.
- **Translation:** Comments with author, time, replies and a resolved state; hashtags such as `#bug` or `#timing`; a filter for unresolved. A range comment loops or zooms to its range. Typing freezes live follow. Overlays (arrows, boxes) belong to a comment and appear only when it is focused, which solves TL-24's collision problem cheaply.
- **Class:** DIFFERENTIATOR.
- **Status:** Partial, TL-24. Missing: threads, resolve state, hashtags, author, type-to-pause, show-overlay-only-when-focused.

### 8. In/out range as a persistent object
- **Tools:** Unreal Sequencer; Avid; Unity play range; Rive work area. https://dev.epicgames.com/documentation/en-us/unreal-engine/sequencer-hotkeys-in-unreal-engine , https://rive.app/docs/editor/animate-mode/timeline
- **How:**
  - Unreal: `I` / `O` set the selection range start/end at the playhead; `[` / `]` set the playback range. Both are drawn as bracketed bands in the ruler.
  - Unity: a Play Range toggle limits playback to the range, once or looping.
  - Rive: the work area focuses on part of a longer animation.
  - UNVERIFIED: After Effects `B` / `N` set work-area ends; Blender `P` drags a preview range and dims everything outside it.
- **Translation:** One range per view, set with `I` / `O` at the cursor or by dragging in the ruler. Outside is slightly dimmed. A status readout shows duration, event count and rate per track (CORE-23 / CORE-41). It scopes search, export, statistics, fit and replay loop.
- **Class:** EXPECTED.
- **Status:** NEW as UI. CORE-23 and CORE-41 have the maths; TL-24 "measurements" is one-off.

### 9. Dual timeline (whole capture above, working zoom below)
- **Tools:** DaVinci Resolve cut page. https://www.blackmagicdesign.com/products/davinciresolve/cut
- **How:** The upper timeline always shows the entire programme fitted to width. The lower shows the zoomed area around the playhead. Both are fully functional: you can act in either and drag between them.
- **Translation:** The upper strip is not a passive minimap. It carries markers, chapters, density and search hits, accepts clicks, range drags and marker drops, and can show the same rows compressed.
- **Class:** DIFFERENTIATOR.
- **Status:** Partial, TL-21. Missing: fully interactive overview, markers and heat in it, always-fit behaviour.

### 10. Zoom scrollbar with draggable ends
- **Tools:** Premiere. https://helpx.adobe.com/se/premiere/desktop/edit-projects/change-clip-sequence/navigation-controls-in-the-timeline.html
- **How:** The horizontal scrollbar thumb has a handle at each end. Dragging the ends together zooms in, apart zooms out; dragging the body pans. UNVERIFIED: double-clicking the thumb fits all.
- **Translation:** Direct. The cheapest form of TL-21; it can be the same widget as #9's upper strip when collapsed to a few pixels.
- **Class:** EXPECTED.
- **Status:** TL-21 mentions handles. Missing: the thumb-as-window behaviour and double-click to fit.

### 11. Roles and lanes (auto-organise by category, focus one)
- **Tools:** Final Cut Pro. https://support.apple.com/guide/final-cut-pro/verb71cb913/mac
- **How:**
  - Each clip has a role. In the index's Roles tab, a lane button per role (or "Show Audio Lanes" for all) pulls all clips of that role into their own labelled lane, in the order set by dragging roles in the index.
  - A role can be switched off or focused.
  - A diamond change indicator appears on the Index button whenever role settings differ from default.
  - UNVERIFIED: focusing a role minimises all others to thin strips.
- **Translation:** One track auto-splits into lanes by a key (CAN id, I2C address, log level, module, direction) with one click and merges back. "Focus" keeps one lane at full height and shrinks the rest to 3-4 px ticks. Colour follows the role (TL-40). Always show an indicator when lanes are hidden or focused.
- **Class:** DIFFERENTIATOR.
- **Status:** NEW. TL-19 groups are manual; RockFace TL-7 "split the defmt track" is one app-side case.

### 12. Twirl-down fields, and "show only what changes"
- **Tools:** After Effects. https://helpx.adobe.com/fi/after-effects/using/layers.html
- **How:** A layer row twirls open into property sub-rows, each with its own keyframes. `U` shows only properties that have keyframes; `UU` shows only properties changed from default.
- **Translation:** A frame track expands into one sub-row per decoded field (TL-31 "sub-track columns"), each drawn as a state or value strip. A `U`-style key reveals only fields whose value changes within the visible window or selection, which hides most constant fields.
- **Class:** DIFFERENTIATOR.
- **Status:** Partial. TL-16 ("changed layout for richer data") and TL-31. Missing: the reveal-only-changing filter and per-field sub-rows as a general mechanism.

### 13. Track header switches: solo, hide, lock, shy, pin
- **Tools:** After Effects; Unreal; Unity. https://helpx.adobe.com/fi/after-effects/using/layers.html , https://dev.epicgames.com/documentation/en-us/unreal-engine/sequencer-track-list-in-unreal-engine , https://docs.unity3d.com/Packages/com.unity.timeline@1.8/manual/trk-list-overview.html
- **How:**
  - After Effects: solo shows only soloed layers; shy marks a layer, and a global "hide shy" toggle removes all shy rows at once; lock prevents selection.
  - Unreal: Ctrl+O expands or collapses selected tracks, Shift+O includes children; F2 or triple-click renames.
  - Unity: lock and mute per track and per group.
  - UNVERIFIED: Unreal and Blender pin a track to the top so it stays while others scroll.
- **Translation:** Solo temporarily shows only these tracks. Shy means "I rarely need this", with one global toggle. Pin keeps a reference track (clock, trigger, state) sticky at the top while scrolling many rows. Lock freezes a track's time offset and height against accidental drags. Mute excludes a track from search, jump and statistics.
- **Class:** EXPECTED (pin and shy: DIFFERENTIATOR).
- **Status:** TL-17 lists a panel only. NEW switches.

### 14. Track list search and filters with a visible "filtered" indicator
- **Tools:** Blender; Unreal. https://docs.blender.org/manual/en/4.0/editors/dope_sheet/introduction.html , https://dev.epicgames.com/documentation/en-us/unreal-engine/sequencer-track-list-in-unreal-engine
- **How:**
  - Blender: the channel name filter is multi-word; text splits on whitespace and each word matches as a substring ("lo ro" matches location and rotation). There is an "only show errors" filter and a filter by collection.
  - Unreal: a search field plus a Filters menu of track types; the Filters button shows a red dot while any filter is active.
  - UNVERIFIED: Blender "Only Show Selected".
- **Translation:** Type to filter rows by name, protocol or id; chips for "has errors", "has events in view", "changed in range". Show a dot or counter whenever rows are hidden ("12 of 40 tracks").
- **Class:** EXPECTED for 20+ tracks.
- **Status:** NEW. TBL-2 is a table of tracks, not a filter.

### 15. Snapping with snap lines and temporary bypass
- **Tools:** Premiere; Final Cut. https://community.adobe.com/t5/premiere-pro-discussions/snap-to-timeline-feature-in-premiere-pro/m-p/11822389
- **How:** With snap off, holding Shift near an edit point snaps the playhead to it (per the forum thread). UNVERIFIED: `S` (Premiere) and `N` (Final Cut) toggle snapping, and can be pressed mid-drag; a full-height snap line with small arrowheads appears at the snap target; Final Cut tints the skimmer when snapped.
- **Translation:** Cursor, range edges, marker ends and measurement ends snap to event start/end, markers and range ends within about 6 px. Draw a full-height snap line plus a small label naming what was snapped to ("CAN 0x123 end"). Hold a modifier to bypass. Snap targets come only from visible tracks, and at segmented zoom from group edges only.
- **Class:** EXPECTED.
- **Status:** NEW for cursor and ranges. TL-35 is hover hit-testing only.

### 16. Heatmap and hit ticks over the scrubber
- **Tools:** YouTube "Most replayed". https://vidiq.com/blog/post/most-replayed-scenes-youtube-video/
- **How:** On hovering the progress bar, a grey area graph appears above it; height is replay intensity. The single highest peak gets a "Most replayed" label with thumbnail and timestamp. Clicking a peak seeks there.
- **Translation:** The overview strip (#9, #10) carries an area graph of event density, errors or search hits (segmentation counts already exist, CORE-4), auto-labels the top one to three peaks ("burst: 4.2k frames/s", "first error") and jumps on click. Search results appear as ticks on it.
- **Class:** DIFFERENTIATOR.
- **Status:** Partial. TL-30 (density per track) and TL-21. Missing: density in the overview, auto-labelled peaks, search-hit ticks.

### 17. Chapters (segmented overview)
- **Tools:** YouTube chapters; Twitch VOD chapters. https://www.fonearena.com/blog/313703/youtube-video-chapters-progress-bar.html , https://www.dacast.com/support/knowledgebase/new-chapter-markers/
- **How:** The progress bar is cut into segments with small gaps. Hovering shows the chapter title. UNVERIFIED: the hovered segment thickens; next/previous chapter keys.
- **Translation:** Chapters are generated from structure the apps already detect (device reset, connect/disconnect, power state from CORE-45, test step, trigger hit from CORE-43) plus manual chapter markers. The overview is segmented, the current chapter name sits in the header, and there is a previous/next chapter jump.
- **Class:** DIFFERENTIATOR.
- **Status:** NEW as navigation. TL-26 draws ranges, and reset detection stays in the apps.

### 18. Scrub preview on the overview
- **Tools:** YouTube and Netflix-style players. https://divadocs.deltatre.net/docs/divadoc/5.9/web/scrubbing/
- **How:** Hovering or dragging the scrubber shows a thumbnail above it, aligned to the hovered timecode, with the time and chapter title.
- **Translation:** Hovering the overview pops a small card: a miniature render of that window (for example 200 px for the next N ms at the current zoom), the time in both modes (TL-22), the chapter, and the two or three highest-priority events there (errors first).
- **Class:** DELIGHT.
- **Status:** NEW.

### 19. Live "now" line, follow modes, fixed-cursor mode
- **Tools:** Resolve cut page Fixed Playhead; Gantt today line. https://www.steakunderwater.com/VFXPedia/__man/Resolve18-6/DaVinciResolve18_Manual_files/part712.htm , https://forum.blackmagicdesign.com/viewtopic.php?p=363124 , https://www.projectmanager.com/blog/gantt-chart-dependencies
- **How:** In Fixed Playhead mode the playhead stays at the centre and content scrolls past it while playing or jogging. Users ask in the forum for a toggle for playhead auto-scrolling. Gantt tools draw a vertical today line. UNVERIFIED: Premiere's no-scroll / page-scroll / smooth-scroll options; live players' "jump to live" pill.
- **Translation:** A distinct "now" line for live capture. Follow mode pins "now" at about 85% of the width; any manual pan or zoom-out breaks follow and shows a "Live" pill that re-attaches on click or End. Offer a page-flip option for people who want to read a stable picture. Fixed-cursor mode suits replay (#22).
- **Class:** EXPECTED for live tools.
- **Status:** Partial. TL-29 ("switch back to real time") and TBL-1 ("stick to the end"). Missing: the now line, follow-break rule, re-attach affordance, follow styles.

### 20. Compare two captures
- **Tools:** DaVinci Resolve. https://tryuncle.com/learn/davinci-resolve/how-to-compare-two-timelines-in-davinci-resolve , https://www.steakunderwater.com/VFXPedia/__man/Resolve18-6/DaVinciResolve18_Manual_files/part829.htm
- **How:** Right-click another timeline > Compare With Current Timeline opens a comparison window with both timelines stacked, linked playheads, changed sections highlighted and a change list. Right-click a highlighted area > Accept Change. Separately, stacked timelines put two timelines in one page.
- **Translation:** A good run against a bad run: two captures stacked, aligned on a chosen anchor event (#21), cursors linked. A diff list covers missing or extra frames, differing payloads and timing deltas above a threshold; clicking an entry reveals it. No "accept change".
- **Class:** DIFFERENTIATOR.
- **Status:** NEW.

### 21. Align sources by a common event
- **Tools:** DaVinci Resolve Auto Align Clips. https://digitalproduction.com/2026/04/24/switching-to-resolve-selects-and-assembly-in-multicam-editing/
- **How:** Select clips, right-click > Auto Align Clips, then choose based on timecode or based on waveform. Clips slide into sync.
- **Translation:** Select an event on track A and one on track B, then "align these" computes the offset and applies it as a timeshift. "Auto align" matches by cross-correlating event patterns or a shared signal. Show the applied offset as a badge on the track header, with reset.
- **Class:** DIFFERENTIATOR.
- **Status:** Partial. CORE-28 and TL-23 cover clock domains and stretch between two points. Missing: the two-click align gesture, auto-align, the offset badge.

### 22. JKL shuttle and stepping
- **Tools:** Avid (and every NLE). https://resources.avid.com/SupportFiles/attach/70024_MediaComposer_FilmComposer_Keyboard.pdf , https://resources.avid.com/SupportFiles/attach/Interplay_Central/IPC_Help/InterplayCentral_Help/UG_Media.16.09.html , https://dev.epicgames.com/documentation/en-us/unreal-engine/sequencer-hotkeys-in-unreal-engine
- **How:**
  - `L` plays forward; repeated presses give 2x, 3x, 5x, 8x. `J` does the same in reverse. `K` stops.
  - `K`+`L` held gives quarter-speed forward; `K`+`J` quarter-speed reverse.
  - Holding `K` and tapping `L` or `J` steps one frame.
  - Unreal: `.` / `,` step to the next or previous keyframe or section bound.
- **Translation:** Replay moves the cursor through recorded time, so cursor-following views (tables, gauges, register viewer) animate. `J` / `L` set speed multiples; `K` plus a tap steps by event on the focused track; `,` / `.` step to the next event on any visible track. For sparse data add "event-paced" replay (constant events per second), since real-time replay of a 10-minute idle gap is useless.
- **Class:** DIFFERENTIATOR.
- **Status:** Partial. TL-27 (arrow-key jumps) and TL-29 (pause/resume). Missing: replay itself, speed ladder, event-paced mode.

### 23. Tagging panel with lead and lag
- **Tools:** Hudl Sportscode; Dartfish. https://www.hudl.com/support/manuals/sportscode/code/code-window , https://hudl.com/support/manuals/sportscode/introduction/quick-reference/common-sportscode-terms , https://support.dartfish.tv/en/support/solutions/articles/27000048166-how-to-tag-a-video-clip
- **How:**
  - Sportscode: a user-built window of code buttons. Pressing one during live video creates an instance on that code's timeline row. Lead time automatically extends the instance backwards and lag time forwards, because you react after the fact. Labels are attached text. The code matrix is a grid of code rows × labels with counts; UNVERIFIED: clicking a matrix cell plays those instances.
  - Dartfish: `n` creates an event; Shift+I / Shift+O set its start and end; tagging panels have per-button keyboard shortcuts.
- **Translation:** TL-25 as a configurable panel of named buttons with hotkeys ("glitch seen", "pressed button", "motor stalled"), each with lead and lag so the range covers what led up to it. Results land on a user track per tag. A count matrix (tag × track or kind) feeds CORE-41 and CORE-44.
- **Class:** DIFFERENTIATOR.
- **Status:** Partial, TL-25. Missing: the panel, hotkeys, lead/lag, labels, matrix.

### 24. Focus an entity: its marks brighten, others fade
- **Tools:** League of Legends Pro View advanced timeline. https://www.sportsvideo.org/?p=160729
- **How:** Kills and objectives are icons on the timeline; clicking one jumps there. Locking the camera on one champion brightens that champion's marks and fades the rest.
- **Translation:** Click a CAN id or module to lock focus: across all tracks, the overview and the index, its events go to full contrast and everything else to about 30%. Esc clears. Jump keys (TL-27) then walk only focused events.
- **Class:** DIFFERENTIATOR.
- **Status:** Partial, TL-28. Missing: sticky focus on a kind, applied to overview and index, scoping the jump keys.

### 25. Step into a compound item, with a breadcrumb
- **Tools:** Final Cut compound clips; After Effects precomps; Unreal subsequences. https://dev.epicgames.com/documentation/en-us/unreal-engine/sequencer-editor-reference-in-unreal-engine (the fetch did not return real content)
- **How (UNVERIFIED):** Double-click a compound item to open its inner timeline in place; a breadcrumb or back arrow above the timeline returns. An item can also expand inline to show its parts as sub-rows.
- **Translation:** A repeating-sequence entry (CORE-7), a compacted "N similar" group (CORE-38), a transaction or a virtual event (CORE-47) either expands inline into child rows or is stepped into: the view fits it, shows only the contributing tracks, and a breadcrumb reads `capture > boot #3 > I2C init`.
- **Class:** DIFFERENTIATOR.
- **Status:** NEW.

### 26. View history (back and forward)
- **Tools:** Final Cut timeline history arrows; browser-like. UNVERIFIED, no source retrieved.
- **How:** Every jump, fit or step-in pushes the view (time window, vertical scroll, focus) on a stack; Alt+Left / Alt+Right move through it.
- **Translation:** Direct, and it pairs with TL-27 jumps and #5 toggle-back. Small jumps should not flood the stack: push only when the window changes by more than about one screen.
- **Class:** EXPECTED once jumps exist.
- **Status:** NEW.

### 27. Dope-sheet drawing: diamonds, hold bars, summary row
- **Tools:** Blender dope sheet; Godot. https://docs.blender.org/manual/en/4.0/editors/dope_sheet/introduction.html , https://docs.godotengine.org/en/stable/tutorials/animation/animation_track_types.html
- **How:** Godot draws keys as filled diamonds. UNVERIFIED (Blender, from memory): instant keys are fixed-pixel-size diamonds regardless of zoom; a bar connects two consecutive keys with identical value (a "hold"); a collapsed parent row and the top Summary row show a diamond wherever any child has one; a selected key is white and an unselected one dark.
- **Translation:** Zero-duration events get a constant-size diamond or tick, which fixes the minimum-width problem in TL-35. Unchanged value between two samples draws as a hold bar. A collapsed group (TL-19) shows a merged summary strip of its children, so collapsing never hides activity or errors.
- **Class:** EXPECTED (summary row: DIFFERENTIATOR).
- **Status:** Partial. TL-9, TL-35, TL-19. Missing: the summary row for groups, hold bars.

### 28. Dependency and relation arrows
- **Tools:** Gantt tools. https://www.projectmanager.com/blog/gantt-chart-dependencies
- **How:** Arrows run from the end of the predecessor bar to the start of the successor. You create one by dragging from one bar's end to another's start. The critical path (the longest dependent chain) is drawn in a distinct colour.
- **Translation:** Arrows for request to response, trigger to effect, IRQ to handler log line, and the TBL-1 "races". They draw only for the hovered or selected event by default, to avoid spaghetti. A "show chain" command highlights the whole causal chain and dims the rest (CORE-44). The user can draw a link between two events as an annotation.
- **Class:** DIFFERENTIATOR.
- **Status:** Partial. TL-24 "arrows" (free annotations), TBL-1 races (table only). Missing: data-driven links on the timeline, chain highlight.

### 29. Graph view conveniences
- **Tools:** After Effects graph editor; Rive. https://aejuice.com/blog/how-to-use-graph-editor-in-after-effects/ , https://rive.app/docs/editor/animate-mode/interpolation-easing
- **How:** Buttons for "Fit all graphs to view" and "Auto-zoom graph height" (the vertical range follows what is visible). A value graph versus a speed graph (the derivative), with an optional faint reference graph showing the other one. UNVERIFIED: Blender "Normalize" scales every curve to -1..1 so different units overlay.
- **Translation:** For TL-20: auto-fit Y to the visible window with a lock toggle; a derivative (rate-of-change) view; normalised overlay of several signals with per-signal scales in the legend; a ghost reference curve from another capture (#20).
- **Class:** EXPECTED (auto-Y), DIFFERENTIATOR (derivative, normalise).
- **Status:** Partial, TL-20 ("auto and manual limits", "several values on one chart"). Missing: auto-Y that follows the view, derivative, normalise, reference.

### 30. Flags on kinds, and saved searches
- **Tools:** DaVinci Resolve flags and smart bins. https://tutkit.com/en/text-tutorials/1788-davinci-resolve-efficient-use-of-flags-and-markers
- **How:** A marker belongs to a point in time. A flag belongs to the clip, used to mark clips that belong together. UNVERIFIED: a flag shows on every instance of the same source; smart bins are saved filter rules that fill themselves.
- **Translation:** Flag "CAN id 0x1A0" once and every instance carries the colour dot in every view. A saved search (CORE-24) is a named, self-updating entry in the index and can be shown as its own virtual track (CORE-47).
- **Class:** DIFFERENTIATOR.
- **Status:** Partial, TBL-1 ("comment or colour on one event or on all of a kind", "flag and count"). Missing: saved searches as named live collections.

### 31. Two-tier time ruler and semantic zoom levels
- **Tools:** Gantt timescales; Apple Photos. https://support.apple.com/en-us/guide/photos/pht56eafa987/6.0/mac/11.0
- **How:** Photos pinches between discrete Years / Months / Days views. UNVERIFIED: MS Project stacks major and minor timescale tiers (months over days).
- **Translation:** The ruler has a coarse upper row that stays readable ("12:03:14" or "T+5 s") and a fine lower row ("+250 ms"), so labels never need the full timestamp. Named zoom presets (1 s, 1 ms, 1 µs per division) sit on keys.
- **Class:** EXPECTED.
- **Status:** Partial, TL-15 ("proper time strip") and TL-22. Missing: the tiered design, presets.

### 32. Annotations anchored to events, not only to time
- **Tools:** Premiere "Ripple Sequence Markers". UNVERIFIED, no source retrieved.
- **How:** With the option on, markers move with content when material is inserted or removed upstream; off, they stay at absolute time.
- **Translation:** A marker or comment is anchored either to a track's event (and survives `timeshift` in CORE-3, clock-domain shifts in CORE-28 and backfill in CORE-48) or to absolute time. Choose per marker; default to event-anchored when dropped on an event.
- **Class:** EXPECTED (the breakage is silent without it).
- **Status:** NEW.

### 33. Alternative interpretations in one slot
- **Tools:** Final Cut auditions. UNVERIFIED, no source retrieved.
- **How:** One timeline item holds several alternatives, with a badge on it; a popup or key cycles through them in place.
- **Translation:** The same bytes decoded by several decoders or settings (baud rate, endianness, DBC version) live in one row; a badge cycles through them without re-layout.
- **Class:** DELIGHT.
- **Status:** NEW.

### 34. Content previews on items, and mini rows
- **Tools:** Filmstrips and waveforms on clips in all NLEs; iMovie. UNVERIFIED, no source retrieved.
- **How:** Clips show thumbnails or a waveform scaled to the clip. Track height presets switch between name only, a small strip and a full preview.
- **Translation:** An event wide enough shows decoded text inline, with progressive detail (id, then id plus name, then id plus fields). A minimised row becomes a 4-8 px sparkline or tick strip instead of disappearing. Three height presets per track on a key.
- **Class:** EXPECTED.
- **Status:** Partial, TL-16 and TL-39. Missing: level-of-detail text rules, the mini-row form.

### 35. Skip idle
- **Tools:** Netflix "Skip Intro". https://www.channelnews.com.au/netflix-trials-skip-intro-button-for-shows/
- **How:** A button appears only while playback is inside a known skippable span; pressing it jumps to the span's end.
- **Translation:** While the cursor or view sits in a long empty span, show a small "Skip 4.2 s idle" pill that jumps to the next activity. It complements #4 for users who keep true time.
- **Class:** DELIGHT.
- **Status:** NEW. TL-27 has next-event jumps but no contextual affordance.

### 36. Hidden-state indicators everywhere
- **Tools:** Final Cut's diamond on the Index button; Unreal's red dot on Filters (sources in #11 and #14).
- **How:** Any non-default visibility state lights a small badge on the control that can undo it.
- **Translation:** Apply to filters, solo, shy, focus, gap collapse, dim, timeshift offsets and rollback (TL-29). A single "what's hidden" popover lists them with a reset for each.
- **Class:** EXPECTED for an analysis tool (trust).
- **Status:** NEW.

### 37. Shortcut discoverability
- **Tools:** Unreal's hotkeys page and several rename gestures. https://dev.epicgames.com/documentation/en-us/unreal-engine/sequencer-hotkeys-in-unreal-engine
- **How:** Unreal offers F2, triple-click or a context menu for rename. UNVERIFIED: tooltips that show the key, and a searchable command palette.
- **Translation:** Every button tooltip shows its key. `?` opens an overlay of the timeline keys. The widget exposes its command list so apps can put it in their palette.
- **Class:** EXPECTED.
- **Status:** NEW.

### Looked at, little to borrow
- Final Cut keyword ranges: the same as range markers with tags (#6, #7).
- Git history graphs, Time Machine, Google Maps timeline, TimelineJS: nothing concrete retrieved, and nothing beyond #17 and #31. UNVERIFIED.
- Rive and Godot key snapping to a fixed interval (https://rive.app/docs/editor/animate-mode/timeline): it does not translate. Engineering time has no frame grid, so snap to events (#15), not to a grid.
- Time remap, the magnetic timeline as an editing model, "Accept Change" merges: editing concepts with no meaning for a viewer.

## Things to avoid

1. **Zoom that does not anchor where the user expects.** Premiere 24.4 shipped Alt+scroll zooming to "a totally different timeline area"; Adobe had to fix it to zoom at the cursor. Keep pointer-anchored for wheel and pinch (TL-11 tests it); use the cursor or view centre for keyboard zoom, never something else. https://community.adobe.com/t5/premiere-pro-bugs/24-4-1-alt-scroll-zoom-function-in-timeline-not-zooming-to-mouse-cursor/idc-p/14638842
2. **Runaway zoom on fast or inertial scroll.** Premiere users report the timeline zooming all the way in when scrolling fast. Clamp per-frame zoom and make it reversible with #5. https://community.adobe.com/t5/premiere-pro-discussions/timeline-zooms-in-all-the-way-after-zooming-with-mouse-scroll/m-p/14673206
3. **The view yanking back to the playhead during playback or live.** Premiere bug threads: "Timeline jumps back to playhead anytime I click while playback" and being unable to move the playhead while playing after zoom or scroll. A manual pan must break follow and stay broken until the user re-attaches (#19). https://community.adobe.com/t5/premiere-pro-bugs/timeline-jumps-back-to-playhead-anytime-i-click-while-playback-i-press-play-or-stop/idc-p/13069056
4. **Auto-scroll with no off switch.** Resolve forum threads ask for a toggle for playhead auto-scrolling and complain about cut-page scrolling (thread titles only; content not read). https://forum.blackmagicdesign.com/viewtopic.php?p=363124 , https://forum.blackmagicdesign.com/viewtopic.php?p=737106
5. **Layout that moves things without being asked.** The Final Cut magnetic timeline costs editors sync and timing and leaves stray one-frame slivers, and the override modes are destructive. For eventfull: gap collapse, lanes and auto-align must be explicit, visibly marked and one click to undo. https://www.dvinfo.net/forum/archive/index.php/t-497563.html , https://www.premiumbeat.com/blog/fcpx-quick-tip-how-to-use-the-position-tool-to-override-the-magnetic-timeline/
6. **Range markers that hide the number people want.** Resolve's split marker shows record in and out but no duration field. Always show the duration, and let the user type it. https://forum.blackmagicdesign.com/viewtopic.php?p=741249
7. **Markers landing on the wrong target.** A Premiere thread asks why markers go onto clips "even if not selected". Make the rule explicit: on the hovered or selected event if there is one, otherwise on the timeline, and show which in the toast. https://community.adobe.com/t5/premiere-pro-discussions/markers-in-premiere-pro-why-are-they-added-to-video-and-audio-even-if-not-selected/m-p/10978480
8. **Removing a one-shot path in favour of magic sync.** Frame.io V4 dropped the explicit "export markers as comments" checkbox for automatic sync, and users report markers not arriving. Keep plain export/import of markers alongside any sync. https://community.adobe.com/t5/premiere-pro-discussions/pr-25-frame-io-v4-export-timeline-markers-as-comments/td-p/15540331
9. **Simplifying the timeline until capability is lost.** A Descript feedback item is titled "Timeline editing upgrade is limiting function" (title only). https://feedback.descript.com/feature-requests/p/timeline-editing-upgrade-is-limiting-function
10. **Always-on overlay clutter.** Frame.io shows drawn annotations only when their comment is selected. Do the same for arrows, boxes and relation lines (#7, #28).
11. **UNVERIFIED, from experience with these tools:** modal tools that change what a plain click does (blade, position); tiny hit targets on marker heads and range ends; a skimmer that cannot be switched off; track headers with ten unlabeled icon toggles.

