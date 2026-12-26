//! Charts written by hand, as a module sends them. All data is made.

use eventfull_chart_api::{
    AngleUnit, Arrows, AxisOfOwned, AxisOwned, Band, Bars, Boxes, CellsOwned, Circles, ClickOwned, ContoursOwned, CountedOwned, Dash, Data,
    Error, FieldOwned, FieldValuesOwned, Gap, GapWhy, Grow, LayerOwned, MarkOwned, NamesOwned, OnOwned, OverOwned, OverlayOwned, PaneOwned,
    PlaneOwned, PolarOwned, RegionMark, Relation, Role, Rule, Scale, SecondOwned, SeriesOwned, ShadesOwned, Shown, Side, Smith, Symbol,
    TimeOrigin, Track, TriangleOwned, XyOwned, Zero,
};
use eventfull_table_api::{ColumnAt, Region, ValuesOwned};

use crate::sheet::{Sent, Sheet, axis, layer, own, series};

fn number(name: &str, unit: &str, values: Data) -> FieldOwned {
    FieldOwned {
        name: name.to_owned(),
        values: FieldValuesOwned::Number { unit: unit.to_owned(), values },
    }
}

fn named(title: &str, names: &[&str]) -> AxisOwned {
    let names = names.iter().map(|name| (*name).to_owned()).collect();
    AxisOwned { scale: Scale::Names, names, ..axis(title, "") }
}

const fn even(start: f64, step: f64, rows: u32) -> Data {
    Data::Even { start, step, rows }
}

const fn xy(x: AxisOwned, y: AxisOwned) -> PlaneOwned {
    PlaneOwned::Xy(XyOwned { x: own(x), y: own(y), right: None, square: false })
}

const fn pane(plane: PlaneOwned, layers: Vec<LayerOwned>) -> PaneOwned {
    PaneOwned { plane, layers, share: 1.0 }
}

/// A number from -1 to 1 for each `i`, all over the range.
fn noise(i: u32) -> f64 {
    2.0 * f64::from(i.wrapping_mul(2_654_435_769) >> 8) / f64::from(1u32 << 24) - 1.0
}

/// The reflection of an antenna over frequency, with circles of equal noise figure and one of SWR 2.
pub fn smith() -> Sent {
    const ROWS: u32 = 201;
    let mut sheet = Sheet::default();
    let hertz = |row: u32| 0.8e9 + 2e6 * f64::from(row);
    // a series circuit of 42 Ω, 9 nH and 2.8 pF, normed to 50 Ω
    let reflection = |row: u32| {
        let turn = 2.0 * core::f64::consts::PI * hertz(row);
        let (r, x) = (42.0 / 50.0, (turn * 9e-9 - 1.0 / (turn * 2.8e-12)) / 50.0);
        let low = (r + 1.0) * (r + 1.0) + x * x;
        [(r * r - 1.0 + x * x) / low, 2.0 * x / low]
    };
    let x = sheet.numbers((0..ROWS).map(|row| reflection(row)[0]));
    let y = sheet.numbers((0..ROWS).map(|row| reflection(row)[1]));
    let mut trace = layer("S11", MarkOwned::Line(series(x, y)), Role::Series(0));
    trace.card = vec![number("Frequency", "Hz", even(0.8e9, 2e6, ROWS))];

    let swr = Circles {
        x: even(0.0, 0.0, 1),
        y: even(0.0, 0.0, 1),
        radius: even(1.0 / 3.0, 0.0, 1),
    };
    let mut swr = layer("SWR 2", MarkOwned::Circles(swr), Role::Outline);
    swr.look.dash = Dash::Dashed;

    let figure = Circles {
        x: even(0.31, -0.03, 4),
        y: even(0.35, -0.04, 4),
        radius: sheet.numbers([0.06, 0.17, 0.27, 0.36]),
    };
    let mut figure = layer("noise figure", MarkOwned::Circles(figure), Role::Series(1));
    figure.card = vec![number("Noise figure", "dB", even(0.9, 0.3, 4))];

    let at = [0, 100, 200];
    let names = NamesOwned {
        x: sheet.numbers(at.map(|row| reflection(row)[0])),
        y: sheet.numbers(at.map(|row| reflection(row)[1])),
        texts: ["800 MHz", "1 GHz", "1.2 GHz"].map(str::to_owned).into(),
    };
    let names = layer("", MarkOwned::Names(names), Role::Outline);
    let plane = PlaneOwned::Smith(Smith { reference: Some(50.0) });
    sheet.chart(vec![pane(plane, vec![swr, figure, trace, names])], &["Series circuit of 42 Ω, 9 nH and 2.8 pF."])
}

/// The frames of a protocol: senders across, time down, an arrow for each frame, a pause folded.
pub fn ladder() -> Sent {
    const FRAMES: u32 = 24;
    let mut sheet = Sheet::default();
    let at = |frame: u32| if frame < 12 { 0.0 } else { 2.5 } + 0.9e-3 * f64::from(frame % 12);
    let takes = |frame: u32| 0.35e-3 + 0.1e-3 * noise(frame);
    let kinds = ["request", "answer", "lost"];
    let kind = |frame: u32| if frame % 12 == 7 { 2 } else { frame % 2 };
    let peer = |frame: u32| f64::from(1 + frame / 2 % 2);
    let arrows = |sheet: &mut Sheet, of: u32| {
        let frames = || (0..FRAMES).filter(|frame| kind(*frame) == of);
        // a lost one ends half way
        let part = if of == 2 { 0.5 } else { 1.0 };
        let ends = |frame: u32| {
            if frame.is_multiple_of(2) {
                [0.0, peer(frame)]
            } else {
                [peer(frame), 0.0]
            }
        };
        let mark = Arrows {
            from_x: sheet.numbers(frames().map(|frame| ends(frame)[0])),
            from_y: sheet.numbers(frames().map(at)),
            to_x: sheet.numbers(frames().map(|frame| ends(frame)[0] + part * (ends(frame)[1] - ends(frame)[0]))),
            to_y: sheet.numbers(frames().map(|frame| at(frame) + part * takes(frame))),
        };
        let [asked, answered, lost] = kinds;
        let (role, name) = match of {
            0 => (Role::Series(0), asked),
            1 => (Role::Series(1), answered),
            _ => (Role::Fault, lost),
        };
        let mut layer = layer(name, MarkOwned::Arrows(mark), role);
        // a request and its answer are the same exchange
        layer.ids = Some(sheet.whole(frames().map(|frame| frame / 2)));
        let kind = FieldValuesOwned::Text {
            texts: kinds.map(str::to_owned).into(),
            which: even(of.into(), 0.0, frames().count() as u32),
        };
        let took = sheet.numbers(frames().map(takes));
        layer.card = vec![
            FieldOwned { name: "Frame".to_owned(), values: kind },
            number("On the way", "s", took),
        ];
        layer.click = Some(ClickOwned::Select { table: 0, rows: sheet.whole(frames()) });
        layer
    };
    let layers = [0, 1, 2].map(|of| arrows(&mut sheet, of));
    let time = AxisOwned {
        scale: Scale::Time(TimeOrigin::Start),
        reversed: true,
        folds: vec![Region { from: 0.012, to: 2.499 }],
        ..axis("Time", "s")
    };
    sheet.chart(vec![pane(xy(named("", &["host", "left arm", "right arm"]), time), layers.into())], &[])
}

/// 96 cells of a battery pack from above, in millimetres, each in the colour of its temperature. A click shows its lane.
pub fn pack() -> Sent {
    const ACROSS: u32 = 12;
    const CELLS: u32 = 96;
    let mut sheet = Sheet::default();
    let place = |cell: u32| {
        let (column, row) = (f64::from(cell % ACROSS), cell / ACROSS);
        [column * 22.0 + 11.0 * f64::from(row % 2), f64::from(row) * 19.1]
    };
    let x = sheet.numbers((0..CELLS).map(|cell| place(cell)[0]));
    let y = sheet.numbers((0..CELLS).map(|cell| place(cell)[1]));
    // warmest in the middle, one cell apart, one sensor gone
    let celsius = |cell: u32| {
        let [x, y] = place(cell);
        match cell {
            41 => 58.5,
            70 => f64::NAN,
            _ => 41.0 - 0.07 * libm::hypot(x - 126.0, y - 67.0) + noise(cell),
        }
    };
    let degrees = sheet.numbers((0..CELLS).map(celsius));
    let mark = Circles { x, y, radius: even(9.2, 0.0, CELLS) };
    let mut cells = layer("", MarkOwned::Circles(mark), Role::Series(0));
    let heat = AxisOwned {
        range: Shown::Fixed(Region { from: 25.0, to: 60.0 }),
        ..axis("Temperature", "°C")
    };
    cells.shades = Some(ShadesOwned { values: degrees, heat });
    cells.ids = Some(even(0.0, 1.0, CELLS));
    cells.card = vec![number("Cell", "", even(1.0, 1.0, CELLS)), number("Temperature", "°C", degrees)];
    cells.click = Some(ClickOwned::Show { track: Track::Each(even(100.0, 1.0, CELLS)), at: None });
    let plane = PlaneOwned::Xy(XyOwned {
        x: own(axis("x", "mm")),
        y: own(axis("y", "mm")),
        right: None,
        square: true,
    });
    sheet.chart(vec![pane(plane, vec![cells])], &["Cell 71 has no value and is grey."])
}

/// Every kind of mark, plane and scale at least once.
pub fn all_marks() -> Sent {
    const ROWS: u32 = 60;
    let mut sheet = Sheet::default();
    let x = even(0.0, 0.5, ROWS);
    let wave = sheet.numbers((0..ROWS).map(|i| 3.0 + libm::sin(f64::from(i) / 6.0)));
    let low = sheet.numbers((0..ROWS).map(|i| 2.6 + libm::sin(f64::from(i) / 6.0)));
    let high = sheet.numbers((0..ROWS).map(|i| 3.4 + libm::sin(f64::from(i) / 6.0)));
    let gap = Gap { from: 20, to: 24, why: GapWhy::NotTrusted };
    let line = SeriesOwned { gaps: vec![gap], ..series(x, wave) };
    let table = |column| Data::Offered(ColumnAt { table: 1, column });
    let points = SeriesOwned {
        y_error: Some(Error::Same(0.2)),
        x_error: Some(Error::Each(even(0.3, 0.0, 4))),
        ..series(table(0), table(1))
    };
    let mut right = layer("current", MarkOwned::Area(series(x, even(0.0, 0.03, ROWS))), Role::Series(2));
    right.side = Side::Right;
    let mut points = layer("probe", MarkOwned::Points(points), Role::Warning);
    points.look.symbol = Symbol::Diamond;
    points.click = Some(ClickOwned::Copy { field: 0 });
    points.card = vec![number("Voltage", "V", table(1))];
    let region = RegionMark { x: Some(Region { from: 12.0, to: 16.0 }), y: None };
    let mut above = layer("line", MarkOwned::Line(line), Role::Series(0));
    above.lift = 0.5;
    let second = SecondOwned {
        title: "Turns".to_owned(),
        unit: String::new(),
        relation: Relation::Linear { factor: 0.1, plus: 0.0 },
    };
    let across = AxisOwned { second: Some(second), ..axis("Time", "s") };
    let above_plane = PlaneOwned::Xy(XyOwned {
        x: own(across),
        y: own(axis("Voltage", "V")),
        right: Some(axis("Current", "A")),
        square: false,
    });
    let first = vec![
        layer("allowed", MarkOwned::Region(region), Role::Quiet),
        layer("", MarkOwned::Band(Band { x, low, high }), Role::Series(1)),
        right,
        above,
        layer("limit", MarkOwned::Rule(Rule::Y(4.2)), Role::Fault),
        points,
    ];

    let heights = sheet.column(ValuesOwned::U8((0..12).map(|i| 1 + i * 5 % 9).collect()));
    let bars = Bars { edges: even(0.0, 2.5, 13), heights, base: None, grow: Grow::Up };
    let more = Bars { heights: even(1.0, 0.0, 12), base: Some(heights), ..bars };
    let sticks = series(even(1.25, 2.5, 12), even(0.5, 0.1, 12));
    let box_ends = [even(3.0, 6.0, 4), even(11.0, 0.0, 4), even(5.0, 6.0, 4), even(12.0, 0.0, 4)];
    let [from_x, from_y, to_x, to_y] = box_ends;
    let mut boxes = layer("steps", MarkOwned::Boxes(Boxes { from_x, from_y, to_x, to_y }), Role::Busy);
    boxes.click = Some(ClickOwned::Filter { table: 0, column: 0, from: from_x, to: to_x });
    let bars_plane = PlaneOwned::Xy(XyOwned {
        x: AxisOfOwned::Before,
        y: own(axis("Frames", "")),
        right: None,
        square: false,
    });
    let second = vec![
        layer("read", MarkOwned::Bars(bars), Role::Series(0)),
        layer("write", MarkOwned::Bars(more), Role::Series(1)),
        layer("", MarkOwned::Sticks(sticks), Role::Outline),
        boxes,
    ];

    let hill = |i: u32| {
        let (x, y) = (f64::from(i % 10) - 4.5, f64::from(i / 10) - 2.5);
        libm::round(200.0 * libm::exp(-(x * x / 9.0 + y * y / 4.0)))
    };
    let values = sheet.numbers((0..60).map(hill));
    let (x_edges, y_edges) = (even(1.0, 0.1, 11), even(-40.0, 20.0, 7));
    let heat = AxisOwned { scale: Scale::SquareRoot, ..axis("Errors", "") };
    let cells = CellsOwned { x_edges, y_edges, values, heat, written: true };
    let lines = ContoursOwned { x_edges, y_edges, values, levels: vec![50.0, 150.0] };
    let third = vec![
        layer("errors", MarkOwned::Cells(cells), Role::Series(0)),
        layer("", MarkOwned::Contours(lines), Role::Outline),
    ];

    let radius = AxisOwned {
        range: Shown::Fixed(Region { from: -40.0, to: 0.0 }),
        ..axis("Gain", "dBi")
    };
    let polar = PlaneOwned::Polar(PolarOwned { angle: AngleUnit::Degrees, zero: Zero::Up, radius });
    let gain = sheet.numbers((0..73).map(|i| -30.0 * (1.0 - libm::fabs(libm::cos(f64::from(i) * 5.0_f64.to_radians())))));
    let fourth = vec![layer("", MarkOwned::Area(series(even(0.0, 5.0, 73), gain)), Role::Series(0))];

    let corners = TriangleOwned {
        right: "water".to_owned(),
        top: "ethanol".to_owned(),
        left: "glycerol".to_owned(),
        whole: 100.0,
    };
    let clear = series(sheet.numbers([10.0, 40.0, 30.0, 10.0]), sheet.numbers([70.0, 45.0, 20.0, 40.0]));
    let fifth = vec![layer("clear", MarkOwned::Outline(clear), Role::Series(1))];

    let map = xy(axis("Supply", "V"), axis("Temperature", "°C"));
    let panes = vec![
        pane(above_plane, first),
        pane(bars_plane, second),
        pane(map, third),
        pane(polar, fourth),
        pane(PlaneOwned::Triangle(corners), fifth),
    ];
    sheet.chart(panes, &["Every kind of mark once."])
}

/// A chart of the app: a voltage and a current over time, and a Smith chart. [overlay] goes over it.
///
/// # Panics
///
/// Never: its columns are as long as each other.
pub fn under() -> ve_chart::Chart {
    use ve_chart as ve;
    let even = |start, step| ve::Column::Even { start, step, len: 101 };
    let volts = (0..101).map(|i| 3.3 + 0.2 * noise(i)).collect::<ve::Column>();
    let volts = ve::Series::new(even(0.0, 0.1), volts).expect("columns as long as each other");
    let amperes = ve::Series::new(even(0.0, 0.1), even(0.2, 0.004)).expect("columns as long as each other");
    let layers = [
        ve::Layer::new("supply", ve::Mark::Line(volts), ve::Look::series(0)),
        ve::Layer::new("load", ve::Mark::Line(amperes), ve::Look::series(1)).right(),
    ];
    let time = ve::Axis::new("Time", "s").scale(ve::Scale::Time(ve::TimeOrigin::Start));
    let plane = ve::Xy::new(time, ve::Axis::new("Voltage", "V")).right(ve::Axis::new("Current", "A"));
    ve::Chart::new([ve::Pane::new(plane, layers), ve::Pane::new(ve::Smith::in_ohms(50.0), [])])
}

/// Limits and what was found, over the chart [under] it. A click on a place sets the limit of the supply.
pub fn overlay() -> Sent {
    let mut sheet = Sheet::default();
    let dips = Circles {
        x: even(0.0, 0.0, 2),
        y: even(0.0, 0.0, 2),
        radius: even(0.2, 0.3, 2),
    };
    let found = series(sheet.numbers([2.0, 5.5, 8.0]), sheet.numbers([3.2, 3.4, 3.3]));
    let mut found = layer("found", MarkOwned::Points(found), Role::Warning);
    found.look.symbol = Symbol::Ring;
    found.look.size = 9.0;
    let mut limit = layer("limit", MarkOwned::Rule(Rule::Y(0.5)), Role::Fault);
    limit.side = Side::Right;
    limit.click = Some(ClickOwned::Set { property: 0, unit: "A".to_owned(), values: even(0.5, 0.0, 1) });
    let noise = layer("noise figure", MarkOwned::Circles(dips), Role::Series(2));
    let counted = |unit: &str, scale| CountedOwned { unit: unit.to_owned(), scale, names: 0 };
    let volts = OnOwned::Xy {
        x: counted("s", Scale::Time(TimeOrigin::Start)),
        y: counted("V", Scale::Linear),
        right: Some(counted("A", Scale::Linear)),
    };
    let over = vec![
        OverOwned { pane: 0, on: volts, layers: vec![found, limit] },
        OverOwned {
            pane: 1,
            on: OnOwned::Smith { reference: Some(50.0) },
            layers: vec![noise],
        },
    ];
    sheet.overlay(OverlayOwned { over })
}

/// `count` boxes, each with a colour, an id, two lines on its card and a click: as much as a mark can have.
pub fn many_boxes(count: u32) -> Sent {
    let mut sheet = Sheet::default();
    let from = |i: u32| f64::from(i) * 1e-4;
    let mark = Boxes {
        from_x: sheet.numbers((0..count).map(from)),
        from_y: sheet.numbers((0..count).map(|i| f64::from(i % 5) - 0.3)),
        to_x: sheet.numbers((0..count).map(|i| from(i) + 1e-4 * (0.6 + 0.4 * noise(i)))),
        to_y: sheet.numbers((0..count).map(|i| f64::from(i % 5) + 0.3)),
    };
    let load = sheet.numbers((0..count).map(noise));
    let mut boxes = layer("frames", MarkOwned::Boxes(mark), Role::Series(0));
    boxes.shades = Some(ShadesOwned { values: load, heat: axis("Load", "%") });
    boxes.ids = Some(sheet.whole(0..count));
    boxes.card = vec![number("Frame", "", even(0.0, 1.0, count)), number("Load", "%", load)];
    let ticks = sheet.column(ValuesOwned::I64((0..i64::from(count)).map(|i| i * 100_000).collect()));
    boxes.click = Some(ClickOwned::Show { track: Track::Same(3), at: Some(ticks) });
    let time = AxisOwned { scale: Scale::Time(TimeOrigin::Start), ..axis("Time", "s") };
    let names = named("", &["host", "motor", "gripper", "camera", "lidar"]);
    sheet.chart(vec![pane(xy(time, names), vec![boxes])], &[])
}

/// Plain marks, `count` of them, to be measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Many {
    /// Arrows all over the pane.
    Arrows,
    /// Circles all over the pane.
    Circles,
    /// Circles with a colour each.
    Discs,
    /// Texts all over the pane.
    Names,
    /// Points with errors all over the pane.
    Points,
    /// A closed line that crosses itself.
    Outline,
    /// One line whose x rises.
    Line,
    /// Cells of a grid.
    Cells,
    /// 8 lines of equal value over a grid of noise.
    Contours,
}

/// `count` marks of a kind, of made noise.
pub fn many(kind: Many, count: u32) -> Sent {
    let mut sheet = Sheet::default();
    let mut any = |from: u32| sheet.numbers((0..count).map(|i| noise(i.wrapping_add(from))));
    let [a, b] = [any(0), any(7_000_000)];
    let side = f64::from(count).sqrt() as u32;
    let edges = even(0.0, 1.0, side + 1);
    let grid = |values: Data| (edges, edges, values);
    let mark = match kind {
        Many::Arrows => MarkOwned::Arrows(Arrows { from_x: a, from_y: b, to_x: b, to_y: a }),
        Many::Names => MarkOwned::Names(NamesOwned {
            x: a,
            y: b,
            texts: (0..count).map(|i| format!("name {i}")).collect(),
        }),
        Many::Circles | Many::Discs => MarkOwned::Circles(Circles { x: a, y: b, radius: even(0.01, 0.0, count) }),
        Many::Points => MarkOwned::Points(SeriesOwned { y_error: Some(Error::Same(0.01)), ..series(a, b) }),
        Many::Outline => MarkOwned::Outline(series(a, b)),
        Many::Line => MarkOwned::Line(series(even(0.0, 1.0, count), a)),
        Many::Cells => {
            let (x_edges, y_edges, values) = grid(a);
            MarkOwned::Cells(CellsOwned {
                x_edges,
                y_edges,
                values,
                heat: axis("Load", "%"),
                written: false,
            })
        }
        Many::Contours => {
            let (x_edges, y_edges, values) = grid(a);
            let levels = (0..8).map(|i| f64::from(i) * 0.2 - 0.7).collect();
            MarkOwned::Contours(ContoursOwned { x_edges, y_edges, values, levels })
        }
    };
    let mut layer = layer("", mark, Role::Series(0));
    if kind == Many::Discs {
        layer.shades = Some(ShadesOwned { values: a, heat: axis("Load", "%") });
    }
    sheet.chart(vec![pane(xy(axis("x", ""), axis("y", "")), vec![layer])], &[])
}
