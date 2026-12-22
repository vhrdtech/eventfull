# Lane menu mockups

Three designs of the lane's right-click menu, drawn for ten lane kinds. They hold everything the menu holds today,
Scopewright's entries included. Nothing here is app code.

Open the file `index.html` of this directory in a browser. It shows each design beside today's menu at the same scale. The controls
answer clicks, a hover says why a control is off, and a switch at the top right changes light and dark.

| Design | Height, by lane kind | Clicks for a change | Greyed items |
|---|---|---|---|
| Today ([pictures](today/)) | 940 (CAN) to 1280 (spectrogram) | 1, after a scroll | in place, over half of the menu |
| A · One panel ([picture](a-one-panel.png), [light](a-one-panel-light.png)) | 183 (edit track) to 456; 615 on a bursts lane | 1 | named in one line, the reason on hover |
| B · Short menu, flyouts ([picture](b-flyouts.png)) | 277 to 302 | 1 and a hover | in place |
| C · Tabs ([picture](c-tabs.png)) | 292, the same for every kind | 1 or 2 | in place, a whole tab too |

**A is chosen** (22 Dec 2026). Every setting is in sight and one click away, and the menu fits a laptop's screen.
B is the closest to a normal menu. C never changes its size, but hides three groups out of four. B and C become
widgets of vhrd_egui, for use elsewhere.

| Piece | Task |
|---|---|
| The controls all three share, in vhrd_egui | P2605#22dec-1009 |
| B's flyout menu and C's tabbed panel, in vhrd_egui | P2605#22dec-1009b |
| The lane menu as design A, in eventfull | P2555#22dec-1010 |
| Scopewright's entries in it | P2482#22dec-1010 |

## Groups

| Group | Holds |
|---|---|
| Header | the lane's name, kind and colour; Pinned and Hide as buttons |
| Settings of a computed lane | FFT size, overlap, window, engine, channel; or the bursts' preset, thresholds and times; Compute waiting, Remove |
| Analyse | the analyses and operators as tiles |
| Look | Draw as, row sizes, channels, rows before folding, items drawn at, lane colour; on a heat map its colour map, levels and low end |
| Numbers | value digits, digits counted over, number width, cursor between samples |
| Bottom, one piece with the panel | what the lane's kind can never use, by name; hidden lanes, Reset size, Sync lock |

## Custom widgets

- **Computing pie**: the lane head's mark, kept as it is. The menu repeats it by the lane's name and by the computed settings, with the percentage. A changed setting starts it again.
- **Choices**: the red bar under a choice is the control's own bottom edge, with square corners and no gap.
- **Digits**: a real value of the lane. A click on a digit ends the number there; red marks the last digit on the lane, blue the one more at the cursor.
- **Cursor between samples**: three small pictures of two samples and the cursor.
- **Levels**: a handle on the colour map itself, with stops at 60, 80, 90 and 120 dB.
- **Row sizes**: one bar split between the icon row and the data row, dragged at the split.
- **Colour**: the 15 colours and the picker in one line. A click on the colour the name picks is the reset.
- **FFT size and times**: sliders with a stop for each value of today's submenus. The FFT size also reads in milliseconds.

## Changes from today

- On a heat map, Draw as and Value digits are greyed with the reason. Today both look usable, and Draw as gives an error.
- Analyses that do not fit a lane are greyed with the reason. Today they are left out.
- Reset size and Sync lock are always there, greyed where they do nothing. Today they appear only when they apply.
- In A, an item that the lane's kind can never use shows as a name only. An item that only the lane's state rules out keeps its row.

## Not drawn

- The settings of rate, filter and heat-map results. They follow the spectrogram's pattern: window and step as sliders, fixed text greyed.
- The lists behind "XY with", "Hidden" and "not placed", and the own colour's picker. They open as flyouts, as today.
- A host's other entries. They need a declared group, a picture and a control kind in the lane menu's API, else they go in a plain list under Analyse.

Today's pictures are Scopewright 0.33.0 with eventfull 0.127.0 on its demo project. The demo has no states, spans, video or edit lanes, so those have no picture of today.
