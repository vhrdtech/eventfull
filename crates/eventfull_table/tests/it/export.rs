//! The table exported as it is shown (AX-42).

use egui::vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::Burst;
use eventfull_export_host::Source;
use eventfull_export_host::api::{CellState, CellsOwned, DataOwned, Kind, Role, ShapeOwned, ValuesOwned};
use eventfull_headless::cpu_harness;
use eventfull_samples::store::SampleStore;
use eventfull_table::EventTableView;
use eventfull_view::ViewContext;
use eventfull_view::decode::Decoders;
use eventfull_view::table::{Column, EventTable, read_table};
use exact_units::Fixed;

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

#[test]
fn a_row_left_out_by_a_filter_is_not_exported() {
    let source = EventTableView::source_of(events(), &[Column::Start], vec![3, 1], None);
    assert_eq!(ticks(column(source, 0)), [520 * MS, 250 * MS]);
}
