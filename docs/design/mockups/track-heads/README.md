# Track heads

Mockups for one design of every track head, in eventfull and Scopewright. They are drawings: no app code changes.
Design A was picked from three. The pages link to each other at the top, with a dark/light switch. `png/` holds them as pictures.

| Page | Shows |
|---|---|
| `a.html` | the picked design: the light, the fold setting, every kind, state, group, width, and time running down |
| `strip.html` | the narrow strip of heads, in two widths, beside the full heads |
| `controls.html` | the channel switch and the range control: every state, what a click opens |
| `today.html` | today's heads and what is off in each |
| `sessions.html`, `b.html`, `c.html` | round 1: the three designs, B and C as they were |

## The design

- Kind, name, light and scale each keep a fixed column. A state, a project band or a scale never moves a name.
- The scale's column is 46 px at the right edge. Bit names and row keys move into it, out of the data.
- The channel switch shows a cell per channel when they are few, in the channel's colour, else `‹ 3/16 ›`. A lane of one channel has none.
- The range control has off, min and max, round values, a separate `±` for a symmetric scale, and log. A choice that cannot apply is grey with its reason.
- The level range of a heat map becomes a control with a colour legend. It replaces the loose text in the corner.
- The gear and `i` show with the pointer on the head, always in the same spot left of the light. The kind's icon turns into the fold arrow.
- Lanes fold to one line by a setting, on by default, with the height as a setting, 22 px. A folded group shows its lanes' most pressing state.
- Button groups are drawn plain. Their look belongs to the segmented control's own design.

## The light

It is vhrd_egui's `StatusLight` (`ve_dash`): a dot with two glow rings, in that widget's status colours.

| State | Light |
|---|---|
| live | good, green |
| computing | info, blue |
| stale, unsaved | warn, amber; unsaved also has a hatched edge |
| failed, missing source | crit, red |
| no data yet | off, no glow |
| done, recorded | none |

An open or one-line head writes the state in words, except live, whose word is in the tooltip. A strip has the word in the tooltip and on the full head.

## The strip

| | Names | Icons |
|---|---|---|
| Width | 96 px | 44 px, the shell's left rail |
| Shows | kind, name, light | kind, light |
| Good at | many lanes of one kind | the most room for data |
| Weak at | names over 9 letters are cut | two lanes of one kind differ only by colour |

- With the pointer on a strip, the full head opens over the lane.
- The switch beside the ruler steps between full heads and the strip. Dragging the column's edge below 128 px does the same.
- With time running down the strip is 22 px high, in place of 74.
- The names strip is recommended: Scopewright shows eight CAN lanes that would be eight equal icons.

## Questions

- Q248: Which strip: names, icons, or both as two steps of the switch?
- Q249: Is green right for live? Today it is red, the same red as failed.

## Sources of today's pictures

The crops in `today/` come from the UI tests' committed snapshots. The eventfull tests passed at 0.127.0, so its crops match that version.
Scopewright was not run: the build PC has no display. Its crops are its committed snapshots at 0.32.0.
Lane bodies, values and names in the mockups are made up.
