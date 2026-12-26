//! What a small table costs in a project (DATA-1): many tables of a few rows, each a run of its own, in bytes and in time.
//!
//! Beside it the floor of the other shape, the whole table as the value of its path: values of as many bytes as the
//! description and the cells take, put at as many paths. No reader reads those; they say what such a shape could save.
//!
//! `TABLES=` and `ROWS=` set other counts than 1000 tables of 20 rows.

use std::error::Error;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eventfull_core::{Actor, ActorId, Element, PathContentOwned, PathEditOwned, PathValueOwned, PutPathOwned};
use eventfull_dataset::{Column, ColumnKind, Columns, Condition, Conditions, NewTable, Role, TableWriter, Values};
use eventfull_store::{Store, StoreOptions};

use crate::series_ingest::record;
use crate::timing::ms;

/// Times and bytes of one shape.
struct Cost {
    /// Of each table, sorted
    times: Vec<Duration>,
    /// The project file, the store closed
    bytes: u64,
    /// The next open of the project
    open: Duration,
    /// The value of every path, asked for after it
    list: Duration,
}

/// Print what `TABLES` tables of `ROWS` rows cost, in a project under `scratch`.
pub fn run(scratch: &str) -> Result<(), Box<dyn Error>> {
    let tables = count("TABLES", 1000)?;
    let rows = count("ROWS", 20)?;
    let dir = tempfile::tempdir_in(scratch)?;
    println!("{tables} tables of {rows} rows, 5 columns: 3 of f64, 1 of i32, 1 of texts");
    println!(
        "{:<20} {:>12} {:>10} {:>10} {:>10} {:>10}",
        "shape", "bytes/table", "median ms", "slowest", "open ms", "paths ms"
    );

    let empty = dir.path().join("empty.wwt");
    drop(Store::open(&empty, StoreOptions::deterministic())?);
    let empty = std::fs::metadata(&empty)?.len();

    let mut described = 0;
    let each_a_run = cost(&dir.path().join("runs.wwt"), tables, |store, n| {
        write_table(store, n, rows)?;
        let value = store.path_value(&path(n)).ok_or("the table is not at its path")?;
        if let PathContentOwned::Typed(item) = &value.content {
            described = item.value.len();
        }
        Ok(())
    })?;
    print("a run each", &each_a_run, tables, empty);

    // the cells as they are: 8 bytes a number, a text's bytes with its length
    let cells: usize = cells(rows).iter().map(bytes_of).sum();
    let as_value = cost(&dir.path().join("values.wwt"), tables, |store, n| {
        let item = eventfull_core::TypedItemOwned {
            ty: eventfull_dataset::stored::DatasetOwned::type_ref(),
            value: noise(n, described + cells),
        };
        let value = PathValueOwned {
            content: PathContentOwned::Typed(item),
            runs: Vec::new(),
            blobs: Vec::new(),
        };
        let put = PutPathOwned { path: path(n), value, moved_from: None };
        store.edit_paths(vec![PathEditOwned::Put(put)])?;
        Ok(())
    })?;
    print("a value each (floor)", &as_value, tables, empty);
    println!("a description has {described} bytes, the cells {cells}");
    Ok(())
}

fn count(name: &str, default: u32) -> Result<u32, Box<dyn Error>> {
    match std::env::var(name) {
        Ok(set) => Ok(set.parse::<std::num::NonZeroU32>().map_err(|e| format!("{name}={set}: {e}"))?.get()),
        Err(std::env::VarError::NotPresent) => Ok(default),
        Err(e) => Err(e.into()),
    }
}

/// `write` called for each table of a new project at `file`, then the project opened and each path asked for.
fn cost(file: &Path, tables: u32, mut write: impl FnMut(&Store, u32) -> Result<(), Box<dyn Error>>) -> Result<Cost, Box<dyn Error>> {
    let store = Store::open(file, StoreOptions::deterministic())?;
    let mut times = Vec::with_capacity(tables as usize);
    for n in 0..tables {
        let start = Instant::now();
        write(&store, n)?;
        times.push(start.elapsed());
    }
    times.sort();
    drop(store);
    let bytes = std::fs::metadata(file)?.len();

    let start = Instant::now();
    let store = Store::open(file, StoreOptions::deterministic())?;
    let open = start.elapsed();
    let start = Instant::now();
    let listed = (0..tables).filter(|n| store.path_value(&path(*n)).is_some()).count();
    let list = start.elapsed();
    if listed != tables as usize {
        return Err(format!("{listed} of {tables} tables are there after an open").into());
    }
    Ok(Cost { times, bytes, open, list })
}

fn print(shape: &str, cost: &Cost, tables: u32, empty: u64) {
    let each = cost.bytes.saturating_sub(empty) as f64 / f64::from(tables);
    let median = cost.times.get(cost.times.len() / 2).copied().unwrap_or_default();
    let slowest = cost.times.last().copied().unwrap_or_default();
    println!(
        "{shape:<20} {each:>12.0} {:>10.3} {:>10.3} {:>10.1} {:>10.3}",
        ms(median),
        ms(slowest),
        ms(cost.open),
        ms(cost.list)
    );
}

fn path(n: u32) -> String {
    format!("data/bench/board {n}/sweep")
}

fn write_table(store: &Store, n: u32, rows: u32) -> Result<(), Box<dyn Error>> {
    let columns = vec![
        Column::number("load current", "A").role(Role::Independent),
        Column::number("efficiency", "%"),
        Column::number("ripple", "mV"),
        Column::new("samples", ColumnKind::Number { stored: Element::I32 }),
        Column::label("remark"),
    ];
    let new = NewTable {
        path: path(n),
        replace: false,
        columns: Columns::new(columns)?,
        conditions: Conditions::new(vec![
            Condition::number("input voltage", 12.0, "V"),
            Condition::text("board", &format!("B{n}")),
        ])?,
        note: String::new(),
        by: Actor { id: ActorId(0), session: 0 },
        record: record(u64::from(n)),
    };
    let mut table = TableWriter::create(store, new)?;
    table.append(cells(rows))?;
    table.finish()?;
    Ok(())
}

/// The cells of a table: numbers that differ in every bit, as measured ones do, and a text in every fifth row.
fn cells(rows: u32) -> Vec<Values> {
    let measured = |scale: f64| Values::Numbers((0..rows).map(|i| scale * (f64::from(i) + 1.0).sqrt()).collect());
    let samples = Values::Numbers((0..rows).map(|i| f64::from(1000 + i * 17)).collect());
    let remarks = Values::Texts((0..rows).map(|i| (i % 5 == 0).then(|| Arc::from("retested"))).collect());
    vec![measured(0.1), measured(17.0), measured(3.0), samples, remarks]
}

fn bytes_of(values: &Values) -> usize {
    match values {
        Values::Numbers(v) => v.len() * 8,
        Values::Dates(v) => v.len() * 8,
        Values::Times(v) => v.len() * 8,
        Values::Texts(v) => v.iter().map(|t| 1 + t.as_ref().map_or(0, |t| t.len())).sum(),
    }
}

/// `len` bytes that do not compress, others for each `seed`.
fn noise(seed: u32, len: usize) -> Vec<u8> {
    let mut state = u64::from(seed) + 1;
    let byte = |_| {
        // xorshift64
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 32) as u8
    };
    (0..len).map(byte).collect()
}
