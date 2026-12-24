//! The table exported as it is shown (AX-42).

use egui::vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::Burst;
use eventfull_export_host::Source;
use eventfull_export_host::api::{CellState, CellsOwned, DataOwned, Kind, LossKind, Role, ShapeOwned, ValuesOwned};
use eventfull_headless::cpu_harness;
use eventfull_samples::store::SampleStore;
use eventfull_table::EventTableView;
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use eventfull_view::ViewContext;
use eventfull_view::decode::{CELLS_MAX, Cells, Decoders, WHOLE_CHARS_MAX};
use eventfull_view::table::{Column, EventTable, EventTableBuilder, read_table};
use exact_units::{Fixed, Magnitude};

const MS: i64 = 1_000_000;

/// Five events of (start ms, end ms, peak, cut).
const EVENTS: [(i64, i64, f32, bool); 5] = [
    (100, 104, 0.42, false),
    (250, 262, 0.91, true),
    (300, 301, 0.08, false),
    (520, 527, 0.66, false),
    (900, 902, 0.25, false),
];

/// The table of [EVENTS], read from a store through the default decoders.
fn events() -> EventTable {
    let s = SampleStore::new(12).expect("a store");
    let items: Vec<_> = EVENTS
        .iter()
        .map(|&(a, b, peak, cut)| {
            let burst = Burst {
                peak: Fixed::try_new(peak).unwrap_or_default(),
                rise: Fixed::try_new(0.0004).unwrap_or_default(),
                energy: Fixed::try_new(peak * peak * 0.002).unwrap_or_default(),
                centroid: Fixed::try_new(3000.0).unwrap_or_default(),
                ratio: Fixed::try_new(3.5).unwrap_or_default(),
                cut,
            };
            (a * MS, b * MS, burst)
        })
        .collect();
    let track = s.bursts("mic bursts", &items).expect("the bursts track");
    let snap = s.store.snapshot().expect("a snapshot");
    let run = *snap
        .closed
        .iter()
        .find(|r| s.store.described(**r).is_ok_and(|d| d.track_by_id(track).is_some()))
        .expect("the run of the track");
    read_table(&s.store, run, track, &Decoders::default(), &eventfull_samples::ns_clock().expect("a clock")).expect("the table")
}

/// The names of the columns of `source`.
fn names(source: &impl Source) -> Vec<String> {
    let ShapeOwned::Table { columns, .. } = &source.track().shape else {
        panic!("a table");
    };
    columns.iter().map(|c| c.name.clone()).collect()
}

/// Every block of `source`, joined by column.
fn drain(mut source: impl Source) -> Vec<Vec<CellsOwned>> {
    let mut blocks = Vec::new();
    while let Some(block) = source.next().expect("a block") {
        let DataOwned::Table(columns) = block else {
            panic!("a table block")
        };
        blocks.push(columns);
    }
    blocks
}

/// The values of column `k` of the only block of `source`.
fn column(source: impl Source, k: usize) -> CellsOwned {
    let [block] = <[_; 1]>::try_from(drain(source)).expect("one block");
    block.into_iter().nth(k).expect("the column")
}

fn ticks(cells: CellsOwned) -> Vec<i64> {
    let ValuesOwned::I64(ticks) = cells.values else {
        panic!("times: {:?}", cells.values);
    };
    ticks
}

#[test]
fn a_column_left_out_is_absent_and_the_rest_keep_their_order() {
    let table = events();
    let peak = table.field("peak").expect("peak");
    let source = EventTableView::source_of(table, &[peak, Column::Start], vec![0, 1], None);
    assert_eq!(names(&source), ["peak", "start"]);
}

#[test]
fn times_are_the_rows_ticks_and_a_duration_brings_its_end() {
    let source = EventTableView::source_of(events(), &[Column::Start, Column::Duration, Column::Gap], vec![0, 1], None);
    assert_eq!(names(&source), ["start", "end", "duration", "gap"]);
    let ShapeOwned::Table { columns, rows } = &source.track().shape else {
        panic!("a table");
    };
    assert_eq!(*rows, Some(2));
    let roles: Vec<_> = columns.iter().map(|c| (c.role, c.kind)).collect();
    let seconds = Kind::Ratio { den: 1_000_000_000 };
    assert_eq!(
        roles,
        [
            (Role::Start, Kind::Time),
            (Role::End, Kind::Time),
            (Role::Value, seconds),
            (Role::Value, seconds)
        ]
    );
    let [block] = <[_; 1]>::try_from(drain(source)).expect("one block");
    let [start, end, duration, gap] = <[_; 4]>::try_from(block).expect("four columns");
    assert_eq!(ticks(start), [100 * MS, 250 * MS]);
    assert_eq!(ticks(end), [104 * MS, 262 * MS]);
    let ValuesOwned::Ratio { nums, .. } = duration.values else {
        panic!("fractions")
    };
    assert_eq!(nums, [i128::from(4 * MS), i128::from(12 * MS)]);
    assert_eq!(gap.states, [CellState::Empty, CellState::Value], "the first event has no gap");
    let ValuesOwned::Ratio { nums, .. } = gap.values else {
        panic!("fractions")
    };
    assert_eq!(nums.get(1), Some(&i128::from(146 * MS)));
}

#[test]
fn numbers_keep_their_type_and_flags_are_written_as_shown() {
    let table = events();
    let (peak, cut) = (table.field("peak").expect("peak"), table.field("cut").expect("cut"));
    let source = EventTableView::source_of(table, &[peak, cut], vec![1], None);
    let ShapeOwned::Table { columns, .. } = &source.track().shape else {
        panic!("a table");
    };
    assert_eq!(columns.iter().map(|c| c.kind).collect::<Vec<_>>(), [Kind::F64, Kind::Text { chars_max: None }]);
    let ValuesOwned::Bytes { bytes, .. } = column(source, 1).values else {
        panic!("text");
    };
    assert_eq!(bytes, b"yes");
}

#[test]
fn a_sorted_table_comes_out_in_the_order_shown() {
    let ctx = ViewContext::new(eventfull_samples::ns_clock().expect("clock").key());
    let mut t = EventTableView::new(&ctx);
    t.set_table(Some(events()));
    let mut h: Harness<'static, EventTableView> = cpu_harness().with_size(vec2(640.0, 240.0)).with_step_dt(1.0 / 60.0).build_ui_state(
        |ui, t: &mut EventTableView| {
            t.show(ui);
        },
        t,
    );
    h.run_steps(3);
    h.get_by_label("Sort by peak").click();
    h.run_steps(2);
    let source = h.state().export_source(None).expect("a table is shown");
    let first = names(&source).first().cloned();
    assert_eq!(first.as_deref(), Some("start"));
    assert_eq!(ticks(column(source, 0)), [300 * MS, 900 * MS, 100 * MS, 520 * MS, 250 * MS], "smallest peak first");
}

/// A view of [events] after a few frames.
fn shown() -> Harness<'static, EventTableView> {
    let ctx = ViewContext::new(eventfull_samples::ns_clock().expect("clock").key());
    let mut t = EventTableView::new(&ctx);
    t.set_table(Some(events()));
    let mut h: Harness<'static, EventTableView> = cpu_harness().with_size(vec2(640.0, 240.0)).with_step_dt(1.0 / 60.0).build_ui_state(
        |ui, t: &mut EventTableView| {
            t.show(ui);
        },
        t,
    );
    h.run_steps(3);
    h
}

#[test]
fn a_column_hidden_in_the_view_is_not_exported() {
    let mut h = shown();
    h.get_by_label("peak").click_secondary();
    h.run_steps(2);
    h.get_by_label("Hide").click();
    h.run_steps(2);
    let source = h.state().export_source(None).expect("a table is shown");
    let names = names(&source);
    assert!(!names.iter().any(|n| n == "peak"), "{names:?}");
    assert_eq!(names.first().map(String::as_str), Some("start"));
}

#[test]
fn a_table_set_since_the_last_frame_is_not_exported_in_the_old_ones_rows() {
    let mut h = shown();
    h.state_mut().set_table(Some(events()));
    assert!(h.state().export_source(None).is_none());
    h.run_steps(2);
    assert!(h.state().export_source(None).is_some());
}

/// A table on `clock` of a row for each of `rows`: (start, end) ticks and cells.
fn built(clock: Clock, rows: &[((i64, i64), Cells)]) -> EventTable {
    let of = events();
    let mut b = EventTableBuilder::new(of.run(), of.track(), "rows", clock);
    for (k, ((start, end), cells)) in (0..).zip(rows) {
        assert!(b.push(k, (Tick(*start), Tick(*end)), cells));
    }
    b.finish()
}

#[test]
fn integers_say_their_range_and_wide_ones_come_out_in_full() {
    let (mut a, mut b) = (Cells::default(), Cells::default());
    a.int("n", 1);
    a.number("id", 1.8446744073709552e19, "");
    a.in_full(format_args!("18446744073709551615"));
    b.int("n", 5);
    let table = built(eventfull_samples::ns_clock().expect("clock"), &[((0, 1), a), ((2, 3), b)]);
    let columns = [table.field("n").expect("n"), table.field("id").expect("id")];
    let source = EventTableView::source_of(table, &columns, vec![0, 1], None);
    let ShapeOwned::Table { columns, .. } = &source.track().shape else {
        panic!("a table");
    };
    let kinds: Vec<_> = columns.iter().map(|c| c.kind).collect();
    assert_eq!(kinds, [Kind::Int { min: 1, max: 5 }, Kind::Text { chars_max: None }]);
    let ValuesOwned::Bytes { bytes, .. } = column(source, 1).values else {
        panic!("text");
    };
    assert_eq!(bytes, b"18446744073709551615");
}

#[test]
fn what_the_table_left_out_or_cut_is_told() {
    let mut cells = Cells::default();
    cells.text("note", format_args!("short.."));
    cells.in_full(format_args!("{}", "x".repeat(WHOLE_CHARS_MAX + 1)));
    for k in 0..CELLS_MAX {
        cells.int(&format!("f{k}"), 1);
    }
    let table = built(eventfull_samples::ns_clock().expect("clock"), &[((0, 1), cells)]);
    let source = EventTableView::source_of(table, &[Column::Start], vec![0], None);
    let kinds: Vec<_> = source.losses().iter().map(|l| l.kind).collect();
    assert_eq!(kinds, [LossKind::NotHeld, LossKind::Cut]);
}

#[test]
fn a_field_named_as_a_time_column_is_renamed() {
    let mut cells = Cells::default();
    cells.int("end", 7);
    let table = built(eventfull_samples::ns_clock().expect("clock"), &[((0, 1), cells)]);
    let field = table.field("end").expect("end");
    let source = EventTableView::source_of(table, &[Column::Duration, field], vec![0], None);
    assert_eq!(names(&source), ["end", "duration", "end 2"]);
    assert!(source.losses().iter().any(|l| l.kind == LossKind::Renamed));
}

#[test]
fn an_epoch_clocks_relative_times_start_at_the_first_event() {
    let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::UnixEpoch, Rate::new(Magnitude::pow10(9)), "utc".to_owned())
        .expect("a clock");
    let at = 1_798_000_000_000_000_000;
    let table = built(clock, &[((at, at + 1), Cells::default())]);
    let source = EventTableView::source_of(table, &[Column::Start], vec![0], None);
    assert_eq!((source.track().clock.start, source.track().clock.wall_zero), (at, Some(0)));
}

#[test]
fn a_time_too_long_to_write_exactly_is_an_error() {
    let slow = Rate::new(Magnitude::ratio(1, 3 << 62));
    let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Free, slow, "slow".to_owned()).expect("a clock");
    let table = built(clock, &[((i64::MIN, i64::MAX), Cells::default())]);
    let mut source = EventTableView::source_of(table, &[Column::Duration], vec![0], None);
    assert!(source.next().is_err());
}

#[test]
fn a_row_left_out_by_a_filter_is_not_exported() {
    let source = EventTableView::source_of(events(), &[Column::Start], vec![3, 1], None);
    assert_eq!(ticks(column(source, 0)), [520 * MS, 250 * MS]);
}
