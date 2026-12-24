//! The ruler's pages: one per rung of the ladder, rung 11 one per extreme, each with its story.

use super::RulerPage;
use crate::{PageEntry, Story};

/// The group and element every ruler page is listed under.
const GROUP: &str = "Elements";
const ELEMENT: &str = "Ruler";

inventory::submit! {
    PageEntry {
        name: "Wall time alone",
        group: GROUP,
        element: ELEMENT,
        order: 100,
        story: Story {
            problem: "A recording starts at 12:03:14 on 18 Nov 2026 and runs for a minute. Printing the full date and time \
                      at every tick fills the ruler with repeated text, and the part that changes, the seconds, is hard \
                      to find.",
            setup: "One host ruler over the minute, showing only the wall-clock scale: one comb of ticks with labels, in \
                    UTC.",
            try_it: "Hold Ctrl and use the wheel over the ruler to zoom from the minute down to milliseconds, then drag \
                     to pan. Watch the head cell on the left: it shows the shared date and time once, and the labels \
                     keep only what changes.",
            solution: "The ruler picks a tick level from the zoom, a ladder from years to nanoseconds. It splits each label \
                       into a prefix that every visible tick shares and a varying rest. The head shows the prefix once, \
                       so each label stays short at any zoom.",
        },
        make: || Box::new(RulerPage::new(1, None)),
    }
}

inventory::submit! {
    PageEntry {
        name: "Offsets from the window start",
        group: GROUP,
        element: ELEMENT,
        order: 101,
        story: Story {
            problem: "Wall time says when something happened, but debugging usually asks how long after something else. \
                      Subtracting 12:03:31.204 from 12:03:31.981 in your head is slow and easy to get wrong.",
            setup: "The same host ruler with its second scale: offsets under the spine, counting from the window's start.",
            try_it: "Drag to pan: the offsets keep counting from the left edge, while the wall labels move with the data. \
                     Set Offsets from to window start or to cursor, else start: with no cursor on this ruler, both \
                     count from the start.",
            solution: "The ruler draws two scales on one axis: wall time above the spine and relative time below it. Both \
                       are computed from exact ticks, so an offset reads to the nanosecond without float drift.",
        },
        make: || Box::new(RulerPage::new(2, None)),
    }
}

inventory::submit! {
    PageEntry {
        name: "A cursor",
        group: GROUP,
        element: ELEMENT,
        order: 102,
        story: Story {
            problem: "You want the exact time of one CAN frame to quote it in a bug report, and how far other events are \
                      from it. A tick label only gives the nearest round time.",
            setup: "The host ruler with a cursor at 5.4528374 s into the data.",
            try_it: "Click anywhere on the ruler to move the cursor. Its flag reads the tick in full, and the offset scale \
                     now counts from the cursor, so every label says how far that tick is from it.",
            solution: "The cursor is a tick of the view model, not a screen position. The flag prints it at the clock's \
                       full resolution, and the offset scale takes it as its zero.",
        },
        make: || Box::new(RulerPage::new(3, None)),
    }
}

inventory::submit! {
    PageEntry {
        name: "A selection",
        group: GROUP,
        element: ELEMENT,
        order: 103,
        story: Story {
            problem: "A motor controller sends a burst every few milliseconds, and you need its exact period and rate. \
                      Measuring between two hovered points gives a rounded guess.",
            setup: "The host ruler with a cursor and a 250 ms selection from 3.25 s to 3.5 s.",
            try_it: "Hold Shift and drag along the ruler to select a stretch. The band under it shows its exact length \
                     (Δ 250 ms here), the rate it stands for where there is room, and its edges' offsets from the cursor.",
            solution: "A selection is a span of ticks in the view model. Its length and rate are computed from the ticks, \
                       so a 23.5 ms burst reads exactly 23.5 ms, not 23.499 999.",
        },
        make: || Box::new(RulerPage::new(4, None)),
    }
}

inventory::submit! {
    PageEntry {
        name: "Markers and data",
        group: GROUP,
        element: ELEMENT,
        order: 104,
        story: Story {
            problem: "In a long recording you mark the moment the motor stalled and the moment it recovered, then pan \
                      away. Finding them again, and seeing where any track has data at all, takes scrolling through lanes.",
            setup: "The host ruler with two numbered markers, at 3 s and 52.25 s, and the stretches where some track has \
                    data, drawn on the spine.",
            try_it: "Find marker M2 at 52.25 s; marker 1 sits at 3 s, beside the cursor. The grey stretches on the spine \
                     are where data is: zoom into the gap from 10 s to 45 s with Ctrl and the wheel, and it stays empty.",
            solution: "The ruler takes the markers and the data stretches as input and draws them on its spine. Bookmarks \
                       and coverage are visible on the one strip that is always on screen.",
        },
        make: || Box::new(RulerPage::new(5, None)),
    }
}

inventory::submit! {
    PageEntry {
        name: "Three ruler styles",
        group: GROUP,
        element: ELEMENT,
        order: 105,
        story: Story {
            problem: "A narrow window above a few lanes has no room for a full ruler, while a measurement session wants \
                      every scale it can get. One fixed ruler fits neither case.",
            setup: "The same host ruler in the two styles other than the page's: A Instrument (wall labels, the spine, \
                    the offset comb), B Vernier (a wall comb and an offset comb facing across a hairline) and C Compact \
                    (wall labels over one comb of offsets).",
            try_it: "Change Style on top, or click the style switch in a ruler's head: the two rulers always show the \
                     other two. Set Pan and zoom to each alone and drag one ruler: the other stays.",
            solution: "The three styles share one tick ladder and one label fit and differ only in what they draw. An app \
                       can switch style without the ruler laying out its time differently.",
        },
        make: || Box::new(RulerPage::new(6, None)),
    }
}

inventory::submit! {
    PageEntry {
        name: "A second clock through its map",
        group: GROUP,
        element: ELEMENT,
        order: 106,
        story: Story {
            problem: "A device timestamps its events with its own clock, counting from boot. At 50 s its clock jumps \
                      1.8 ms after a resync. Drawn on the host's time, its events look out of order around the jump, and \
                      nobody can tell what the device itself saw.",
            setup: "The host ruler and, under it, a comb of dev0's own time: dev0 counts from boot, and a clock map \
                    with two segments turns its ticks into host ticks, the second one 1.8 ms later.",
            try_it: "Find the +1.8 ms jump mark at 50 s on dev0's comb: before it dev0 reads 1284 s at that host time, \
                     after it 1.8 ms more. Zoom in around it with Ctrl and the wheel.",
            solution: "A track keeps its own clock, and a clock map converts it to the reference clock exactly, segment \
                       by segment. The ruler draws the second clock's comb through that map, so both times stay readable \
                       on one axis.",
        },
        make: || Box::new(RulerPage::new(7, None)),
    }
}

inventory::submit! {
    PageEntry {
        name: "A clock with its own origin",
        group: GROUP,
        element: ELEMENT,
        order: 107,
        story: Story {
            problem: "An RF capture counts time from its own start and has no map to wall time. Forcing it onto the \
                      host's clock invents an alignment that was never measured.",
            setup: "The host ruler and, under it, rf0's own comb: 1 GHz from the capture's start, with no map, on its \
                    own time.",
            try_it: "Drag to pan and zoom with Ctrl and the wheel: rf0's comb moves with the host ruler, but its labels \
                     count from the capture's start, not from a wall time.",
            solution: "A clock without a map keeps its own origin. The ruler shows its comb beside the host's, both panned \
                       together, and claims no conversion between them.",
        },
        make: || Box::new(RulerPage::new(8, None)),
    }
}

inventory::submit! {
    PageEntry {
        name: "Idle stretch folded",
        group: GROUP,
        element: ELEMENT,
        order: 108,
        story: Story {
            problem: "A logger records bursts every 2 s, then nothing for 35 s while the device sleeps, then bursts \
                      again. At a zoom that shows the whole minute, the empty stretch takes most of the screen and the \
                      bursts become slivers.",
            setup: "The host ruler over that minute of data, with idle stretches folded.",
            try_it: "Look at the gap: it is a 22 pt band with its length written in it, and the bursts around it get the \
                     room. Drag the band into view slowly: the fold closes as it slides in, and nothing moves while the \
                     view is still. The Folds knobs set when and how fast a fold closes; fold boundaries shows its ends.",
            solution: "The time axis knows where no track has data and folds such a stretch into a band of fixed width. \
                       The rest of the axis stays linear, and the band says how much time it hides.",
        },
        make: || Box::new(RulerPage::new(9, None)),
    }
}

inventory::submit! {
    PageEntry {
        name: "Idle stretch in true time",
        group: GROUP,
        element: ELEMENT,
        order: 109,
        story: Story {
            problem: "Sometimes the gap is the point: how long did the device really sleep? A folded gap hides its length \
                      on screen, and the eye reads the axis as linear.",
            setup: "The same minute in true time: the gap keeps its length, and a pill on the ruler offers to skip it.",
            try_it: "Find the pill in the idle stretch. It names the stretch's length; skipping it jumps the view past \
                     the gap without changing the scale.",
            solution: "Idle stretches are a view setting: folded or true time. In true time the axis stays linear, and \
                       the ruler still marks each long gap with a pill.",
        },
        make: || Box::new(RulerPage::new(10, None)),
    }
}

inventory::submit! {
    PageEntry {
        name: "20 ns across",
        group: GROUP,
        element: ELEMENT,
        order: 110,
                story: Story {
            problem: "An FPGA trace has events 4 ns apart, recorded on a 1 GHz host clock in 2026. As f64 seconds since \
                      1970, two instants 1 ns apart differ in the 16th digit, so labels built from them repeat or jump.",
            setup: "One host ruler whose window is 20 ns wide, in the middle of an 18 Nov 2026 wall time.",
            try_it: "Read the head: the full time down to the nanosecond, 12:03:19.452 837 405. The labels count the \
                     nanoseconds after it, and the offsets read +5 ns, +10 ns, +15 ns. Drag to pan by single \
                     nanoseconds.",
            solution: "Ticks are exact integers on the clock, and the ruler lays out from them. It never subtracts large \
                       floats, so nanoseconds stay exact decades after the epoch.",
        },
        make: || Box::new(RulerPage::new(11, Some(0))),
    }
}

inventory::submit! {
    PageEntry {
        name: "Inside one 1 ms tick",
        group: GROUP,
        element: ELEMENT,
        order: 111,
        story: Story {
            problem: "A slow logger stamps events in whole milliseconds. Zoomed in to 0.4 ms, a ruler could invent \
                      sub-millisecond labels that the clock never had.",
            setup: "A ruler on a 1 kHz clock, its window 0.4 ms wide: narrower than one tick of the clock.",
            try_it: "Look at the labels: the ruler shows the one tick that covers the window and no finer ones. Zoom out \
                     with Ctrl and the wheel to see the millisecond ticks appear.",
            solution: "The ruler never labels finer than the clock's own resolution. A clock's rate is part of the \
                       clock, and the tick ladder stops there.",
        },
        make: || Box::new(RulerPage::new(11, Some(1))),
    }
}

inventory::submit! {
    PageEntry {
        name: "30 years across",
        group: GROUP,
        element: ELEMENT,
        order: 112,
                story: Story {
            problem: "A fleet's maintenance log spans decades. At that zoom a ruler with ticks per second or per day \
                      would need millions of marks.",
            setup: "One host ruler whose window spans 30 years, from 1 Jan 2015.",
            try_it: "Read the labels: years along the top, offsets in days below. Zoom in with Ctrl and the wheel: the \
                     ladder steps down to finer ticks as they get room.",
            solution: "The tick ladder runs from years down to nanoseconds, and the ruler picks the level that fits the \
                       zoom. It draws a bounded number of ticks at any span.",
        },
        make: || Box::new(RulerPage::new(11, Some(2))),
    }
}

inventory::submit! {
    PageEntry {
        name: "A 32 768 Hz clock",
        group: GROUP,
        element: ELEMENT,
        order: 113,
                story: Story {
            problem: "A microcontroller's RTC counts at 32 768 Hz, so one tick is 30.517578125 µs. Converting tick \
                      counts to seconds in floating point drifts, and round decimal labels end up between ticks.",
            setup: "A ruler on a 32 768 Hz clock counting from boot, 5 ms wide, 100 s after boot.",
            try_it: "Read the labels: round times every 500 µs after the head's 00:01:40.000 5, placed exactly between \
                     the clock's ticks. Zoom in with Ctrl and the wheel for finer steps.",
            solution: "A clock has an exact rational rate. The ruler converts between its ticks and seconds with exact \
                       arithmetic, so a non-decimal rate still reads in round decimal units.",
        },
        make: || Box::new(RulerPage::new(11, Some(3))),
    }
}

inventory::submit! {
    PageEntry {
        name: "A 1/3 Hz clock",
        group: GROUP,
        element: ELEMENT,
        order: 114,
                story: Story {
            problem: "A slow sensor reports every 3 s and stamps its readings in its own tick count. A rate below 1 Hz \
                      cannot be stored as whole ticks per second.",
            setup: "A ruler on a clock of 1/3 Hz, two minutes wide.",
            try_it: "Read the labels: wall times every 10 s, with offsets +10 s, +20 s below. Zoom in with Ctrl and the \
                     wheel to see how far the ladder goes on such a coarse clock.",
            solution: "A rate below 1 Hz is still an exact rational rate, so the same tick ladder and label fit serve it.",
        },
        make: || Box::new(RulerPage::new(11, Some(4))),
    }
}

inventory::submit! {
    PageEntry {
        name: "A session clock across midnight",
        group: GROUP,
        element: ELEMENT,
        order: 115,
        story: Story {
            problem: "A capture runs on its own session clock, counting from zero at its start, and the host knows that \
                      start in UTC. Labels that count hours since the start hide when it happened and which day it was.",
            setup: "A ruler on a clock counting from its session's start, 23:57:00 UTC on 18 Nov 2026, six minutes wide \
                    from 23:58, across midnight.",
            try_it: "Read the labels: times of day, with the date where the day changes at midnight. Zoom out with Ctrl \
                     and the wheel: days and months read as on a UTC clock, while the offsets still count from the \
                     window start.",
            solution: "The view holds the UTC of its clock's tick 0. The ruler shifts its wall scale by it and reads a \
                       calendar; offsets, folds and the clock's ticks stay as they are.",
        },
        make: || Box::new(RulerPage::new(11, Some(5))),
    }
}

inventory::submit! {
    PageEntry {
        name: "Drifting clocks",
        group: GROUP,
        element: ELEMENT,
        order: 116,
        story: Story {
            problem: "A device's crystal runs a few hundred ppm fast, then slow, as it warms. Over a minute its timestamps \
                      wander milliseconds from the host's, and a constant offset cannot line them up.",
            setup: "The host ruler, a map strip and dev1's comb. dev1 goes through a clock map of many segments whose \
                    rate wanders around 1 and jumps once, at 30 s. The strip plots the rate in ppm, the drift \
                    magnified 10 000 times so it shows.",
            try_it: "Click to put the cursor down: the status reads dev1 minus host there. Shift and drag to select: \
                     the status gives the selection on both clocks. Move the ppm, period and magnification knobs, or \
                     turn the jump off, and watch the comb squeeze and stretch.",
            solution: "A clock map can hold many segments, each with its own exact rate. The ruler draws the second \
                       clock through it, and the view converts any tick or span between the two clocks exactly.",
        },
        make: || Box::new(RulerPage::new(12, None)),
    }
}
