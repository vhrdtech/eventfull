# Tooltips

Mockups for one design of every tooltip over the lanes, heads and ruler, in eventfull and Scopewright. They are drawings:
no app code changes. Start at `index.html`: it has the pictures and the questions Q261 to Q265. The pages link to each
other at the top, with a dark/light switch. `png/` holds them as pictures, `NAME.png` dark and `NAME-light.png` light.

| Page | Shows |
|---|---|
| `index.html` | the design in two pictures, then five questions with their variants |
| `buses.html` | digital lines, bus of lines, UART, I2C, SPI, CAN, packets, commands, logs, states, a pinned card |
| `signals.html` | series in every form, heat maps, histogram, bursts, rate, video |
| `notes.html` | blocks, imported files, comments, markers, agents' items, job results, expected, compared and linked items |
| `empty.html` | no data under the pointer, twelve reasons |
| `dense.html` | dense groups, overlapping and nested items, arrows, the pinned list |
| `heads.html` | every part of a head, the strip, folded lanes and groups, buttons that are off |
| `ruler.html` | the pointer's time, cursor, playhead, marker, selection, project's end, transport, bottom bar |
| `rules.html` | placement, timing, live data, width, dark beside light |
| `today.html` | today's cards, and every place with or without one |

The rules below hold for the recommended answers, A to each question.

## Questions

| | Question | A, recommended | B | C |
|---|---|---|---|---|
| Q261 | How does one see all the fields? | a key pins the card with them | a longer rest | all at once, as today |
| Q262 | Where does the card lie? | under its lane, beside the pointer's column | beside the pointer, as today | in a fixed corner |
| Q263 | How are several lanes read at one time? | a value on each lane, after a key | one card with a row per lane | in the heads, in place of the scale |
| Q264 | How is time written in the quick card? | two lines | a named row each | only the distance |
| Q265 | What does a dense group show? | counts by kind, and the nearest | a list of the nearest, as today | a lens |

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

## Numbers and time

| What | Rule |
|---|---|
| Number | monospace, as many digits as the lane shows, thin space between thousands, a real minus sign |
| Several numbers | aligned on the decimal mark, units in a column of their own |
| Point in time | in the ruler's form, with as many digits as the zoom can tell apart; the item's own start in full |
| Distance | always with its sign, the unit scaled, then what it is measured from |
| Zoomed-out point | says how much time and how many samples it covers; least, mean and most, never one value |
| Second clock | its time on a line of its own, with the clock's name |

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
| `V` | shows the value on every lane at the pointer's time, until pressed again |

Neither `P` nor `V` has a use in either app.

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

Each step can land alone. A step that depends on an answer names the question.

| | Step | eventfull | vhrd_egui | Scopewright |
|---|---|---|---|---|
| 1 | Card's order as data: title, key value, time, distance, up to three fields, foot | `eventfull_view`: `decode` (`Tooltip`), `card.rs` | | |
| 2 | One writer for time, distance and aligned numbers (Q264) | `eventfull_view`: `time_text.rs`, `digits.rs`, `card.rs` | | |
| 3 | The painter draws that order, in both themes | `eventfull_timeline`: `card.rs`; a gallery page of every card | | |
| 4 | Placement as a pure function with tests (Q262) | `eventfull_view`: new `card_place.rs`; `eventfull_timeline`: `widget/hover.rs` | | |
| 5 | Timing: closing, staying still, four updates a second | `widget/hover.rs`, `theme` | | |
| 6 | Event items: distance to the last of the kind, main fields before the rest | `eventfull_view`: `decode`, `events` | | `sw_describe`: a mark for main fields; `described.rs` |
| 7 | Describers without repeats; one for SPI | | | `describe.rs` of UART, I2C, CAN, commands, session, jobs; a new one for SPI |
| 8 | Series, digital, heat map and histogram cards | `eventfull_view`: `series`, `heatmap`, `histogram`; `widget/reads.rs` | | |
| 9 | A card for every empty stretch | `eventfull_view`: `holes.rs`, `unrecorded.rs`, `status.rs`, `tape.rs` | | reasons of its jobs and sources |
| 10 | Dense groups by kind (Q265) | `eventfull_view`: `events`; `widget/list.rs` | | |
| 11 | Pointer's time on the ruler | `eventfull_view`: `ruler`; `eventfull_timeline`: `ruler.rs` | | |
| 12 | Pinned cards and `P` (Q261) | `eventfull_view`: `command.rs`; `eventfull_timeline`: new `widget/pinned.rs` | | `P` in its key list |
| 13 | Values on every lane and `V` (Q263) | `command.rs`; `eventfull_timeline`: new `widget/values.rs` | | `V` in its key list |
| 14 | One tip for buttons: name, key, text, reason for off | | `ve_theme`: a shared tip that takes these four, used by `props.rs` | |
| 15 | Heads, strip and folded groups use the card | `widget/head.rs`, `head_facts.rs`, `status.rs`, `fold.rs`, `strip.rs`, `overview.rs` | | facts as name and value pairs |
| 16 | Cursor, playhead, markers, selection, project's ends | `eventfull_timeline`: `ruler.rs`, `tape.rs` | | |
| 17 | Transport, bottom bar and panels use the shared tip | `widget/transport.rs`, `bar.rs` | | its bars and panels, in place of `on_hover_text` |
| 18 | Expected, compared and linked items | `eventfull_view`: `overlay`, `lineage.rs`; `widget/expected.rs` | | which items are linked |

- Steps 1 to 5 come first, in this order. Steps 6 to 11 need 1 to 5 and not each other.
- Step 12 needs 6, step 13 needs 8, steps 15 to 17 need 14.
- Arrows between events are not drawn in the lanes. Step 18 has their card; the arrows need a feature of their own.
- Steps 1, 6 and 15 change public types, so consumers must be updated with them.

## Sources of today's pictures

The crops in `today/` come from the committed UI test snapshots of both repos. No app was run. No committed snapshot of
Scopewright shows an open card, so its cards are described from the code. Lane bodies, values and names in the mockups
are made up.
