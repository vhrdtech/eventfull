# Track heads: three designs

Mockups for one design of every track head, in eventfull and Scopewright. They are drawings: no app code changes.

Open `sessions.html` first: one session in the three designs. The other pages are linked at its top, with a dark/light switch.
`png/` holds the same pages as pictures.

| Page | Shows |
|---|---|
| `today.html` | today's heads and what is off in each |
| `sessions.html` | 13 lanes in A, B and C side by side |
| `controls.html` | the channel switch and the range control: every state, what a click opens |
| `a.html`, `b.html`, `c.html` | one design: every kind, state, group, width, and time running down |

## Shared by all three

- The scale has its own column, 46 px at the right edge, on every lane. Bit names and row keys move into it, out of the data.
- Names line up at each depth. A state, a project band or a scale never moves them.
- The gear and `i` show only with the pointer on the head, always in one place.
- The level range of a heat map becomes a control with a colour legend. It replaces the loose text in the corner.
- Every lane folds to one line of 22 px: name, state, and one value in the scale's column. Today only groups and rows fold.
- A folded group shows the most pressing state of its lanes and their number.
- The channel switch shows a cell per channel when they are few, else `‹ 3/16 ›`. A lane of one channel has none.
- The range control has off, min and max, round values, a separate `±` for a symmetric scale, and log. A choice that cannot apply is grey with its reason.

## The designs

| | A Columns | B Strip | C Words |
|---|---|---|---|
| Kind | line icon in the lane's colour | icon on a coloured tile | a word |
| State | mark in its own column, word below when it needs attention | mark on the tile, word below | bar at the left edge, word below |
| Controls | chips under the name | strip at the lane's foot, all choices visible | dotted words |
| Good at | scanning down any column | changing a setting in one click | long names, calm look |
| Weak at | one more click to change the range | narrow columns: the strip is cut at 170 px | folded: live and failed are the same red bar |

A is recommended. It fixes the alignment faults, still works at 128 px, and its states differ by shape.

## Questions

- Q1: Which design: A, B or C, or a mix?
- Q2: May every lane fold to one line? This is new behaviour.
- Q3: May the gear and `i` hide until the pointer is on the head?
- Q4: Should channel cells keep the channel's colour, as in A, or invert when on, as in B?

## Sources of today's pictures

The crops in `today/` come from the UI tests' committed snapshots. The eventfull tests passed at 0.127.0, so its crops match that version.
Scopewright was not run: the build PC has no display. Its crops are its committed snapshots at 0.32.0.
Lane bodies, values and names in the mockups are made up.
With time running down, a head with controls and a scale is 74 px high; today it is 66 px.
