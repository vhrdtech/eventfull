//! The ladder's rungs: from the wall scale alone to drifting clocks, each a caption and the rulers it stacks, each
//! ruler with its own view.

use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockMap, ClockOrigin, FloatSecs, MapSegment, Rate, Ratio64, Tick, TickSpan, Ticks};
use eventfull_view::{IdleMode, Selection, Spans, ViewState, Window};
use exact_units::{Magnitude, Secs};

use super::BASE;

/// How long the synthetic data runs.
const DATA: Secs<i64> = Secs::new(60);
/// Bursts of data repeat this often, each half as long, except in the idle stretch.
const BURST: Ticks = Ticks(2_000_000_000);
/// The long idle stretch: from 10 s to 44.7 s.
pub const IDLE: (Ticks, Ticks) = (Ticks(10_000_000_000), Ticks(44_700_000_000));
/// The cursor rungs 3 on start with: 5.4528374 s past [BASE].
const CURSOR: Ticks = Ticks(5_452_837_400);
/// The UTC of the session clock's tick 0, 2026-11-18 23:57:00, in ns since the Unix epoch.
const SESSION_ZERO: i64 = BASE + 42_826_000_000_000;
/// The selection rungs 4 on start with: 3.25 s to 3.5 s.
const SELECTION: (Ticks, Ticks) = (Ticks(3_250_000_000), Ticks(3_500_000_000));

/// What a ruler of the ladder shows besides its scales.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// The host ruler, built up: 1 the wall scale alone, 2 the offsets, 3 a cursor, 4 a selection, 5 markers and data.
    Host(u8),
    /// The host ruler in the `n`th style other than the page's.
    Other(usize),
    /// The host ruler and dev0's comb through its map.
    Mapped,
    /// The host ruler and rf0's own comb, on its own time.
    Own,
    /// The host ruler over data with a long idle stretch, shown so.
    Idle(IdleMode),
    /// A ruler on a clock of its own.
    Extreme,
    /// The host ruler, the map strip and dev1's comb through its drifting map.
    Drift,
}

impl Kind {
    /// It shows the cursor.
    pub fn cursor(self) -> bool {
        !matches!(self, Self::Host(1 | 2) | Self::Extreme)
    }

    /// It shows the selection.
    pub fn selection(self) -> bool {
        !matches!(self, Self::Host(1..=3) | Self::Extreme)
    }

    /// It shows markers and data on the spine.
    pub fn markers(self) -> bool {
        !matches!(self, Self::Host(1..=4) | Self::Extreme | Self::Drift)
    }
}

/// One ruler of the ladder.
pub struct Row {
    /// Its view: window, cursor, selection.
    pub view: ViewState,
    /// rf0's view, for [Kind::Own]: it pans and zooms with the row.
    pub own: Option<ViewState>,
    /// What it shows.
    pub kind: Kind,
    /// The name in its head cell.
    pub name: &'static str,
    /// The tick its readout counts from.
    pub base: Tick,
    /// What a drag that started on it does.
    pub drag: Option<super::Drag>,
}

/// One rung: a caption and its rulers.
pub struct Rung {
    /// Its number on the ladder, 1 to 12.
    pub number: u8,
    /// One line: what this rung adds.
    pub caption: String,
    /// Its rulers, stacked (side by side in vertical).
    pub rows: Vec<Row>,
}

/// The clocks, maps and data every rung reads.
pub struct World {
    /// The host clock: 1 GHz, UTC.
    pub host: Clock,
    /// dev0: 1 GHz since boot, mapped to the host with a 1.8 ms jump.
    pub device: Clock,
    /// From dev0 to the host.
    pub map: ClockMap,
    /// rf0: 1 GHz from its capture's start, without a map.
    pub rf: Clock,
    /// Where some track has data.
    pub data: Spans,
    /// The gaps between data.
    pub idle: Spans,
    /// Two numbered markers.
    pub markers: [(Tick, u32); 2],
}

fn clock(key: u64, origin: ClockOrigin, rate: Magnitude, name: &str) -> Clock {
    Clock::with_tick_resolution(ClockKey(key), origin, Rate::new(rate), name.to_owned()).expect("a positive rate is valid")
}

/// Bursts of data every [BURST] over [DATA], none in [IDLE]; the idle stretches are the gaps.
pub fn synthetic() -> (Spans, Spans) {
    let mut data = Vec::new();
    let mut t = 0;
    while t < DATA.get() * 1_000_000_000 {
        if t + BURST.0 / 2 <= IDLE.0.0 || t >= IDLE.1.0 {
            data.extend(TickSpan::new(Tick(BASE + t), Tick(BASE + t + BURST.0 / 2)));
        }
        t += if t < IDLE.0.0 && t + BURST.0 >= IDLE.0.0 {
            IDLE.1.0 - t
        } else {
            BURST.0
        };
    }
    let idle = data
        .windows(2)
        .filter_map(|w| match w {
            [a, b] => TickSpan::new(a.end(), b.start()),
            _ => None,
        })
        .collect();
    (Spans::new(data), idle)
}

impl World {
    /// The host, dev0 through a map with a jump 50 s on, rf0, and the synthetic data.
    pub fn new() -> Self {
        let host = clock(1, ClockOrigin::UnixEpoch, Magnitude::pow10(9), "host");
        let device = clock(2, ClockOrigin::Boot, Magnitude::pow10(9), "dev0");
        // device 1234 s at host BASE; 50 s on, the device reads 1.8 ms more
        let (d0, cut) = (1_234_000_000_000i64, 1_284_000_000_000i64);
        let s1 = MapSegment::new(Tick(d0), Some(Tick(cut)), Tick(BASE), Ratio64::new(1, 1).expect("1/1 is a ratio"), 0)
            .expect("a segment of 50 s");
        let s2 = MapSegment::offset(Tick(cut + 1_800_000), Tick(BASE + 50_000_000_000));
        let map = ClockMap::new(device.key(), host.key(), vec![s1, s2]).expect("two segments in order");
        let (data, idle) = synthetic();
        Self {
            host,
            device,
            map,
            rf: clock(3, ClockOrigin::MediaStart, Magnitude::pow10(9), "rf0"),
            data,
            idle,
            markers: [(Tick(BASE + 3_000_000_000), 1), (Tick(BASE + 52_250_000_000), 2)],
        }
    }
}

/// A view of `c` from `start` past `at`, `span` long.
fn view(c: &Clock, at: i64, start: FloatSecs, span: FloatSecs) -> ViewState {
    let w = Window::new(AxisAnchor::new(c.key(), Tick(at)), start, span).expect("a positive span is valid");
    ViewState::new(c.clone(), w).expect("the window counts its clock")
}

/// A host ruler of `kind` over the minute of data, with the cursor and selection it shows.
fn host_row(w: &World, kind: Kind, name: &'static str) -> Row {
    let mut v = view(&w.host, BASE, FloatSecs::of(-1.0), FloatSecs::of(62.0));
    if kind.cursor() {
        v.set_cursor(Some(Tick(BASE + CURSOR.0)));
    }
    if kind.selection()
        && let Some(s) = TickSpan::new(Tick(BASE + SELECTION.0.0), Tick(BASE + SELECTION.1.0))
    {
        v.select(Selection::range_only(s));
    }
    if let Kind::Idle(mode) = kind {
        v.set_idle(mode);
    }
    let own = (kind == Kind::Own).then(|| view(&w.rf, 1_234_300_000_000, FloatSecs::of(0.0), FloatSecs::of(62.0)));
    Row { view: v, own, kind, name, base: Tick(BASE), drag: None }
}

/// A ruler of its own clock `c` over `span` from `at`.
fn extreme(c: &Clock, at: i64, span: FloatSecs, name: &'static str) -> Row {
    Row {
        view: view(c, at, FloatSecs::of(0.0), span),
        own: None,
        kind: Kind::Extreme,
        name,
        base: Tick(at),
        drag: None,
    }
}

/// A session clock counting from its start, whose start in UTC is known: six minutes across midnight (TL-260).
fn session() -> Row {
    let c = clock(8, ClockOrigin::Boot, Magnitude::pow10(9), "session");
    let mut r = extreme(&c, 60_000_000_000, FloatSecs::of(360.0), "session · UTC known");
    r.view.set_wall_zero(Some(Tick(SESSION_ZERO)));
    r
}

/// The twelve rungs, simplest first.
pub fn ladder(w: &World) -> Vec<Rung> {
    let one = |number, caption: &str, kind, name| Rung {
        number,
        caption: caption.to_owned(),
        rows: vec![host_row(w, kind, name)],
    };
    let year_s = 365.2425 * 86_400.0;
    vec![
        one(
            1,
            "1 · Wall time alone: one comb, labels past the prefix the head shows once",
            Kind::Host(1),
            "host · wall UTC",
        ),
        one(
            2,
            "2 · Plus the offset scale under the spine, counting from the window start",
            Kind::Host(2),
            "host · wall UTC",
        ),
        one(
            3,
            "3 · Plus a cursor: its flag reads the tick in full, offsets count from it",
            Kind::Host(3),
            "host · wall UTC",
        ),
        one(
            4,
            "4 · Plus a selection: its exact Δ and rate, its edges' offsets",
            Kind::Host(4),
            "host · wall UTC",
        ),
        one(5, "5 · Plus numbered markers and the data on the spine", Kind::Host(5), "host · wall UTC"),
        Rung {
            number: 6,
            caption: "6 · The same in the two other styles".to_owned(),
            rows: vec![
                host_row(w, Kind::Other(0), "host · wall UTC"),
                host_row(w, Kind::Other(1), "host · wall UTC"),
            ],
        },
        one(
            7,
            "7 · A second clock through its map: dev0's comb under the host ruler, its +1.8 ms jump at 50 s",
            Kind::Mapped,
            "host · wall UTC",
        ),
        one(
            8,
            "8 · A clock with its own origin and no map: rf0's own comb on its own time",
            Kind::Own,
            "host · wall UTC",
        ),
        one(
            9,
            "9 · Idle folded: a long gap without data becomes a band with its length",
            Kind::Idle(IdleMode::Folded),
            "host · wall UTC",
        ),
        one(
            10,
            "10 · Idle in true time: the gap keeps its length, a pill offers to skip it",
            Kind::Idle(IdleMode::TrueTime),
            "host · wall UTC",
        ),
        Rung {
            number: 11,
            caption: "11 · Extremes: 20 ns, inside one 1 ms tick, 30 years, 32 768 Hz, 1/3 Hz, a session across midnight".to_owned(),
            rows: vec![
                extreme(&w.host, BASE + CURSOR.0, FloatSecs::of(20e-9), "host · 20 ns"),
                extreme(
                    &clock(4, ClockOrigin::UnixEpoch, Magnitude::pow10(3), "ms"),
                    1_795_003_394_123,
                    FloatSecs::of(0.4e-3),
                    "1 kHz · in one tick",
                ),
                extreme(&w.host, BASE - (15.0 * year_s * 1e9) as i64, FloatSecs::of(30.0 * year_s), "host · 30 years"),
                extreme(
                    &clock(5, ClockOrigin::Boot, Magnitude::ratio(32_768, 1), "rtc"),
                    32_768 * 100,
                    FloatSecs::of(5e-3),
                    "rtc · 32 768 Hz",
                ),
                extreme(
                    &clock(7, ClockOrigin::Boot, Magnitude::ratio(1, 3), "slow"),
                    400,
                    FloatSecs::of(120.0),
                    "slow · 1/3 Hz",
                ),
                session(),
            ],
        },
        one(
            12,
            "12 · Drifting clocks: dev1 through a map whose rate wanders; the strip shows the rate in ppm",
            Kind::Drift,
            "host · wall UTC",
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_data_leaves_one_long_idle_stretch() {
        let (data, idle) = synthetic();
        assert!(data.as_slice().windows(2).all(|w| matches!(w, [a, b] if a.end() < b.start())), "sorted and apart");
        assert_eq!(idle.len(), data.len() - 1);
        let longest = idle.as_slice().iter().map(|s| s.end().0 - s.start().0).max();
        assert_eq!(longest, Some(IDLE.1.0 - IDLE.0.0 + BURST.0 / 2));
    }

    #[test]
    fn twelve_rungs_numbered_in_order() {
        let rungs = ladder(&World::new());
        let numbers: Vec<String> = rungs.iter().map(|r| r.caption.split(" · ").next().unwrap_or_default().to_owned()).collect();
        assert_eq!(numbers, (1..=12).map(|n| n.to_string()).collect::<Vec<_>>());
        assert!(rungs.iter().zip(1..).all(|(r, n)| r.number == n), "numbers match the captions");
        assert!(rungs.iter().all(|r| !r.rows.is_empty()));
    }
}
