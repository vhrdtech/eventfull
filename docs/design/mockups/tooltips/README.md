# Tooltips

Mockups for one design of every tooltip over the lanes, heads and ruler, in eventfull and Scopewright. They are drawings:
no app code changes. Start at `index.html`: it has the main pictures and what was settled. The pages link to each
other at the top, with a dark/light switch. `png/` holds them as pictures, `NAME.png` dark and `NAME-light.png` light.

![Resting on a lane, resting on the ruler, and a pinned card in four moments](png/index.png)

| Page | Shows |
|---|---|
| `index.html` | resting on a lane, resting on the ruler, a pinned card while the lanes move |
| `buses.html` | digital lines, bus of lines, UART, I2C, SPI, CAN, packets, commands, logs, states, a pinned card |
| `signals.html` | series in every form, heat maps, histogram, bursts, rate, video |
| `notes.html` | blocks, imported files, comments, markers, agents' items, job results, expected, compared and linked items |
| `empty.html` | no data under the pointer, twelve reasons |
| `dense.html` | dense groups, overlapping and nested items, arrows, the pinned list |
| `heads.html` | every part of a head, the strip, folded lanes and groups, buttons that are off |
| `ruler.html` | every lane's value at one time, the pointer's time, cursor, playhead, marker, selection, project's end, transport, bottom bar |
| `numbers.html` | numbers that hold still: before and after, rules, every place that writes one |
| `rules.html` | placement, timing, live data, width, dark beside light |
| `today.html` | today's cards, and every place with or without one |

## Settled

| | Question | Answer |
|---|---|---|
| Q261 | How does one see all the fields? | `P` pins the card with them |
| Q262 | Where does the card lie? | under its lane, beside the pointer's column |
| Q263 | How are several lanes read at one time? | resting on the ruler writes each lane's value; a lane shows only its own card |
| Q264 | How is time written in the quick card? | two lines |
| Q265 | What does a dense group show? | counts by kind, and the nearest item |

## The card

One card for everything, at most eight short lines. A line without content is left out.

| Order | Line | Content |
|---|---|---|
| 1 | title | mark in the item's colour, what it is; at the right its key value: size, level, outcome |
| 2 | time | start, and at the right the duration |
| 3 | distance | to the cursor, and to the last item of the same kind |
| 4 | fields | at most three, the decoder's most useful first; a text wraps in their place |
| 5 | foot | a key and what it shows |

- Nothing is written twice: a value in the title is not a field too.
- Names, units and digits come from the track. No text is written for sound or any other field of use.
- An outcome is a word with a colour, never a colour alone.
- The pinned card has all fields in named groups, with Copy, Go to and close. Time stands there as named rows.

## Numbers

A number that changes moves nothing: not its digits, not its unit, not what stands beside it.

| What | Live readout: steady first | Still card: exact first |
|---|---|---|
| Where | heads, ruler, value labels, transport, bottom bar, panels | a card on one item, a pinned card, a table cell, a copy |
| Decimals | set per field, from the lane's range | as many as the value has, at most what its source can tell apart |
| Prefix | one for the lane or the field | the lane's; without a lane, the value's own |
| Change of prefix | up from 1 200, down under 0.8 of the larger unit | none |
| Width | a place for the sign and for the range's integer digits | rows aligned on the decimal mark |
| Range grows | the width grows at once, and shrinks when the range is set anew | does not apply |
| Zero | 0 with the field's decimals, never −0 | the same |
| No value | a dash in the number's width; the unit stays | the reason in words |
| Rounded value | no "~" | "~" before it |

- Digits are monospace, with a thin space between thousands and a real minus sign. Units have a column of their own.
- Every quantity goes through `exact_units::format`, the one crate that eventfull, vhrd_egui and Scopewright can all use.
- It has prefix, decimals, width and a sign's place for a range. A new `Field` adds what is missing: the margin on a
  change of prefix, a width that only grows, the dash, the unit's place and the space between thousands.
- vhrd_egui's `ve_dash` draws a field. `steady_width` stays for text that is no number.
- Clock times and dates are no quantities: they stay in eventfull's `time_text.rs`.

## Time

| What | Rule |
|---|---|
| Point in time | in the ruler's form, with as many digits as the zoom can tell apart; the item's own start in full |
| Distance | always with its sign, then what it is measured from |
| Zoomed-out point | says how much time and how many samples it covers; least, mean and most, never one value |
| Second clock | its time on a line of its own, with the clock's name |

## Resting on the ruler

After 200 ms each lane in view writes its value at that time, inside its own lane. The values follow the pointer along
the ruler and go when it leaves. A flag or a band's edge on the ruler shows its own card instead.

| Case | Where the value stands |
|---|---|
| Items | in the free strip over them, else under them |
| Lines | where the line is not: right of the column, then left, at the lane's top or foot |
| Heat map | the strongest point of the column, at the lane's foot: the only label over data |
| Lane under 22 px, or no free place | at the right end of its head |
| No value | a dash, with the reason where there is one |
| Folded group | none: it has no single value |
| Lane half in view | in the part in view; lanes out of view are not read |
| Time running down | beside the line where there is room, else in the lane's head |

## A pinned card

| Moment | What happens |
|---|---|
| The lanes scroll or zoom | the card stays where it is in the window; a thin line leads to its item and moves with it |
| Its item is out of view | the line ends at the edge on that side with an arrow and the distance |
| Go to | brings the item back into view |
| Time goes on | its values are those of its item and do not change |
| Its item is dropped from the recording | the card stays and says so |
| `Esc` or ✕ | closes it |

## Where it lies

| Case | Place |
|---|---|
| Lane | 4 px under the lane, 12 px right of the pointer's column |
| No room at the right | left of the column |
| No room on either side | against the window's edge |
| No room under | over the lane |
| Lane as tall as the window | in the lane, 24 px beside the column, at the end away from the pointer |
| Linked items | under the lowest lane an arrow reaches |
| Time running down | the same rule turned: beside the lane, below the pointer's row |
| Head | in the lanes, beside the head |
| Transport, bottom bar | over the button |

## When it shows

| Moment | What happens |
|---|---|
| The pointer moves | the hover line and the ruler's time follow at once |
| It rests 200 ms on a lane, 500 ms on a head or button | the card shows, without a fade |
| It reaches a neighbour within 150 ms | the card changes in place |
| It moves inside one item | the card stays still; over a series or heat map it follows the column |
| Press, wheel, a key that moves the view, a menu | the card closes at once |
| Data under it grows | it changes at most 4 times a second, and never gets smaller |
| The lane scrolls on | it keeps its item until the pointer moves or the item leaves the window |

| Key | Does |
|---|---|
| `P` | pins the card under the pointer; several can be pinned, moved by the title |
| `Esc` | closes the last pinned card |

`P` has no other use in either app.

## Width and cuts

| Content | Rule |
|---|---|
| Quick card | up to 320 px wide |
| Pinned card | up to 380 px wide |
| Path | keeps both ends, cut in the middle |
| Bytes | cut in the middle, the size in the title |
| Text | wraps to four lines; the pinned card has all of it |
| Value | never cut; its unit is scaled |

## No data

The card has the state's light and word from the head, the reason, and what would change it.

| State | Says |
|---|---|
| Not recorded | since when, until when, why; the last value before, named as such |
| Nothing happened | that the track was recording, and the distance to both neighbours |
| Computing | percent and time left; with no known end, how far the results reach |
| Failed | the reason in one sentence |
| Stale | the value, and which input changed |
| Before or after the project | the distance to its start or end |
| After now | when data will reach this point |
| Missing source | which project and where it was |
| Dropped, pruned, damaged | which of the three, and the limit that caused it |
| Reading | only after 300 ms |
| Expected lane, never had data | what it waits for |

## Dense groups

- Several kinds: counts by kind, most first, then the nearest item. A kind with errors is always listed.
- One kind: count, rate, and least, mean and most gap.
- Items with a level: the strongest and the weakest.
- Overlapping rows: the item under the pointer leads, the others are one line.
- Pinned, a group is a scrolling list of all its items.

## Heads and controls

- Each part has its own card: name, light, facts, control, scale.
- A button's card has its name in the menu's words, its key if it has one, and what a click does now.
- A control that is off stays in place. Its card has the reason and what turns it on.
- The strip's card has the name, state, facts and value. A folded group's card has a row per lane with its light.

## Steps

Each step fits one session and lands alone. The numbers come first.

| | Step | Touches | Needs |
|---|---|---|---|
| N1 | `Field`: a prefix with a margin, a width that only grows | `exact_units`: `format.rs` | – |
| N2 | `Field`: the dash, the unit's place, a thin space between thousands | `exact_units`: `format.rs` | N1 |
| N3 | A readout that draws a field; tiles and chips use it | vhrd_egui: `ve_dash`, which takes `exact_units` | N2 |
| N4 | Lane scale, value at the cursor and heat map scale over `Field`, with a sign's place by default | `eventfull_view`: `series/scale.rs`, `series/cursor.rs`; `eventfull_timeline`: `heatmap.rs` | N2 |
| N5 | Durations, distances and rates over `Field` | `eventfull_view`: `time_text.rs`, `ruler/text.rs` | N2 |
| N6 | Sizes and sample rates through one writer | `eventfull_view`: `card.rs`, `overlay`, `sheet.rs`; `eventfull_locations_ui`: `text.rs` | N2 |
| N7 | Decoded fields, table cells and histogram | `eventfull_view`: `decode`, `table`, `histogram` | N4 |
| N8 | Bottom bar: the width button and the chip hold their width | `eventfull_timeline`: `window/width.rs`, `window/tools.rs` | N3, N5 |
| N9 | Audio input: levels, clock, queue, size | Scopewright: `sw_audio_in` (`words.rs`, `take.rs`), `sw_audio_in_ui` (`recording.rs`) | N3 |
| N10 | Spectrum's readout and axis, stream rate, memory share | Scopewright: `sw_timeline_ui` (`spectrum`), `sw_tree_ui` (`stream.rs`), `sw_session_ui` (`ram.rs`) | N3 |
| N11 | A described field states its digits and is written by `Field` | Scopewright: `sw_describe` | N2 |
| T1 | Card's order as data: title, key value, time, distance, up to three fields, foot | `eventfull_view`: `decode` (`Tooltip`), `card.rs` | – |
| T2 | The card's time, distance and aligned numbers (Q264) | `eventfull_view`: `card.rs`, `digits.rs` | T1, N5, N7 |
| T3 | The painter draws that order, in both themes; a gallery page of every card | `eventfull_timeline`: `card.rs`; `eventfull_gallery` | T2 |
| T4 | Placement as a pure function with tests (Q262) | `eventfull_view`: new `card_place.rs`; `eventfull_timeline`: `widget/hover.rs` | T3 |
| T5 | Timing: closing, staying still, four updates a second | `eventfull_timeline`: `widget/hover.rs`, `theme` | T4 |
| T6 | Event items: distance to the last of the kind, main fields first | `eventfull_view`: `decode`, `events` | T5 |
| T7 | A mark for main fields in described items | Scopewright: `sw_describe`, `described.rs` | T6, N11 |
| T8 | Describers without repeats; a new one for SPI | Scopewright: `describe.rs` of UART, I2C, CAN, commands, session, jobs | T7 |
| T9 | Series and digital cards | `eventfull_view`: `series`; `eventfull_timeline`: `widget/reads.rs` | T5 |
| T10 | Heat map and histogram cards | `eventfull_view`: `heatmap`, `histogram`; `eventfull_timeline`: `widget/reads.rs` | T9 |
| T11 | A card for every empty stretch | `eventfull_view`: `holes.rs`, `unrecorded.rs`, `status.rs`, `tape.rs` | T5 |
| T12 | Reasons of jobs and sources for those cards | Scopewright: its jobs and sources | T11 |
| T13 | Dense groups by kind (Q265) | `eventfull_view`: `events`; `eventfull_timeline`: `widget/list.rs` | T6 |
| T14 | Pointer's time on the ruler | `eventfull_view`: `ruler`; `eventfull_timeline`: `ruler.rs` | N5 |
| T15 | Where a lane's value stands, as a pure function with tests (Q263) | `eventfull_view`: new `value_place.rs` | N4 |
| T16 | Resting on the ruler writes the value on every lane in view (Q263) | `eventfull_timeline`: new `widget/values.rs`, `ruler.rs` | T10, T11, T14, T15 |
| T17 | `P` pins the card with all fields; it stays, `Esc` or ✕ closes it (Q261) | `eventfull_view`: `command.rs`; `eventfull_timeline`: new `widget/pinned.rs`; Scopewright: its key list | T6 |
| T18 | The line to its item, the arrow at the edge, Go to (Q261) | `eventfull_timeline`: `widget/pinned.rs` | T17 |
| T19 | One tip for buttons: name, key, text, reason for off | vhrd_egui: `ve_theme` | – |
| T20 | Heads and the strip use the card | `eventfull_timeline`: `widget/head.rs`, `head_facts.rs`, `status.rs`, `strip.rs`; Scopewright: facts as name and value pairs | T5, T19 |
| T21 | Folded lanes and groups use the card | `eventfull_timeline`: `widget/fold.rs`, `overview.rs` | T20 |
| T22 | Cursor, playhead, markers, selection, project's ends | `eventfull_timeline`: `ruler.rs`, `tape.rs` | T5, T14 |
| T23 | Transport and bottom bar use the shared tip | `eventfull_timeline`: `window/transport.rs`, `window/width.rs`, `window/tools.rs` | T19, N8 |
| T24 | Panels use the shared tip in place of `on_hover_text` | Scopewright: its bars and panels | T19 |
| T25 | Expected, compared and linked items | `eventfull_view`: `overlay`, `lineage.rs`; `eventfull_timeline`: `widget/expected.rs`; Scopewright: which items are linked | T6 |

- Order: N1 to N11, then T1 to T5, then the rest as their needs allow.
- A step in a library also updates the dependency in the repos that use it next.
- T1, T6, T20 and N4 change public types, so consumers must be updated with them.
- Arrows between events are not drawn in the lanes. T25 has their card; the arrows need a feature of their own.

## Sources of today's pictures

The crops in `today/` come from the committed UI test snapshots of both repos. No app was run. No committed snapshot of
Scopewright shows an open card, so its cards are described from the code. Lane bodies, values and names in the mockups
are made up.
