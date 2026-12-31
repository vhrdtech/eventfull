//! The instance table's model (AX-1): an events track's rows with their fields as columns, sorted by any column, read
//! from the store through the track's decoder.

use eventfull_core::{Burst, ItemRef, RunId, TrackId};
use eventfull_samples::ns_clock;
use eventfull_samples::store::SampleStore;
use eventfull_time::{Tick, TickSpan};
use eventfull_view::decode::{CELLS_MAX, CellValue, Cells, Decoders, RunAt};
use eventfull_view::histogram::{Quantity, TrackValues};
use eventfull_view::table::{Column, EventTable, EventTableBuilder, Sort, TableError, read_table};
use exact_units::Fixed;

const MS: i64 = 1_000_000;

fn burst(peak: f32, energy: f32, cut: bool) -> Burst {
    Burst {
        peak: Fixed::try_new(peak).unwrap_or_default(),
        rise: Fixed::try_new(0.001).unwrap_or_default(),
        energy: Fixed::try_new(energy).unwrap_or_default(),
        centroid: Fixed::try_new(2500.0).unwrap_or_default(),
        ratio: Fixed::try_new(4.0).unwrap_or_default(),
        cut,
    }
}

/// Four bursts: (start ms, end ms, peak, energy, cut).
const BURSTS: [(i64, i64, f32, f32, bool); 4] = [
    (10, 12, 0.5, 0.02, false),
    (20, 30, 0.9, 0.3, true),
    (31, 32, 0.1, 0.001, false),
    (50, 51, 0.7, 0.05, false),
];

fn bursts_store() -> (SampleStore, TrackId) {
    let s = SampleStore::new(7).expect("a store");
    let items: Vec<_> = BURSTS.iter().map(|&(a, b, p, e, c)| (a * MS, b * MS, burst(p, e, c))).collect();
    let track = s.bursts("mic bursts", &items).expect("the bursts track");
    (s, track)
}

/// The run that holds `track`.
fn run_of(s: &SampleStore, track: TrackId) -> RunId {
    let snap = s.store.snapshot().expect("a snapshot");
    let mut runs = snap.closed.iter().chain(snap.runs.keys());
    *runs
        .find(|r| s.store.described(**r).is_ok_and(|d| d.track_by_id(track).is_some()))
        .expect("a run of the track")
}

fn texts(t: &EventTable, column: Column) -> Vec<String> {
    let mut s = String::new();
    (0..t.len())
        .map(|p| {
            t.cell(p, column, &mut s);
            s.clone()
        })
        .collect()
}

/// The ordinals of the rows in order `sort`.
fn ordinals(t: &EventTable, sort: Sort) -> Vec<u64> {
    let order = t.sorted(sort).expect("a column of the table");
    order.into_iter().map(|r| t.row(r).expect("a row").item.ordinal).collect()
}

fn up(column: Column) -> Sort {
    Sort { column, descending: false }
}

fn down(column: Column) -> Sort {
    Sort { column, descending: true }
}

#[test]
fn a_bursts_track_reads_its_fields_as_columns() {
    let (s, track) = bursts_store();
    let run = run_of(&s, track);
    let clock = ns_clock().expect("a clock");
    let t = read_table(&s.store, run, track, &Decoders::default(), &clock).expect("the table");
    assert_eq!((t.len(), t.events()), (4, 4));
    assert_eq!(t.label(), "mic bursts");
    let heads: Vec<_> = t.columns().map(|c| t.head(c).expect("a head").name).collect();
    assert_eq!(heads, ["start", "duration", "gap", "peak", "rise", "energy", "centroid", "ratio", "cut"]);
    let centroid = t.field("centroid").expect("a centroid column");
    assert_eq!(t.head(centroid).map(|h| h.unit), Some("Hz"));
    let energy = t.field("energy").expect("an energy column");
    assert_eq!(t.head(energy).map(|h| h.unit), Some("FS²·s"), "a square times a time, not a time");
    assert!(t.numeric(centroid) && !t.numeric(t.field("cut").expect("cut")));
    assert_eq!(texts(&t, t.field("cut").expect("cut")), ["no", "yes", "no", "no"]);
    assert_eq!(texts(&t, Column::Duration), ["2 ms", "10 ms", "1 ms", "1 ms"]);
    assert_eq!(texts(&t, Column::Gap), ["", "8 ms", "1 ms", "18 ms"], "none for the first, end before to start");
    let r = t.row(1).expect("row 1");
    assert_eq!(r.item, ItemRef { run, track, ordinal: 1 });
    assert_eq!(r.span, TickSpan::new(Tick(20 * MS), Tick(30 * MS)).expect("a span"));
}

#[test]
fn every_column_of_a_bursts_table_says_what_it_measures() {
    let (s, track) = bursts_store();
    let t = read_table(&s.store, run_of(&s, track), track, &Decoders::default(), &ns_clock().expect("a clock")).expect("the table");
    let heads: Vec<_> = t.columns().map(|c| t.head(c).expect("a head")).collect();
    let bare: Vec<_> = heads.iter().filter(|h| h.about.is_empty()).map(|h| h.name).collect();
    assert_eq!(bare, Vec::<&str>::new(), "columns with no description");
    let energy = heads.iter().find(|h| h.name == "energy").expect("an energy column");
    assert!(energy.about.contains(energy.unit), "{:?} does not name its unit {}", energy.about, energy.unit);
}

#[test]
fn a_table_gives_each_cell_as_a_value() {
    let (s, track) = bursts_store();
    let t = read_table(&s.store, run_of(&s, track), track, &Decoders::default(), &ns_clock().expect("a clock")).expect("the table");
    let peak = t.value(1, t.field("peak").expect("peak"));
    assert!(matches!(peak, Some(CellValue::Number(x)) if (x * 10.0).round() == 9.0), "{peak:?}");
    assert!(
        matches!(t.value(1, Column::Start), Some(CellValue::Number(x)) if (x - 0.020).abs() < 1e-12),
        "seconds"
    );
    assert_eq!(t.value(1, t.field("cut").expect("cut")), Some(CellValue::Flag(true)));
    assert_eq!(t.value(0, Column::Gap), None, "the first row has no gap");
}

#[test]
fn a_table_sorts_by_any_column_and_finds_rows_by_item() {
    let (s, track) = bursts_store();
    let run = run_of(&s, track);
    let t = read_table(&s.store, run, track, &Decoders::default(), &ns_clock().expect("a clock")).expect("the table");
    let peak = t.field("peak").expect("peak");
    assert_eq!(ordinals(&t, up(peak)), [2, 0, 3, 1], "peak up");
    assert_eq!(ordinals(&t, down(peak)), [1, 3, 0, 2], "peak down");
    assert_eq!(t.index_of(&ItemRef { run, track, ordinal: 1 }), Some(1));
    assert_eq!(t.index_of(&ItemRef { run, track: TrackId(track.0 ^ 1), ordinal: 1 }), None, "another track's item");
    assert_eq!(ordinals(&t, up(Column::Duration)), [2, 3, 0, 1], "ties keep time order");
    assert_eq!(ordinals(&t, down(Column::Gap)), [3, 1, 2, 0], "the first row has no gap: last either way");
    assert_eq!(ordinals(&t, up(t.field("cut").expect("cut"))), [0, 2, 3, 1], "no before yes");
    assert_eq!(t.sorted(up(Column::Field(99))), None, "a column it lacks");
    assert_eq!(ordinals(&t, Sort::TIME), [0, 1, 2, 3]);
}

#[test]
fn any_events_track_reads_its_labels_when_its_decoder_gives_no_cells() {
    let s = SampleStore::new(3).expect("a store");
    let items: [(i64, &[u8]); 3] = [(5 * MS, b"boot"), (7 * MS, b"armed"), (9 * MS, b"fault")];
    let track = s.state_events("mode", &items).expect("a log of states");
    let run = run_of(&s, track);
    let t = read_table(&s.store, run, track, &Decoders::default(), &ns_clock().expect("a clock")).expect("the table");
    let label = t.field("label").expect("the label column");
    assert!(!t.numeric(label));
    assert_eq!(texts(&t, label), ["boot", "armed", "fault"]);
    assert_eq!(texts(&t, Column::Duration), ["0 s", "0 s", "0 s"], "instants");
    assert_eq!(ordinals(&t, up(label)), [1, 0, 2], "texts in order");
}

#[test]
fn a_track_on_another_clock_or_of_another_kind_is_refused() {
    let (s, track) = bursts_store();
    let run = run_of(&s, track);
    let other = eventfull_samples::clock(eventfull_time::ClockKey(99), exact_units::Magnitude::pow10(9), "other").expect("a clock");
    let e = read_table(&s.store, run, track, &Decoders::default(), &other).expect_err("another clock");
    assert!(matches!(e, TableError::OtherClock { track: t, clock: Some(_) } if t == track), "{e}");
    let e = read_table(&s.store, run, TrackId(1), &Decoders::default(), &ns_clock().expect("a clock")).expect_err("no such track");
    assert!(matches!(e, TableError::NotEvents(TrackId(1))), "{e}");
}

#[test]
fn a_built_table_keeps_mixed_cells_missing_ones_last() {
    let clock = ns_clock().expect("a clock");
    let mut b = EventTableBuilder::new(RunId { record: [1; 16], nonce: 0 }, TrackId(2), "frames", clock);
    let mut c = Cells::default();
    let rows: [(&str, Option<i64>); 4] = [("read", Some(3)), ("write", None), ("read", Some(-1)), ("ack", Some(3))];
    for (k, (op, len)) in (0u64..).zip(rows) {
        c.clear();
        c.text("op", format_args!("{op}"));
        if let Some(n) = len {
            c.int("len", n);
        }
        let at = Tick(i64::try_from(k).expect("small") * MS);
        assert!(b.push(k, (at, at), &c));
    }
    let t = b.finish();
    let len = t.field("len").expect("len");
    assert!(t.numeric(len), "missing cells do not make a column text");
    assert_eq!(texts(&t, len), ["\u{2007}3", "", "\u{2212}1", "\u{2007}3"], "as wide as each other, a real minus");
    assert_eq!(ordinals(&t, up(len)), [2, 0, 3, 1]);
    assert_eq!(ordinals(&t, down(len)), [0, 3, 2, 1], "missing last down too, ties in time order");
    assert_eq!(ordinals(&t, up(t.field("op").expect("op"))), [3, 0, 2, 1]);
}

/// A table of one field, `value`: a number of `unit` a row.
fn numbers(unit: &str, values: &[f64]) -> EventTable {
    let clock = ns_clock().expect("a clock");
    let mut b = EventTableBuilder::new(RunId { record: [1; 16], nonce: 0 }, TrackId(2), "readings", clock);
    let mut c = Cells::default();
    for (k, &x) in (0u64..).zip(values) {
        c.clear();
        c.number("value", x, unit);
        let at = Tick(i64::try_from(k).expect("small") * MS);
        assert!(b.push(k, (at, at), &c), "room for the row");
    }
    b.finish()
}

/// The cells of [numbers]' field.
fn number_texts(unit: &str, values: &[f64]) -> Vec<String> {
    let t = numbers(unit, values);
    texts(&t, t.field("value").expect("the field"))
}

/// AX-1: 4 mA and -200 uA stand in one column in one prefix, the decimal marks under each other.
#[test]
fn the_numbers_of_a_column_share_a_prefix_and_align_on_the_decimal_mark() {
    let cells = number_texts("A", &[0.004, -0.0002, 0.0125]);
    assert_eq!(cells, ["\u{2007}\u{2007}4\u{2008}\u{2007} mA", "\u{2007}\u{2212}0.2 mA", "\u{2007}12.5 mA"]);
    let long = number_texts("s", &[1500.0, 2.0]);
    assert_eq!(long, ["1\u{2009}500 s", "\u{2007}\u{2009}\u{2007}\u{2007}2 s"], "seconds have no kilo");
}

/// AX-1: a cell says that it was rounded, and an `f32`'s own digits are not a rounding.
#[test]
fn a_rounded_cell_says_so() {
    assert_eq!(number_texts("V", &[1.234_567]), ["~1.235 V"], "more digits than the table shows");
    assert_eq!(number_texts("V", &[f64::from(0.9_f32)]), ["900 mV"], "exact as the f32 it was");
}

/// AX-1: numbers too far apart for one prefix keep their own, so that a small one is not a row of zeros.
#[test]
fn a_column_over_many_decades_gives_each_number_its_prefix() {
    let cells = number_texts("Hz", &[5e-3, 2e6]);
    let cells: Vec<_> = cells.iter().map(|c| c.trim()).collect();
    assert_eq!(cells, ["5 mHz", "2 MHz"]);
}

/// AX-1: the integers of a column have thin spaces between thousands and one width.
#[test]
fn integers_group_their_thousands() {
    let clock = ns_clock().expect("a clock");
    let mut b = EventTableBuilder::new(RunId { record: [1; 16], nonce: 0 }, TrackId(2), "packets", clock);
    let mut c = Cells::default();
    for (k, bytes) in (0u64..).zip([1_234_567, 64]) {
        c.clear();
        c.int("bytes", bytes);
        assert!(b.push(k, (Tick(0), Tick(0)), &c), "room for the row");
    }
    let t = b.finish();
    let cells = texts(&t, t.field("bytes").expect("the field"));
    assert_eq!(cells.first().map(String::as_str), Some("1\u{2009}234\u{2009}567"));
    assert_eq!(cells.iter().map(|c| c.chars().count()).collect::<Vec<_>>(), [9, 9], "one width");
}

/// A table of the rows' `cells`, the `k`th event from `k` to `k + 1` ticks.
fn table_of(cells: &[Cells]) -> EventTable {
    let (s, track) = bursts_store();
    let clock = ns_clock().expect("a clock");
    let mut b = EventTableBuilder::new(run_of(&s, track), track, "rows", clock);
    for (k, row) in (0..).zip(cells) {
        assert!(b.push(k, (Tick(k.cast_signed()), Tick(k.cast_signed() + 1)), row));
    }
    b.finish()
}

#[test]
fn one_column_never_mixes_units() {
    let (mut volts, mut amps) = (Cells::default(), Cells::default());
    volts.number("value", 5.0, "V");
    amps.number("value", 2.0, "A");
    let t = table_of(&[volts.clone(), amps, volts]);
    let (v, a) = (t.field("value").expect("volts"), t.field("value (A)").expect("amperes"));
    assert_eq!((t.head(v).map(|h| h.unit), t.head(a).map(|h| h.unit)), (Some("V"), Some("A")));
    assert_eq!(t.value(1, v), None);
    assert_eq!(t.value(1, a), Some(CellValue::Number(2.0)));
    assert_eq!(t.value(2, v), Some(CellValue::Number(5.0)));
}

#[test]
fn an_items_cells_past_the_most_are_counted_as_left_out() {
    let mut many = Cells::default();
    for k in 0..CELLS_MAX + 3 {
        many.int(&format!("f{k}"), 1);
    }
    assert_eq!(table_of(&[many]).fields_dropped(), 3);
}

/// A late item has its row where its time puts it, under the run and the number it has, and the histogram of the gaps
/// between items counts it.
#[test]
fn a_late_item_has_its_row_and_its_value() {
    let s = SampleStore::new(7).expect("a store");
    let clock = ns_clock().expect("a clock");
    let mut live = s.live("bus.live").expect("a live run");
    live.push(150).expect("pushed");
    live.push_at(Tick(5 * MS / 2)).expect("a late item");
    let (run, track) = (live.run(), live.track);
    live.close().expect("closed");
    let t = read_table(&s.store, run, track, &Decoders::default(), &clock).expect("the table");
    assert_eq!((t.len(), t.events(), t.late_left()), (151, 151, None));
    let late = t.row(3).expect("a row");
    assert_eq!((late.item.ordinal, late.span.start()), (0, Tick(5 * MS / 2)));
    assert_ne!(late.item.run, run, "of the backfill run");
    assert_eq!(t.row(4).expect("a row").item, ItemRef { run, track, ordinal: 3 });

    let described = s.store.described(run).expect("described");
    let joined = s.store.read_joined(run).expect("read");
    let def = described.track_by_id(track).expect("its track");
    let decoder = Decoders::default().for_run_def(def, RunAt::new(run, joined.run()));
    let mut gaps = TrackValues::new((run, track), Quantity::Gap, decoder, &clock);
    let reads = joined.events(track).expect("reads");
    while !gaps.catch_up(&reads, 6).expect("read") {}
    let values = gaps.distribution().values();
    let halves = values.iter().filter(|gap| **gap < 0.0009).count();
    assert_eq!((values.len(), halves), (150, 2), "the late item halves a gap");
}
