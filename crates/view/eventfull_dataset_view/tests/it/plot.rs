//! Plots of the sweep and of results per board.

use eventfull_dataset::{Cell, Column, Columns, MemoryTable, Role, RowIndex, TableSource};
use eventfull_dataset_view::{Across, Area, CurveSpec, Drawn, Place, Plot, PlotData, PlotSpec, Scale, Side, Size, Table, ViewError};

const SIZE: Size = Size { width: 400.0, height: 200.0 };

fn laid(table: &MemoryTable, spec: &PlotSpec) -> Plot {
    let tables = [Table { name: "own", source: table }];
    let data = PlotData::read(&tables, spec, 400).expect("a plot's data");
    Plot::layout(&data, spec, SIZE).expect("a plot")
}

/// Results per board, the third without a ripple.
fn boards() -> MemoryTable {
    let columns = vec![
        Column::label("board"),
        Column::number("ripple", "mV"),
        Column::number("ripple error", "V").role(Role::ErrorOf("ripple".into())),
    ];
    let mut table = MemoryTable::growing(Columns::new(columns).expect("three columns")).expect("an empty table");
    for (board, ripple) in [
        ("B1", Cell::Number(11.0)),
        ("B2", Cell::Number(19.0)),
        ("B3", Cell::Missing),
        ("B4", Cell::Number(12.0)),
    ] {
        table.push(&[Cell::Text(board), ripple, Cell::Number(0.002)]).expect("a row");
    }
    table
}

#[test]
fn a_new_table_plots_gain_and_phase_over_frequency() {
    let table = MemoryTable::sweep();
    let mut spec = PlotSpec::first(table.columns()).expect("a first plot");
    assert_eq!(spec.across, Across::Column("frequency".into()));
    assert_eq!(
        spec.curves.iter().map(|c| (c.column.as_str(), c.side)).collect::<Vec<_>>(),
        [("gain", Side::Left), ("phase", Side::Right)]
    );
    spec.bottom.scale = Scale::Log;
    let plot = laid(&table, &spec);
    assert_eq!(plot.bottom.ticks.iter().map(|t| t.text.as_str()).collect::<Vec<_>>().len(), 5);
    // the missing row breaks each line in two
    assert_eq!(plot.curves.iter().map(|c| c.strokes.len()).collect::<Vec<_>>(), [2, 2]);
    let points = || plot.curves.iter().flat_map(|c| c.strokes.iter().flatten());
    assert!(points().all(|p| (0.0..=400.0).contains(&p.at.x) && (0.0..=200.0).contains(&p.at.y)));
    // a logarithmic sweep is even on a log axis
    let first = plot.curves[0].strokes[0][0].at.x;
    let step = plot.curves[0].strokes[0][1].at.x - first;
    assert!((plot.curves[0].strokes[1][0].at.x - first - 41.0 * step).abs() < 1e-6);
}

#[test]
fn a_point_names_its_row_and_a_box_its_rows() {
    let table = MemoryTable::sweep();
    let spec = PlotSpec::first(table.columns()).expect("a first plot");
    let tables = [Table { name: "own", source: &table }];
    let data = PlotData::read(&tables, &spec, 20).expect("few points");
    let plot = Plot::layout(&data, &spec, SIZE).expect("a plot");
    let last = *plot.curves[0].strokes.last().and_then(|s| s.last()).expect("a last point");
    let near = plot.row_at(Place { x: last.at.x + 2.0, y: last.at.y }, 5.0).expect("the point beside it");
    assert_eq!((near.table, near.curve, near.point.row), (0, 0, RowIndex::new(400)));
    assert_eq!(plot.row_at(Place { x: -100.0, y: -100.0 }, 5.0), None);
    // everything but the row of two missing cells, also what 20 buckets left out
    let all = Area { from: Place { x: 400.0, y: 200.0 }, to: Place { x: 0.0, y: 0.0 } };
    let rows = plot.rows_in(&tables, &spec, all).expect("the rows in the plot");
    assert_eq!((rows[0].count().get(), rows[0].contains(RowIndex::new(40))), (400, false));
}

#[test]
fn rows_lie_across_by_their_labels_with_error_bars() {
    let table = boards();
    let spec = PlotSpec::first(table.columns()).expect("a first plot");
    assert_eq!((&spec.across, spec.curves[0].drawn), (&Across::Rows, Drawn::Bars));
    let plot = laid(&table, &spec);
    assert_eq!(plot.bottom.ticks.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(), ["B1", "B2", "B3", "B4"]);
    assert_eq!((plot.left.title.as_str(), plot.left.missing.get()), ("ripple (mV)", 1));
    let point = plot.curves[0].strokes[0][1];
    let (top, foot) = point.error.expect("an error bar");
    // the error is stored in V, the axis is in mV
    let worth = plot.left.values.value(SIZE.height - top) - plot.left.values.value(SIZE.height - foot);
    assert!((worth - 4.0).abs() < 1e-9, "{worth} mV");
}

#[test]
fn a_log_axis_says_what_it_has_no_place_for() {
    let table = MemoryTable::sweep();
    let mut spec = PlotSpec::first(table.columns()).expect("a first plot");
    spec.right.scale = Scale::Log;
    let plot = laid(&table, &spec);
    let right = plot.right.as_ref().expect("a second axis");
    assert_eq!(right.left_out().as_deref(), Some("400 values at or below 0 have no place on a log axis"));
    assert_eq!(plot.left.left_out(), None);
    assert_eq!(plot.curves[1].strokes, Vec::<Vec<_>>::new());
}

#[test]
fn a_menu_learns_why_a_column_does_not_fit() {
    let table = MemoryTable::load_sweep(25.0);
    let columns = table.columns();
    let spec = PlotSpec::first(columns).expect("a first plot");
    let why = |name, side| spec.takes(columns, name, side).map_err(|e| e.to_string());
    assert_eq!(why("output voltage", Side::Left), Ok(()));
    assert_eq!(why("loss", Side::Left), Err("\"loss\" is in W and does not go with V".into()));
    assert_eq!(why("nothing", Side::Left), Err("no column \"nothing\"".into()));
    let mut wrong = spec.clone();
    wrong.curves.push(CurveSpec { column: "loss".into(), side: Side::Left, drawn: Drawn::Line });
    assert!(matches!(wrong.check(columns), Err(ViewError::Units { .. })));
    let only = Columns::new(vec![Column::label("register")]).expect("a column");
    assert_eq!(PlotSpec::first(&only), Err(ViewError::Nothing));
}

#[test]
fn a_family_shares_the_axes() {
    let (cold, hot) = (MemoryTable::load_sweep(-20.0), MemoryTable::load_sweep(85.0));
    let mut spec = PlotSpec::first(cold.columns()).expect("a first plot");
    spec.curves = vec![CurveSpec { column: "loss".into(), side: Side::Left, drawn: Drawn::Line }];
    let tables = [Table { name: "-20 °C", source: &cold }, Table { name: "85 °C", source: &hot }];
    let data = PlotData::read(&tables, &spec, 400).expect("two tables");
    let plot = Plot::layout(&data, &spec, SIZE).expect("a plot");
    assert_eq!(plot.curves.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["-20 °C", "85 °C"]);
    // more loss is higher up, and both are inside
    let end = |curve: usize| plot.curves[curve].strokes[0][23].at.y;
    assert!(end(1) < end(0) && end(1) > 0.0);
}
