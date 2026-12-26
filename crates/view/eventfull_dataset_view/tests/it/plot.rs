//! Plots of the sweep and of results per board.

use eventfull_dataset::{Cell, Column, Columns, Conditions, HeldTable, MemoryTable, Role, RowIndex, TableSource, Values};
use eventfull_dataset_view::{
    Across, Area, CurveSpec, Drawn, Place, Plot, PlotData, PlotSpec, Scale, Side, Size, Table, ValueRange, ViewError,
};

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
    let spec = PlotSpec::first(table.columns()).expect("a first plot");
    assert_eq!(spec.across, Across::Column("frequency".into()));
    assert_eq!(
        spec.curves.iter().map(|c| (c.column.as_str(), c.side)).collect::<Vec<_>>(),
        [("gain", Side::Left), ("phase", Side::Right)]
    );
    assert_eq!((spec.bottom.scale, spec.left.scale), (Scale::Log, Scale::Linear), "a frequency lies on a log axis");
    let plot = laid(&table, &spec);
    assert_eq!(
        plot.bottom.ticks.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(),
        ["100 Hz", "1 kHz", "10 kHz", "100 kHz", "1 MHz"]
    );
    assert!(!plot.bottom.fine.is_empty() && !plot.left.fine.is_empty(), "fine lines lie between them");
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

/// A table of `x`, set, and `y`, measured.
fn curve(x: Vec<f64>, y: Vec<f64>) -> MemoryTable {
    let columns = Columns::new(vec![Column::number("x", "A").role(Role::Independent), Column::number("y", "V")]).expect("two columns");
    let cells = vec![Values::Numbers(x), Values::Numbers(y)];
    MemoryTable::new(HeldTable::new(columns, Conditions::default(), cells).expect("a table"))
}

/// Numbers in no order, the same at every run, from 0 up to `below`.
fn scrambled(count: u32, below: u32) -> impl Iterator<Item = f64> {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    (0..count).map(move |_| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        f64::from((state >> 33) as u32 % below)
    })
}

/// The rows of each stroke of the first curve.
fn strokes(plot: &Plot) -> Vec<Vec<u64>> {
    let rows = |stroke: &Vec<eventfull_dataset_view::PlotPoint>| stroke.iter().map(|p| p.row.get()).collect();
    plot.curves[0].strokes.iter().map(rows).collect()
}

fn part(table: &MemoryTable, spec: &PlotSpec, (lo, hi): (f64, f64), width: u32) -> Plot {
    let range = ValueRange { lo, hi };
    let mut spec = spec.clone();
    spec.bottom.range = Some(range);
    let data = PlotData::read_range(&[Table { name: "own", source: table }], &spec, range, width).expect("a part");
    assert_eq!(data.range(), Some(range));
    Plot::layout(&data, &spec, SIZE).expect("a plot")
}

#[test]
fn a_million_points_keep_every_peak_and_gap_at_a_small_width() {
    const ROWS: u32 = 1_000_000;
    const WIDTH: usize = 200;
    let each = ROWS as usize / WIDTH;
    let mut y: Vec<f64> = scrambled(ROWS, 1_000).collect();
    // a peak, a dip or a gap of one row in most columns of points, at another place in each
    for column in 0..WIDTH {
        let row = column * each + (column * 7_919) % each;
        match column % 4 {
            0 => y[row] = 5_000.0 + column as f64,
            1 => y[row] = -5_000.0 - column as f64,
            2 => y[row] = f64::NAN,
            _ => {}
        }
    }
    let table = curve((0..ROWS).map(f64::from).collect(), y.clone());
    let spec = PlotSpec::first(table.columns()).expect("a first plot");
    let data = PlotData::read(&[Table { name: "own", source: &table }], &spec, WIDTH as u32).expect("read");
    let plot = Plot::layout(&data, &spec, Size { width: WIDTH as f64, height: 100.0 }).expect("a plot");
    let points: Vec<_> = plot.curves[0].strokes.iter().flatten().collect();
    assert!(points.len() < WIDTH * 10, "{} points", points.len());
    for (column, numbers) in y.chunks(each).enumerate() {
        let (from, to) = ((column * each) as u64, ((column + 1) * each) as u64);
        let kept = || points.iter().filter(|p| (from..to).contains(&p.row.get())).map(|p| y[p.row.get() as usize]);
        let ends = |of: &mut dyn Iterator<Item = f64>| of.fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
        assert_eq!(ends(&mut kept()), ends(&mut numbers.iter().copied().filter(|v| !v.is_nan())), "column {column}");
    }
    // the line breaks at each gap and nowhere else
    assert_eq!(plot.curves[0].strokes.len(), WIDTH / 4 + 1);
    for (two, gap) in plot.curves[0].strokes.windows(2).zip(y.iter().enumerate().filter(|(_, v)| v.is_nan())) {
        let (before, after) = (two[0].last().expect("a point").row.get(), two[1][0].row.get());
        assert!(before < gap.0 as u64 && (gap.0 as u64) < after, "a gap at {} between {before} and {after}", gap.0);
    }
}

#[test]
fn a_zoom_along_a_sorted_column_reads_its_rows_and_one_beside_each_end() {
    const ROWS: u32 = 100_000;
    let rising: Vec<f64> = (0..ROWS).map(|row| f64::from(row / 2)).collect();
    let falling: Vec<f64> = rising.iter().rev().copied().collect();
    let y: Vec<f64> = scrambled(ROWS, 100).collect();
    for (x, rows) in [(rising, 1_999..2_023), (falling, 97_977..98_001)] {
        let table = curve(x, y.clone());
        let spec = PlotSpec::first(table.columns()).expect("a first plot");
        let tables = [Table { name: "own", source: &table }];
        let whole = PlotData::read(&tables, &spec, 100).expect("the whole");
        let before = table.cells_read().get();
        // x from 1 000 to 1 010, each twice
        let range = ValueRange { lo: 1_000.0, hi: 1_010.0 };
        let zoomed = whole.zoomed(&tables, &spec, range, 400).expect("a part");
        assert!(table.cells_read().get() - before < 100, "{} cells", table.cells_read().get() - before);
        assert_eq!(PlotData::read_range(&tables, &spec, range, 400), Ok(zoomed.clone()));
        let mut spec = spec;
        spec.bottom.range = Some(range);
        let plot = Plot::layout(&zoomed, &spec, SIZE).expect("a plot");
        assert_eq!(strokes(&plot), [rows.collect::<Vec<u64>>()]);
        let line = &plot.curves[0].strokes[0];
        let (first, last) = (line[0].at.x, line[line.len() - 1].at.x);
        assert!(first.min(last) < 0.0 && first.max(last) > SIZE.width, "the line runs from {first} to {last}");
        // the axis upwards stays as it was
        assert_eq!(plot.left, Plot::layout(&whole, &spec, SIZE).expect("a plot").left);
        // between two rows, and beyond the last
        assert_eq!(strokes(&part(&table, &spec, (7.2, 7.4), 400))[0].len(), 2);
        assert_eq!(strokes(&part(&table, &spec, (60_000.0, 70_000.0), 400))[0].len(), 1);
        // a wide part is reduced as the whole is
        assert!(strokes(&part(&table, &spec, (0.5, 49_000.5), 50))[0].len() < 50 * 8);
    }
}

#[test]
fn a_zoom_into_a_loop_shows_both_branches_apart() {
    // up to 100 and down again, the second branch higher
    let x = (0..=100).chain((0..100).rev()).map(f64::from).collect();
    let y = (0..201).map(|row| if row <= 100 { 0.0 } else { 5.0 }).collect();
    let table = curve(x, y);
    let spec = PlotSpec::first(table.columns()).expect("a first plot");
    let plot = part(&table, &spec, (20.0, 22.0), 400);
    assert_eq!(strokes(&plot), [vec![19, 20, 21, 22, 23], vec![177, 178, 179, 180, 181]]);
    // a range between the rows still shows the line that crosses it
    assert_eq!(strokes(&part(&table, &spec, (20.2, 20.4), 400)), [[20, 21], [179, 180]]);
    assert_eq!(strokes(&part(&table, &spec, (99.5, 200.0), 400)), [[99, 100, 101]]);
    assert_eq!(strokes(&part(&table, &spec, (200.0, 201.0), 400)), Vec::<Vec<u64>>::new());
}

/// The rows a range shows, joined where a line between them is seen: what [PlotData] must find, by hand.
fn runs(x: &[f64], (lo, hi): (f64, f64)) -> Vec<Vec<u64>> {
    let inside = |v: f64| lo <= v && v <= hi;
    let joined = |a: f64, b: f64| inside(a) || inside(b) || (a < lo && b > hi) || (a > hi && b < lo);
    let mut runs: Vec<Vec<u64>> = Vec::new();
    for (row, v) in x.iter().enumerate() {
        let before = row > 0 && joined(x[row - 1], *v);
        let after = x.get(row + 1).is_some_and(|next| joined(*v, *next));
        match runs.last_mut().filter(|_| before) {
            Some(run) => run.push(row as u64),
            None if after || inside(*v) => runs.push(vec![row as u64]),
            None => {}
        }
    }
    runs
}

#[test]
fn a_zoom_into_a_cloud_keeps_its_peaks_and_draws_no_line_that_is_none() {
    const ROWS: u32 = 20_000;
    let mut x: Vec<f64> = scrambled(ROWS, 1_000).collect();
    let y: Vec<f64> = scrambled(ROWS + 1, 1_000_000).skip(1).collect();
    x[7] = f64::NAN;
    x[8_000] = f64::NAN;
    let table = curve(x.clone(), y.clone());
    let spec = PlotSpec::first(table.columns()).expect("a first plot");
    for range in [(400.0, 402.0), (100.0, 300.0), (0.0, 999.0), (400.2, 400.3)] {
        let all = runs(&x, range);
        // wide enough, every row that is seen comes, in its run; a row without an x breaks its line
        let mut whole = Vec::new();
        for run in &all {
            whole.extend(run.split(|row| x[*row as usize].is_nan()).filter(|s| !s.is_empty()).map(<[u64]>::to_vec));
        }
        assert_eq!(strokes(&part(&table, &spec, range, 1 << 20)), whole, "{range:?}");
        // on few points there are few rows, the peaks among them, and only true neighbours or one run in a line
        let few = part(&table, &spec, range, 20);
        let kept: Vec<u64> = strokes(&few).into_iter().flatten().collect();
        assert!(kept.len() <= 20 * 5 * 3 + 40, "{} rows for {range:?}", kept.len());
        let inside = || all.iter().flatten().filter(|row| !x[**row as usize].is_nan()).map(|row| y[*row as usize]);
        let kept_y = || kept.iter().map(|row| y[*row as usize]);
        assert_eq!(kept_y().reduce(f64::max), inside().reduce(f64::max), "{range:?}");
        assert_eq!(kept_y().reduce(f64::min), inside().reduce(f64::min), "{range:?}");
        for stroke in strokes(&few) {
            let run = all.iter().find(|run| run.contains(&stroke[0])).expect("a row that is seen");
            assert!(stroke.iter().all(|row| run.contains(row)), "{stroke:?} joins two runs in {range:?}");
        }
    }
}

#[test]
fn a_zoom_along_the_rows_keeps_their_labels() {
    let table = boards();
    let spec = PlotSpec::first(table.columns()).expect("a first plot");
    let plot = part(&table, &spec, (1.5, 3.5), 400);
    // B3 has no ripple, B2 is the neighbour outside
    assert_eq!(strokes(&plot), [[1], [3]]);
    assert_eq!(
        plot.bottom.ticks.iter().map(|t| (t.at, t.text.as_str())).collect::<Vec<_>>(),
        [(100.0, "B3"), (300.0, "B4")]
    );
}

#[test]
fn a_zoom_says_what_it_can_not_do() {
    let table = MemoryTable::sweep();
    let tables = [Table { name: "own", source: &table }];
    let mut spec = PlotSpec::first(table.columns()).expect("a first plot");
    let whole = PlotData::read(&tables, &spec, 100).expect("the whole");
    let zoom = |spec: &PlotSpec, lo, hi, width| whole.zoomed(&tables, spec, ValueRange { lo, hi }, width).map(|_| ());
    assert_eq!(zoom(&spec, 1e3, 1e4, 0), Err(ViewError::NoRoom));
    assert!(matches!(zoom(&spec, 1e4, 1e3, 100), Err(ViewError::Value(_))));
    assert!(matches!(zoom(&spec, f64::NAN, 1e3, 100), Err(ViewError::Value(_))));
    spec.bottom.scale = Scale::Log;
    assert!(matches!(zoom(&spec, 0.0, 1e3, 100), Err(ViewError::Value(_))));
    spec.curves.pop();
    assert_eq!(zoom(&spec, 1e3, 1e4, 100), Err(ViewError::Value("the plot was read for other columns")));
}
