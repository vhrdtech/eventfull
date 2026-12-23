# Track inspector

Mockups of three steps from a lane to everything known about its track: the hover card, an overview behind the i
button, and an inspector window. They are drawings: no app code changes. Start at `index.html`. The pages link to each
other at the top, with a dark/light switch. `png/` holds them as pictures, `NAME.png` dark and `NAME-light.png` light.

![The hover card, the overview of a bursts track, and the inspector open at its contents](png/index.png)

| Page | Shows |
|---|---|
| `index.html` | the three steps, two layouts of the inspector (Q282), and where it lives (Q285) |
| `overview.html` | the overview of an events, a series, and a grid track; picture or numbers first (Q283) |
| `contents.html` | what is in the track: one figure per kind; when the spread is computed (Q286) |
| `type.html` | the item type as a readable structure and its bytes; the second tab shows its `ww_self` record |
| `storage.html` | the file with its chunks' times, chunks along time, and compression (Q284); the states of a chunk |
| `provenance.html` | the chain of producers and tracks, and the producer's settings |
| `today.html` | the window as it is now, with the source of each line |

## Three levels

| Level | Opens by | Answers | Reads |
|---|---|---|---|
| Hover card (`../tooltips`) | resting on the lane | what is this item? | what the lane has read |
| Overview | the i button | what is this track, and is it in order? | definition, directories, and summaries; no payload |
| Inspector | a line of the overview, or Inspect | how is it built, stored, and made? | the open section's own data, in the background |

- A line of the overview opens the inspector at the section of that name. The pinned card's type name opens it at Type.
- The inspector's sections are Overview, Contents, Type, Storage, Made from, and Time. All six stand in the rail for
  every track, each with one fact, so a section is chosen by what it says.
- A box in Made from opens that track in the same window, with a way back.
- Show in lanes scrolls to the track. A click in a time figure moves the cursor there.
- A section left closed reads nothing.

## Rules

| Rule | Detail |
|---|---|
| Content is derived | Names, texts, units, and digits come from the track, its type, or the store. Fixed are section names, column heads, and words of the contract such as "spans". |
| No field of use is known | No text or figure is written for sound, CAN, or video. A new item type needs no code. |
| The kind picks the figure | Events: items along time and each field's spread. Series: envelope, spread, extremes. Grid: heat map, and mean and most along each axis. |
| Three numbers | Events: count, rate, mean length. Series: rate, largest magnitude, channels. Grid: step rate, extent of each axis, mean cell. |
| Colour | The kind's lane colour carries the track's own data; the rest is grey. Red marks trouble, or as a thin line what is picked. |
| Missing data | A dash, and one quiet line at the foot that names what the file does not hold. |

| State | Shown as |
|---|---|
| Being written | green state in the header; open chunks have a dashed green edge; numbers hold still as in `../tooltips` |
| Computing | blue progress in the figure's place, with Cancel; what is counted so far is drawn |
| Stale result | a warning in the header: an input changed since; Made from marks which |
| Damaged | a red chunk with a cross where its data belongs, and the error's text |
| Hole | its kind and title from `HoleKind` (missing, backfill, damaged, pruned, gap, evicted) |
| Several runs | one strip per layer in Storage and Time, the newest on top |

Time holds the clock, its rate and origin, its maps to other clocks with their error, and the covered stretches with
every hole. It has no page of its own here, because the sample project has one clock and no hole.

## Today's lines

`S` is `eventfull_view/src/sheet.rs`, `I` is `eventfull_timeline/src/widget/info.rs`.

| Line | Value from | Fixed in code |
|---|---|---|
| Kind and item type, `S:241` | definition | kind words `S:153`, type phrases `S:169`; a foreign type prints Rust's debug text, `S:186` |
| label, dimensions, number, `S:246` | definition | row names of label and number |
| kind, `S:247` | definition | every phrase, `S:336` |
| items, `S:248` | the type's crate and path | "raw bytes", "unknown" |
| id, `S:252` | store | row name |
| relations, `S:254` | definition | only a count is shown |
| Origin rows, `S:256` | producer | group name |
| clock, rate, `S:267` | clock | "ticks/s" |
| period, scale, unit, `S:269` | definition | the unit is a crate and path, not a symbol |
| count, from, to, `S:304` | store | "items", "samples", "time steps", `S:293` |
| in memory, on disk, `S:310` | store | "none, kept in memory" |
| chunks, `S:318` | store | events tracks only |
| Runs, `S:320` | store | one sentence per run |
| producer, commit, `S:280` | run record | row names |
| inputs, `S:285` | run record | "N runs read"; no name of an input |
| "Not read", "Reading…", `I:194` | store's error | the words |
| view lanes, `I:154` | view's id and sources | the sentences |
| host's rows and note, `I:178` | the app | see below |

An app adds rows with `Timeline::set_lane_notes`. Scopewright's (`sw_timeline_ui/src/notes.rs`) are the largest fixed
part: phrases for where a date comes from, a "File" and a "Tags" group, and a note on estimated places. Its lane heads
use a fixed list of describers per known type.

Most values are therefore derived, but the words around them are not, and much is left out: the type's fields, texts,
and units, the settings, the inputs' names, the storage layout, and the holes.

## What the data gives

| Subject | Available from | Missing |
|---|---|---|
| Identity, kind, relations, hints, origin | `TrackFacts` and the track's definition | – |
| Item type: fields, texts, units, since, defaults, variants | the type's bundle, `ww_self::ApiBundle` | a view model that makes a tree of it |
| Values by field | `eventfull_field`, `eventfull_view::decode` | spread over a whole track; summaries hold least, most, and sums only |
| Chunks: place, items, bytes | `EventReads::explain`, `SeriesReads::explain` | the same for grids |
| Compression | `ChunkCodec`, for chunks already parsed | bytes per column and codec without reading payloads |
| Size | `RunReader::track_bytes` | a grid's chunks: it reports 0 B (CORE-214) |
| The file: pieces, blocks, index, records | ww_tape's `FileBlocks`, from block heads alone | a store reader that names each block's owner |
| Bytes per item field | – | not available: an item's fields are packed as one column |
| Clock maps | view's `ClockGraph` | – |
| Holes | `Store::gaps`, `open_gap`, `evicted`, and `HoleKind` | why a gap exists: `Gap` has no reason |
| Producer, inputs, covered stretch | `RunRecord`, `read_by` | commit is empty for the built-in producers; no date of the run |
| Settings | the record's bytes | their type: saved without a bundle or wire version, so names, texts, and units cannot be read back (CORE-216) |
| Stale or damaged | `verify_lineage`, chunk verdicts | – |
| Live state, layers | `LaneState`, `Store::layers` | – |

## Choices

Q282 and Q283 are answered with A, Q284 with a third form (23 December 2026). Q285 and Q286 are open.

| | Question | Recommended | Other |
|---|---|---|---|
| Q282 | How is the inspector laid out? | A: sections at the left, each figure large | B: everything on one board, each figure small |
| Q283 | What does the overview show first? | A: the picture; the track is recognised before a word is read | B: the numbers |
| Q284 | Which storage picture leads? | answered: the file read like a page, each chunk with its number and start time; along time below it, for a grid with the levels of its summaries | – |
| Q285 | Where does the inspector live? | a window of its own; it stays while the lanes move, and two can be compared | a docked panel; it takes width from the lanes |
| Q286 | When is a whole track's spread computed? | when Contents opens, in the background, with progress and Cancel | only on a button |

## Steps

Each step fits one session and lands alone. The readers come first.

| | Step | Touches | Needs | Tests |
|---|---|---|---|---|
| A1 | Count a grid's chunks in `track_bytes`; `explain` for grids (CORE-214) | `eventfull_store`: `read/bytes.rs`, `read/explain.rs`, grid reads; `eventfull_timeline`: `widget/reads.rs` | – | first a failing test: a grid's bytes equal its blocks' lengths |
| A2 | A storage report: each block's owner, kind, place in piece and time, and bytes per column and codec, from heads alone | `eventfull_store`: new `read/layout_report.rs`, over `FileBlocks` | A1 | lengths sum to the file's; several pieces, a live run, a damaged block |
| A3 | A whole-track spread: fields, samples, or cells into bins, with progress and Cancel | new crate `eventfull_spread`, over `eventfull_field` and `eventfull_follow` | – | equals a naive count; cancelled midway; empty and constant tracks |
| B1 | Save the settings' type and wire version with a run, and the producer's commit (CORE-216) | `eventfull_follow`: `record.rs`; every producer crate: a saved bundle of its `Settings` | – | settings read back by name, text, and unit from a file alone |
| B2 | A bundle type as a tree: fields, texts, units, since, variants, nesting, sizes; and the `ww_self` record behind it, for the second tab | `eventfull_view`: new `inspect/type_tree.rs` | – | nested, enum, optional, and recursive types; a type without a bundle |
| B3 | The overview as data: header, three numbers, picture, lines, states | `eventfull_view`: new `inspect/overview.rs`, in place of `sheet.rs` | A1 | each kind, live, stale, damaged, empty |
| C1 | The overview behind the i button (Q283); `sheet.rs` goes | `eventfull_timeline`: `widget/info.rs`; `eventfull_gallery`: `lane_info.rs` | B3 | pictures per kind in both themes; closes, moves, takes the wheel |
| C2 | The inspector's window, rail, and sections, with Overview and Type (Q282, Q285) | `eventfull_timeline`: new `inspector/`; gallery page | B2, C1 | a line opens its section; two windows; keyboard |
| C3 | Storage (Q284) | `eventfull_view`: `inspect/storage.rs`; `eventfull_timeline`: `inspector/storage.rs` | A2, C2 | pictures per kind and chunk state; bounded shapes at a million chunks |
| C4 | Contents of events and series (Q286) | the same two crates: `contents.rs` | A3, C2 | pictures; progress, Cancel, and a live track |
| C5 | Contents of grids | the same | C4 | a grid of one and of two axes |
| C6 | Made from: chain, settings, stale inputs | the same two crates: `made_from.rs` | B1, C2 | a chain of three, a stale input, a missing input, an older file without a settings type |
| C7 | Time: clocks, maps, layers, holes | the same two crates: `time.rs` | C2 | mapped clocks, each `HoleKind`, two layers |
| D1 | An app adds facts with their source to a section, in place of `LaneNote` | `eventfull_timeline`: `widget/info.rs`; Scopewright: `notes.rs`, `facts.rs` | C2 | the app's facts stand in their section |

- A1, A3, B1, and B2 need nothing and can run side by side. The shortest way to something visible is A1, B3, C1.
- B3 and D1 change public types, so consumers must be updated with them. B1 changes no saved type: `TypeRef` has the
  fields and they are left empty now.
- A run's date and a gap's reason need new fields in saved types. They are left out until someone needs them.

## Where the numbers come from

All tracks, sizes, and values are of one project made for these pages with the crates at 0.129.1: a 45 s sound file
imported as a series, `eventfull_spectrogram` and `eventfull_bursts` run over it. The block lengths sum to the file's
18 849 792 bytes.

- The bursts ran with a ratio of 6 dB on and 3 dB off, not the default, so that the track has enough items.
- The sound file's name is replaced by "recording".
- Texts of fields are those saved in the file. The settings' texts are shortened from the source, because a file does
  not hold them yet.
- The states of a chunk, being written and damaged among them, are drawn, not taken from the project.
