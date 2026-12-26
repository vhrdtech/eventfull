//! What a drawing costs before it is refused, and the limits themselves.

use eventfull_chart_api::{
    AxisOfOwned, AxisOwned, Boxes, CIRCLES_MAX, COLUMN_BYTES_MAX, CellsOwned, ColumnInfo, DRAWING_BYTES_MAX, Data, Drawing, DrawnOwned,
    MARKS_MAX, MarkOwned, Place, PlaneOwned, SeriesOwned, ShadesOwned, Shown, VALUES_MAX, What, Why,
};
use eventfull_chart_trial::{Change as _, Many, axis, layer, many, many_boxes, offered, pack, series};
use eventfull_table_api::Region;
use eventfull_table_api::Stored;
use eventfull_testalloc::counts;
use shrink_wrap::prelude::*;

use crate::Known;

#[test]
fn the_structure_is_checked_without_memory() {
    let bytes = pack().messages().unwrap().swap_remove(0);
    let offered = offered(false);
    let before = counts();
    Drawing::read(&bytes, &offered).unwrap();
    assert_eq!(counts(), before);
}

#[test]
fn a_column_that_is_only_said_costs_nothing() {
    let mut sent = pack();
    sent.drawing.columns.push(ColumnInfo { stored: Stored::F64, rows: u32::MAX });
    let bytes = sent.drawing.to_ww_bytes_owned().unwrap();
    let offered = offered(false);
    let before = counts();
    let refused = Drawing::read(&bytes, &offered).unwrap_err();
    assert_eq!(counts(), before);
    assert_eq!(refused.at, Place::Column(3));
    assert!(
        matches!(refused.why, Why::TooMany { what: What::ColumnByte, max: COLUMN_BYTES_MAX, .. }),
        "{refused}"
    );
}

#[test]
fn a_column_that_is_never_sent_is_counted_all_the_same() {
    let mut sent = pack();
    let rows = u32::try_from(VALUES_MAX).unwrap() + 1;
    sent.first().ids = Some(Data::Even { start: 0.0, step: 1.0, rows });
    let refused = sent.take(&offered(false), &Known).unwrap_err();
    assert!(matches!(refused.why, Why::TooMany { what: What::Value, .. }), "{refused}");
}

#[test]
fn as_many_marks_as_allowed_are_taken_and_not_one_more() {
    let most = u32::try_from(MARKS_MAX).unwrap();
    many_boxes(most).take(&offered(false), &Known).unwrap();
    let refused = many_boxes(most + 1).take(&offered(false), &Known).unwrap_err();
    assert_eq!(refused.to_string(), "layer 1 of pane 1: 100001 marks, at most 100000 are allowed");
}

#[test]
fn a_drawing_that_is_too_long_is_not_even_read() {
    let refused = Drawing::read(&vec![0; DRAWING_BYTES_MAX + 1], &offered(false)).unwrap_err();
    assert!(matches!(refused.why, Why::TooMany { what: What::DrawingByte, .. }), "{refused}");
}

#[test]
fn numbers_written_into_cells_are_texts() {
    let cells = |side: u32| {
        let mut sent = many(Many::Cells, side * side);
        if let MarkOwned::Cells(cells) = &mut sent.first().mark {
            cells.written = true;
        }
        sent.take(&offered(false), &Known)
    };
    cells(44).unwrap();
    let refused = cells(45).unwrap_err();
    assert!(matches!(refused.why, Why::TooMany { what: What::Text, has: 2_028, .. }), "{refused}");
}

#[test]
fn points_with_colours_are_marks() {
    let mut sent = many(Many::Points, 100_001);
    let rows = |start| Data::Even { start, step: 1.0, rows: 100_001 };
    sent.first().mark = MarkOwned::Points(series(rows(0.0), rows(0.0)));
    sent.take(&offered(false), &Known).unwrap();
    sent.first().shades = Some(ShadesOwned { values: rows(0.0), heat: axis("Heat", "") });
    let refused = sent.take(&offered(false), &Known).unwrap_err();
    assert_eq!(refused.to_string(), "layer 1 of pane 1: 100001 marks, at most 100000 are allowed");
}

#[test]
fn the_limits_hold_together() {
    for (kind, all) in [(Many::Circles, CIRCLES_MAX), (Many::Points, MARKS_MAX)] {
        let sent = many(kind, u32::try_from(all).unwrap());
        sent.take(&offered(false), &Known)
            .unwrap_or_else(|refused| panic!("one kind may take all: {refused}"));
    }
    let mut sent = many(Many::Circles, 3_000);
    let mut layer = layer("", MarkOwned::Boxes(even_boxes(60_000)), eventfull_chart_api::Role::Quiet);
    layer.look.named = false;
    let DrawnOwned::Chart(chart) = &mut sent.drawing.drawn else {
        panic!("a chart")
    };
    chart.panes[0].layers.push(layer);
    let refused = sent.take(&offered(false), &Known).unwrap_err();
    let said = "layer 2 of pane 1: 135 percent of the marks, circles and lines of equal value together, at most 100 are allowed";
    assert_eq!(refused.to_string(), said);
}

const fn even_boxes(rows: u32) -> Boxes {
    let data = Data::Even { start: 0.0, step: 1.0, rows };
    Boxes { from_x: data, from_y: data, to_x: data, to_y: data }
}

#[test]
fn lines_that_go_back_and_forth_are_limited_together() {
    let with = |lines: usize| {
        let mut sent = many(Many::Points, 8_000);
        let back = SeriesOwned { y_error: None, ..series(Data::Sent(0), Data::Sent(1)) };
        let DrawnOwned::Chart(chart) = &mut sent.drawing.drawn else {
            panic!("a chart")
        };
        chart.panes[0].layers = vec![layer("", MarkOwned::Line(back), eventfull_chart_api::Role::Quiet); lines];
        sent.take(&offered(false), &Known).map(|_| ())
    };
    assert_eq!(with(16), Ok(()));
    let refused = with(17).unwrap_err();
    let said = "layer 17 of pane 1: 136000 rows of series in no order along x, at most 131072 are allowed";
    assert_eq!(refused.to_string(), said);
    // one of any length is drawn as a summary
    let mut long = many(Many::Points, 1_000_000);
    long.first().mark = MarkOwned::Line(series(Data::Sent(0), Data::Sent(1)));
    long.take(&offered(false), &Known).unwrap();
}

#[test]
fn the_folds_of_all_axes_count_together() {
    let mut sent = many(Many::Line, 100);
    let DrawnOwned::Chart(chart) = &mut sent.drawing.drawn else {
        panic!("a chart")
    };
    let PlaneOwned::Xy(xy) = &mut chart.panes[0].plane else {
        panic!("two axes")
    };
    let folds = |count: u32| (0..count).map(|at| Region { from: f64::from(at), to: f64::from(at) + 0.5 }).collect();
    let folded = |count| AxisOfOwned::Own(AxisOwned { folds: folds(count), ..axis("", "") });
    (xy.x, xy.y) = (folded(600), folded(401));
    let refused = sent.take(&offered(false), &Known).unwrap_err();
    assert!(matches!(refused.why, Why::TooMany { what: What::Fold, has: 1_001, .. }), "{refused}");
}

/// `count` grids of one cell in the first pane, the last with its colours on `last`.
fn grids(count: usize, last: AxisOwned) -> Result<(), eventfull_chart_api::Refused> {
    let mut sent = many(Many::Cells, 4);
    let shown = AxisOwned {
        range: Shown::Fixed(Region { from: 0.0, to: 9.0 }),
        ..axis("Load", "%")
    };
    let edges = Data::Even { start: 0.0, step: 1.0, rows: 2 };
    let cell = |heat| {
        let values = Data::Even { start: 1.0, step: 0.0, rows: 1 };
        let cells = CellsOwned { x_edges: edges, y_edges: edges, values, heat, written: false };
        layer("", MarkOwned::Cells(cells), eventfull_chart_api::Role::Quiet)
    };
    let DrawnOwned::Chart(chart) = &mut sent.drawing.drawn else {
        panic!("a chart")
    };
    chart.panes[0].layers = vec![cell(shown.clone()); count];
    chart.panes[0].layers.push(cell(if last.title.is_empty() { shown } else { last }));
    sent.take(&offered(false), &Known).map(|_| ())
}

#[test]
fn a_pane_has_one_scale_of_colours_and_a_drawing_a_few_grids() {
    assert_eq!(grids(15, axis("", "")), Ok(()));
    let refused = grids(16, axis("", "")).unwrap_err();
    assert!(matches!(refused.why, Why::TooMany { what: What::Grid, has: 17, .. }), "{refused}");
    let other = AxisOwned {
        range: Shown::Fixed(Region { from: 0.0, to: 8.0 }),
        ..axis("Load", "%")
    };
    assert_eq!(grids(1, other).unwrap_err().why, Why::Unfit(What::Shade));
}
