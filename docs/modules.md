# Writing a module

A module is a separate program that adds one ability to an app built on eventfull. This guide shows how to write the three kinds that work on tables:

- A **step** takes a table and settings, and gives better tables.
- A **reader** reads the file of another program, and gives tables and grids.
- A **chart** takes tables, and gives marks on scales that the app draws.

It is for a programmer who knows Rust and does not know eventfull. It builds a small step first, then a small reader, and then a small chart. All three are in this repository, in `crates/fixtures/eventfull_example_step`, `crates/fixtures/eventfull_example_reader`, and `crates/fixtures/eventfull_example_chart`, and a test compares the code on this page with them.

## What you get at the end

The finished step is a **running mean**: it replaces each number of a column by the mean of the rows around it. It also gives what it took away, in a second column. With a window of 3 rows, a column named `force` in newtons comes out like this:

| `force` in | `force` out | `removed from force` |
|---|---|---|
| 1 | 1.5 | -0.5 |
| 2 | 4 | -2 |
| 9 | 4.33 | 4.67 |
| 2 | 4 | -2 |
| 1 | 1.5 | -0.5 |

The person picks the step in a menu of the app, picks the column, and sets the window. The app shows which tables come out before anything runs. The module draws nothing: the app draws the curve, and puts the new column in the place of the old one.

## Words this guide uses

- The **app** is the program the person uses. It owns the tables, the files, and the screen.
- The **kit** is a library that serves your code to the app, and checks both sides.
- The **contract** is the set of calls between the app and a module of one kind.
- The **shape** is what a module says about itself: its name, its steps, readers, or charts, and its settings. The **shape file** holds it, so that the app can read it without starting the module.
- A **settings group** is one Rust struct whose fields the person can set.

## Start a new crate

A module is a library with the module in it, plus a binary of a few lines. The library can be used inside an app, and tested without a process.

```toml
[package]
name = "my_smoothing"
version = "1.0.0"
edition = "2024"
rust-version = "1.99"

# the settings are wire types: this is the version of their wire form
[package.metadata.wire_weaver]
wire = "w0.0"

[dependencies]
eventfull_step_module = { git = "https://github.com/vhrdtech/eventfull" }
eventfull_table_program = { git = "https://github.com/vhrdtech/eventfull" }
exact_units = { git = "https://github.com/romixlab/exact_units", default-features = false, features = ["std", "shrink_wrap", "counting"] }
shrink_wrap = { git = "https://github.com/romixlab/shrink_wrap", default-features = false, features = ["std"] }
ww_api = { git = "https://github.com/vhrdtech/wire_weaver", default-features = false, features = ["std"] }

[dev-dependencies]
eventfull_table_testkit = { git = "https://github.com/vhrdtech/eventfull" }
```

The source file starts with the names it uses, and with the limits of the step. A step that holds a whole column needs a largest number of rows, so that a large table is refused and does not fill the memory. The `Result` of the kit comes in under another name, because `derive_shrink_wrap` writes the plain `Result` of Rust into the settings types.

<!-- whole: crates/fixtures/eventfull_example_step/src/lib.rs -->
```rust
//! The example step of the guide to modules (MOD-16): a running mean over a number of rows.
#![forbid(unsafe_code)]

use eventfull_step_module::api::{
    FindingsOwned, InputInfoOwned, OutputColumnOwned, OutputOwned, PlanOwned, Relation, RequestOwned, RoleNeeded, Rows, StepInfoOwned,
};
use eventfull_step_module::tables::{CellsOwned, ColumnAt, ColumnOwned, NoteLevel, NoteOwned, Place, Role, name};
use eventfull_step_module::{Desk, Group, Module, Result as StepResult, Step, Work, column, need, settings, share};
use exact_units::units::Item;
use exact_units::{Count, Range};
use shrink_wrap::prelude::*;

/// The most rows the step takes: it holds the whole column.
const ROWS_MAX: u64 = 1_000_000;
/// The rows averaged between two rests, well under a tenth of a second.
const ROWS_PER_TURN: usize = 1000;
/// The column of numbers that is smoothed.
const VALUES: ColumnAt = ColumnAt { table: 0, column: 0 };
```

## Describe the settings, with units and ranges

The person sets one thing: how many rows each mean is taken over. The type says the unit and the range, and the app builds its form from that. The documentation comment of a field becomes its help text.

<!-- whole: crates/fixtures/eventfull_example_step/src/lib.rs -->
```rust
/// How the mean is taken.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct MeanSettings {
    /// The rows each mean is taken over, an odd number: the row itself, and as many before it as after it.
    pub window: Count<Item, u16, Range<3, 1001>>,
}

impl Default for MeanSettings {
    fn default() -> Self {
        Self {
            window: Count::<Item, u16, Range<3, 1001>>::try_new(5).expect("5 is within 3..=1001"),
        }
    }
}
```

`Count<Item, u16, Range<3, 1001>>` is a count of items, from 3 to 1001. Its type comes from the `exact_units` crate, which carries units in types. A value outside the range is refused when it is read, so your code never sees it.

A group needs an id, a label, and its model. The id is the module's id, or starts with it and a dot. What the types cannot say, such as that a number is odd, goes into `check`.

<!-- whole: crates/fixtures/eventfull_example_step/src/lib.rs -->
```rust
impl Group for MeanSettings {
    const ID: &'static str = "org.example.smoothing.mean";
    const LABEL: &'static str = "Running mean";
    const MODEL: &'static [u8] = ww_api::type_bundle!(crate::MeanSettings);

    fn check(&self) -> core::result::Result<(), (&'static str, String)> {
        // the range is in the type; that the number is odd is not
        if self.window.get().is_multiple_of(2) {
            Err(("window", "The window must be an odd number of rows.".to_owned()))
        } else {
            Ok(())
        }
    }
}
```

## Say what the step is

The module has an id in reverse domain form, a label, a version, and a licence. Then come its steps and its settings groups.

<!-- whole: crates/fixtures/eventfull_example_step/src/lib.rs -->
```rust
/// The module: its one step and its settings.
pub fn module() -> Module {
    Module::new("org.example.smoothing", "Smoothing", "1.0.0", "MIT OR Apache-2.0")
        .step(RunningMean)
        .group::<MeanSettings>()
}

struct RunningMean;
```

A step says what it is in `info`. Its `about` text is what the person reads before they pick it, so say when the result misleads. A running mean lowers and widens a narrow peak, and it smooths the ends less than the middle. Its `inputs` name the columns it needs; the person maps their own columns to them.

<!-- whole: crates/fixtures/eventfull_example_step/src/lib.rs -->
```rust
impl Step for RunningMean {
    fn info(&self) -> StepInfoOwned {
        StepInfoOwned {
            id: "running-mean".to_owned(),
            label: "Running mean".to_owned(),
            about: "Averages the rows around each row. A peak narrower than the window comes out lower and wider, and \
                    the first and last rows are smoothed less."
                .to_owned(),
            menu: "Smooth".to_owned(),
            settings: vec![MeanSettings::ID.to_owned()],
            inputs: vec![InputInfoOwned {
                label: "Curve".to_owned(),
                tables_min: 1,
                tables_max: 1,
                needs: vec![need("Values", RoleNeeded::Measured)],
            }],
            drawn: vec![],
        }
    }
```

## Check the request

`check` says what would come out, and starts nothing. The app calls it each time the person changes a setting, so keep it quick.

The plan of this step is one table with the same rows as the input. Its first column **replaces** the input column, so the app draws it in its place. The second column is **taken from** the input column, so the app draws it as what was removed. Both columns have the input's unit.

A **note** tells the person something beside the numbers. Here it says that the table is shorter than the window.

<!-- whole: crates/fixtures/eventfull_example_step/src/lib.rs -->
```rust
    fn check(&self, request: &RequestOwned) -> StepResult<PlanOwned> {
        let window = settings::<MeanSettings>(&request.settings)?.window.get();
        let values = ColumnOwned { role: Role::Measured, ..column(request, VALUES)?.clone() };
        // same unit as the values, under a name of its own
        let taken = ColumnOwned {
            name: name(&format!("removed from {}", values.name)),
            ..values.clone()
        };
        let rows = request.tables.first().map_or(0, |table| table.rows);
        let notes = (rows < u64::from(window)).then(|| NoteOwned {
            level: NoteLevel::Doubtful,
            place: Place::Table(0),
            text: format!("The table has {rows} rows, fewer than the window of {window}."),
        });
        let smoothed = OutputOwned {
            name: "Smoothed".to_owned(),
            rows: Rows::Of { table: 0 },
            columns: vec![
                OutputColumnOwned { column: values, relation: Relation::Replaces(VALUES) },
                OutputColumnOwned { column: taken, relation: Relation::TakenFrom(VALUES) },
            ],
            conditions: vec![],
        };
        Ok(PlanOwned { tables: vec![smoothed], notes: notes.into_iter().collect() })
    }
```

To refuse a request, return an error. `unfit` says what at which place cannot be used, and why. A setting that cannot be used is an error of its own, which `settings` returns for you.

## Do the work, and show progress

The work is one asynchronous function. It waits only for its **desk**, which is how it talks to the app. It does not start a thread, set a timer, or open a file. The app would never answer such a wait, and the kit reports the module as faulty.

Between two waits, compute for a tenth of a second at most, and then call `rest`. The app shows how far the work is, and it can stop it there. This step averages 1000 rows between two rests.

<!-- whole: crates/fixtures/eventfull_example_step/src/lib.rs -->
```rust
    fn run(&self, request: RequestOwned, mut desk: Desk) -> Work<StepResult<FindingsOwned>> {
        Box::pin(async move {
            let half = usize::from(settings::<MeanSettings>(&request.settings)?.window.get() / 2);
            // the kit checked the request: one table with one column
            let values = desk.numbers(ROWS_MAX).await?.remove(0).remove(0);
            let mut means = Vec::with_capacity(values.len());
            for from in (0..values.len()).step_by(ROWS_PER_TURN) {
                let to = values.len().min(from + ROWS_PER_TURN);
                means.extend((from..to).map(|row| mean_around(&values, row, half)));
                desk.rest(Some(share(to as f64 / values.len() as f64))).await;
            }
            let taken = values.iter().zip(&means).map(|(value, mean)| value - mean).collect();
            desk.give(0, vec![CellsOwned::numbers(means), CellsOwned::numbers(taken)]).await;
            Ok(FindingsOwned::default())
        })
    }
}
```

`numbers` collects all rows. A step that needs only one block at a time calls `next` instead, and gives each block as it comes. That holds less memory, and it has no limit on the rows.

A missing number is NaN (not a number), and it is never a value. This step leaves it missing, and does not count it in the means around it.

<!-- whole: crates/fixtures/eventfull_example_step/src/lib.rs -->
```rust
/// The mean of the finite numbers around `row`. A missing number stays missing, which is NaN.
fn mean_around(values: &[f64], row: usize, half: usize) -> f64 {
    if values.get(row).is_none_or(|value| value.is_nan()) {
        return f64::NAN;
    }
    let around = values.get(row.saturating_sub(half)..values.len().min(row + half + 1)).unwrap_or_default();
    let finite = around.iter().filter(|value| value.is_finite());
    let (sum, count) = finite.fold((0.0, 0_u32), |(sum, count), value| (sum + value, count + 1));
    if count == 0 { f64::NAN } else { sum / f64::from(count) }
}
```

## Test it with the test kit

Two lines test the whole contract. `check_steps` runs each step on a plain curve, on awkward ones, and on calls a host must not make. It cuts the rows in several ways, and expects the same bits each time. `check_steps_program` does the same with the built program, through its standard input and output.

<!-- from: crates/fixtures/eventfull_example_step/tests/it/main.rs -->
```rust
#[test]
fn the_step_keeps_the_contract() {
    check_steps(&module(), &[]);
}

#[test]
fn the_program_keeps_the_contract() {
    check_steps_program(Path::new(env!("CARGO_BIN_EXE_smoothing_step")), &[]);
}
```

The test kit cannot know what your numbers should be. Write tests of your own for that, with `run_step`, which runs a step on columns you give. In this example, `smooth` and `window` are short helpers in the same test file.

<!-- from: crates/fixtures/eventfull_example_step/tests/it/main.rs -->
```rust
#[test]
fn each_row_is_the_mean_of_those_around_it() {
    let made = smooth(&[1.0, 2.0, 9.0, 2.0, 1.0], window(3)).unwrap();
    assert_eq!(made.numbers(0, 0), [1.5, 4.0, 13.0 / 3.0, 4.0, 1.5]);
    assert_eq!(made.numbers(0, 1), [-0.5, -2.0, 9.0 - 13.0 / 3.0, -2.0, -0.5]);
    assert_eq!(made.plan.tables[0].columns[1].column.name, "removed from force");
    assert_eq!(made.plan.notes, []);
}
```

## Build it as a program

The binary is one call. It serves the module on standard input and output until the app closes them.

<!-- from: crates/fixtures/eventfull_example_step/src/bin/smoothing_step.rs -->
```rust
fn main() -> ExitCode {
    eventfull_table_program::run_steps(eventfull_example_step::module())
}
```

In your own crate, replace `eventfull_example_step` with the name of your library. Then build the program:

```sh
cargo build --release
```

## Write the shape file

A program started with `--shape` writes its shape file beside itself, as `<program>.shape`. An app never starts a program to ask what it is, so a program without a shape file is not listed as a usable module.

```sh
target/release/smoothing_step --shape
```

Keep a copy of the shape file in the repository, and check it in your continuous integration (CI). Started with `--check-shape`, the program fails when the file beside it is missing or differs.

```sh
cp smoothing_step.shape target/release/
target/release/smoothing_step --check-shape
```

The shape holds the version of the kit. Write the file again after you update eventfull, or after you change the module.

## Put it into a module folder

Each module has a folder of its own inside a **module folder**:

```text
<module folder>/
  smoothing/
    smoothing_step
    smoothing_step.shape
```

An app has a module folder of its own, `modules` beside the app, and one for the person. The documentation of the app says where the second one is. Copy both files. A link is not followed, so put full copies there.

## How the person allows it

A new module is listed as **new, not started**. The person reads what it is and what it asks for, and allows it in a dialog of the app. No program allows a module by itself.

The app remembers a hash of the program and its shape file together. If either changes, the module is new again, and the person decides again. So a new build of your module needs the person's yes once more.

A module that needs more than the app gives, such as more memory, asks for it in its shape with a reason. The person grants each item or not. The examples ask for nothing.

## Write a reader

A reader turns the file of another program into tables. It never opens the file: it asks the app for bytes at an offset. The example reads a format made up for this guide, a temperature log:

```text
TLOG 1
ambient=21.5
comment=Heater on a copper block
---
0;20.1
1;20.4
!heater off
2;
```

The first line is the **signature**, which tells the format. Header lines give a condition of the measurement and a comment. After `---`, each line is a time in seconds and a temperature in degrees Celsius. An empty temperature is a missing cell. A line that starts with `!` is a marker, which this reader leaves out.

A reader's crate has the same form as a step's, with `eventfull_reader_module` in place of `eventfull_step_module`, and without `exact_units`.

<!-- whole: crates/fixtures/eventfull_example_reader/src/lib.rs -->
```rust
//! The example reader of the guide to modules (MOD-16): temperature logs in a format made up for the guide.
#![forbid(unsafe_code)]

use eventfull_reader_module::api::{
    Extent, FileHeadOwned, FoundOwned, LeftOutOwned, PartOwned, PartShapeOwned, ReaderInfoOwned, RequestOwned, RestOwned, SignatureOwned,
    Sure,
};
use eventfull_reader_module::tables::{
    CellsOwned, ColumnAt, ColumnOwned, ConditionOwned, ConditionValueOwned, KindOwned, NoteLevel, NoteOwned, Place, Role, Stored,
};
use eventfull_reader_module::{Desk, Group, Module, Reader, Result as ReadResult, Work, settings, unfit};
use shrink_wrap::prelude::*;

/// The first line of every file.
const FIRST_LINE: &str = "TLOG 1";
/// The largest file the reader takes: about half a million readings.
const FILE_BYTES_MAX: u64 = 8 << 20;
```

### Settings of a reader

A file does not always say how it is written. This format can use a point or a comma as the decimal mark, so the person picks one. An enumeration has an `Unknown` variant for values from a newer version. Refuse it, and do not guess.

<!-- whole: crates/fixtures/eventfull_example_reader/src/lib.rs -->
```rust
/// How the numbers of a file are written.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq, Default))]
pub struct LogSettings {
    /// The mark between a number and its decimals.
    pub decimal: Decimal,
}

/// The mark between a number and its decimals.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq, Default), ww_repr = unib32)]
pub enum Decimal {
    /// `21.5`
    #[default]
    Point,
    /// `21,5`
    Comma,
}

impl Group for LogSettings {
    const ID: &'static str = "org.example.thermolog.format";
    const LABEL: &'static str = "Format";
    const MODEL: &'static [u8] = ww_api::type_bundle!(crate::LogSettings);

    fn check(&self) -> core::result::Result<(), (&'static str, String)> {
        match self.decimal {
            Decimal::Unknown(_) => Err(("decimal", "This version does not know the choice.".to_owned())),
            Decimal::Point | Decimal::Comma => Ok(()),
        }
    }
}
```

### Say which files it reads

A reader names its file extensions and signatures, so that the app asks it first about matching files. `recognise` looks at the first bytes of a file, and gives an answer with a reason. A file of a newer version of the format is a clear **no** with a reason, not silence.

<!-- whole: crates/fixtures/eventfull_example_reader/src/lib.rs -->
```rust
/// The module: its one reader and its settings.
pub fn module() -> Module {
    Module::new("org.example.thermolog", "Thermolog", "1.0.0", "MIT OR Apache-2.0")
        .reader(Thermolog)
        .group::<LogSettings>()
}

struct Thermolog;

impl Reader for Thermolog {
    fn info(&self) -> ReaderInfoOwned {
        ReaderInfoOwned {
            id: "tlog".to_owned(),
            label: "Temperature log".to_owned(),
            about: "Reads TLOG 1 temperature logs. Marker lines and unknown header lines are left out.".to_owned(),
            extensions: vec!["tlg".to_owned()],
            signatures: vec![SignatureOwned { at: 0, bytes: FIRST_LINE.as_bytes().to_vec() }],
            settings: vec![LogSettings::ID.to_owned()],
        }
    }

    fn recognise(&self, file: &FileHeadOwned) -> Option<(Sure, String)> {
        let first = file.head.split(|byte| *byte == b'\n').next().unwrap_or_default();
        let first = first.strip_suffix(b"\r").unwrap_or(first);
        if first == FIRST_LINE.as_bytes() {
            Some((Sure::Sure, "The file starts with the line TLOG 1.".to_owned()))
        } else if first.starts_with(b"TLOG ") {
            Some((Sure::No, "The file is of a version of TLOG that this reader does not read.".to_owned()))
        } else {
            None
        }
    }
```

### Read the file

The work asks for bytes, says what the file holds, and then gives rows. `desk.all` takes a small file whole; for a large one, use `desk.bytes` and read it in pieces. `choose` says what the file holds, once, before any row is given.

<!-- whole: crates/fixtures/eventfull_example_reader/src/lib.rs -->
```rust
    fn read(&self, request: RequestOwned, mut desk: Desk) -> Work<ReadResult<RestOwned>> {
        Box::pin(async move {
            let decimal = settings::<LogSettings>(&request.settings)?.decimal;
            let bytes = desk.all(FILE_BYTES_MAX).await?;
            let text = core::str::from_utf8(&bytes).map_err(|e| unfit(Place::All, format!("The file is not text: {e}.")))?;
            let log = Log::parse(text, decimal)?;
            desk.choose(log.found()).await;
            desk.give(0, vec![CellsOwned::numbers(log.times), CellsOwned::numbers(log.temperatures)]).await;
            Ok(RestOwned::default())
        })
    }
}
```

The bytes come from a stranger. Check every length, offset, and number before you use it, and return an error for a damaged file. Never panic: a panic ends the module.

<!-- whole: crates/fixtures/eventfull_example_reader/src/lib.rs -->
```rust
/// What a file holds.
#[derive(Default)]
struct Log {
    ambient: Option<f64>,
    comment: Option<String>,
    times: Vec<f64>,
    temperatures: Vec<f64>,
    markers: u64,
    first_marker: Option<Extent>,
    unknown_keys: u64,
}

impl Log {
    /// Reads the text of a file. It comes from a stranger: every line is checked.
    fn parse(text: &str, decimal: Decimal) -> ReadResult<Self> {
        let mut log = Self::default();
        let mut lines = text.split_inclusive('\n').zip(1_u64..);
        let first = lines.next().map_or("", |(line, _)| line);
        if first.trim_end_matches(['\r', '\n']) != FIRST_LINE {
            return Err(unfit(Place::All, "The file does not start with the line TLOG 1."));
        }
        let mut at = first.len() as u64;
        let mut in_header = true;
        for (line, number) in lines {
            let start = at;
            at += line.len() as u64;
            let line = line.trim_end_matches(['\r', '\n']);
            if line.is_empty() {
                continue;
            }
            if in_header && line == "---" {
                in_header = false;
            } else if in_header {
                log.header(line, number, decimal)?;
            } else if line.starts_with('!') {
                log.markers += 1;
                log.first_marker.get_or_insert(Extent { at: start, len: line.len() as u64 });
            } else {
                log.row(line, number, decimal)?;
            }
        }
        if in_header {
            return Err(unfit(Place::All, "The file is cut short: it has no line `---` before its readings."));
        }
        Ok(log)
    }

    fn header(&mut self, line: &str, number: u64, decimal: Decimal) -> ReadResult<()> {
        let (key, value) = line.split_once('=').ok_or_else(|| wrong(number, "is not `name=value`"))?;
        match key {
            "ambient" => self.ambient = Some(parse_number(value, decimal).ok_or_else(|| wrong(number, "has no number"))?),
            "comment" => self.comment = Some(value.to_owned()),
            _ => self.unknown_keys += 1,
        }
        Ok(())
    }

    fn row(&mut self, line: &str, number: u64, decimal: Decimal) -> ReadResult<()> {
        let (time, temperature) = line.split_once(';').ok_or_else(|| wrong(number, "is not `time;temperature`"))?;
        let time = parse_number(time, decimal).ok_or_else(|| wrong(number, "has no time; check the decimal mark setting"))?;
        let temperature = if temperature.trim().is_empty() {
            f64::NAN // a missing cell
        } else {
            parse_number(temperature, decimal).ok_or_else(|| wrong(number, "has no temperature; check the decimal mark setting"))?
        };
        self.times.push(time);
        self.temperatures.push(temperature);
        Ok(())
    }
```

### Say what the file holds, and what you leave out

A **condition** is a named value that holds for a whole table, such as a temperature with its unit. Name everything the reader met and does not give, in `left_out`. The person then knows that the tables are not the whole file. Text from a file is cut and cleaned by the kit before the person sees it.

<!-- whole: crates/fixtures/eventfull_example_reader/src/lib.rs -->
```rust
    /// What the file holds, said before its rows are given.
    fn found(&self) -> FoundOwned {
        let column = |name: &str, unit: &str, role| ColumnOwned {
            name: name.to_owned(),
            unit: unit.to_owned(),
            role,
            kind: KindOwned::Number { stored: Stored::F64 },
        };
        let conditions = self.ambient.map(|value| ConditionOwned {
            name: "ambient temperature".to_owned(),
            value: ConditionValueOwned::Number { value, unit: "°C".to_owned() },
        });
        let part = PartOwned {
            name: "Temperatures".to_owned(),
            conditions: conditions.into_iter().collect(),
            shape: PartShapeOwned::Table {
                columns: vec![column("time", "s", Role::Independent), column("temperature", "°C", Role::Measured)],
                rows: Some(self.times.len() as u64),
            },
        };
        FoundOwned {
            parts: vec![part],
            notes: self.notes(),
            left_out: self.left_out(),
        }
    }

    fn notes(&self) -> Vec<NoteOwned> {
        let note = |level, column, text| NoteOwned { level, place: Place::Column(ColumnAt { table: 0, column }), text };
        let mut notes = Vec::new();
        if let Some(comment) = &self.comment {
            // the kit cuts and cleans the text of every note
            let text = format!("The file says: {comment}");
            notes.push(NoteOwned { level: NoteLevel::Told, place: Place::Table(0), text });
        }
        let missing = self.temperatures.iter().filter(|temperature| temperature.is_nan()).count();
        if missing > 0 {
            notes.push(note(NoteLevel::Doubtful, 1, format!("Readings without a temperature: {missing}.")));
        }
        if self.times.iter().zip(self.times.iter().skip(1)).any(|(a, b)| b <= a) {
            notes.push(note(NoteLevel::Doubtful, 0, "The times do not rise all the way.".to_owned()));
        }
        notes
    }

    fn left_out(&self) -> Vec<LeftOutOwned> {
        let mut left_out = Vec::new();
        if self.markers > 0 {
            let at = self.first_marker.filter(|_| self.markers == 1);
            left_out.push(LeftOutOwned { text: format!("Marker lines: {}.", self.markers), at });
        }
        if self.unknown_keys > 0 {
            let text = format!("Header lines with an unknown name: {}.", self.unknown_keys);
            left_out.push(LeftOutOwned { text, at: None });
        }
        left_out
    }
}

/// A finite number written with the given decimal mark.
fn parse_number(text: &str, decimal: Decimal) -> Option<f64> {
    let text = text.trim();
    let number: f64 = match decimal {
        Decimal::Comma if text.contains('.') => return None,
        Decimal::Comma => text.replacen(',', ".", 1).parse().ok()?,
        Decimal::Point | Decimal::Unknown(_) => text.parse().ok()?,
    };
    number.is_finite().then_some(number)
}

/// The error of a line: its number and what is wrong with it, never its text.
fn wrong(number: u64, what: &str) -> eventfull_reader_module::tables::JobErrorOwned {
    unfit(Place::All, format!("Line {number} {what}."))
}
```

### Test a reader

`check_readers` needs one sample file for each reader. It cuts the file short, damages its bytes, and stops the reader at every call. A reader that panics or gives more rows than fit in memory fails the test. Make your sample files in the test, and never use a file that belongs to someone else.

<!-- from: crates/fixtures/eventfull_example_reader/tests/it/reader.rs -->
```rust
#[test]
fn the_reader_keeps_the_contract() {
    check_readers(&module(), &[SAMPLE], &[]);
}

#[test]
fn the_program_keeps_the_contract() {
    check_readers_program(Path::new(env!("CARGO_BIN_EXE_thermolog_reader")), &[SAMPLE], &[]);
}
```

The binary of a reader calls `run_readers`:

<!-- from: crates/fixtures/eventfull_example_reader/src/bin/thermolog_reader.rs -->
```rust
fn main() -> ExitCode {
    eventfull_table_program::run_readers(eventfull_example_reader::module())
}
```

## Write a chart

A chart draws from tables what the charts of the app do not show. It never draws on the screen. It sends **marks** on **scales**, such as "an arrow from 0 to 1 across, at 0.5 s", and the app draws them with its own axes, fonts, and colors. So a chart of a module zooms, prints, and shows cards as every other chart does. The app always says above it which module drew it.

The example is a protocol ladder. Each frame of a table is an arrow from its sender to its receiver, and time runs down:

| `Time` in seconds | `From` | `To` |
|---|---|---|
| 0 | `host` | `arm` |
| 1 | `arm` | `host` |

A chart's crate has the same form as a step's, with `eventfull_chart_module` and `eventfull_chart_program` in place of `eventfull_step_module` and `eventfull_table_program`. This example has no settings, so it needs no other crate. A chart with settings has them as a step does.

<!-- whole: crates/fixtures/eventfull_example_chart/src/lib.rs -->
```rust
//! The example chart of the guide to modules (MOD-16): who sent which frame to whom, with time down.
#![forbid(unsafe_code)]

use eventfull_chart_module::api::{Arrows, AxisOwned, ChartInfoOwned, ChartKind, ClickOwned, MarkOwned, RequestOwned, Role};
use eventfull_chart_module::tables::{ColumnAt, InputInfoOwned, KindNeeded, Place, RoleNeeded};
use eventfull_chart_module::{
    Chart, Desk, Module, Result as ChartResult, Sent, Sheet, Work, axis, choice, is_place, layer, names_axis, need, pane, too_large, unfit,
    xy,
};

/// The most frames of a ladder: with more of them nobody can tell the arrows apart.
const FRAMES_MAX: u64 = 20_000;
/// The most peers, for the same reason.
const PEERS_MAX: usize = 24;

/// The module: its one chart.
pub fn module() -> Module {
    Module::new("org.example.ladder", "Ladder", "1.0.0", "MIT OR Apache-2.0").chart(Ladder)
}
```

### Say what the chart is

`info` is like that of a step. The `kind` is new: a **tile** is a picture of its own, and an **overlay** is layers on top of a chart that the app draws. `tracks_max` and `properties_max` say how many tracks of the timeline and how many device properties the clicks may name. This chart names none.

<!-- whole: crates/fixtures/eventfull_example_chart/src/lib.rs -->
```rust
struct Ladder;

impl Chart for Ladder {
    fn info(&self) -> ChartInfoOwned {
        ChartInfoOwned {
            id: "ladder".to_owned(),
            label: "Ladder of frames".to_owned(),
            about: "Each frame as an arrow from its sender to its receiver, time down. A frame without a time, a sender or \
                    a receiver is left out."
                .to_owned(),
            menu: "Protocols".to_owned(),
            settings: vec![],
            kind: ChartKind::Tile,
            inputs: vec![InputInfoOwned {
                label: "Frames".to_owned(),
                tables_min: 1,
                tables_max: 1,
                needs: vec![
                    need("Time", KindNeeded::Number, RoleNeeded::Independent),
                    need("From", KindNeeded::Text, RoleNeeded::Label),
                    need("To", KindNeeded::Text, RoleNeeded::Label),
                ],
            }],
            tracks_max: 0,
            properties_max: 0,
        }
    }
```

### Take the rows

The work is one asynchronous function, as in a step, and the same rules hold: wait only for the desk, and compute for a tenth of a second at most between two waits. Texts come block by block, so this chart calls `next`. It remembers the row of each frame, because a click selects that row later.

A mark needs a place. `is_place` is false for a missing, an infinite, or a very large number, and the app refuses a mark that stands there. For heights that may be missing, use `or_gap`, which leaves a gap in the line.

<!-- whole: crates/fixtures/eventfull_example_chart/src/lib.rs -->
```rust
    fn draw(&self, request: RequestOwned, mut desk: Desk) -> Work<ChartResult<Sent>> {
        Box::pin(async move {
            // the kit checked the request: one table with three columns
            let table = request.tables.into_iter().next().ok_or_else(|| unfit(Place::All, "There is no table."))?;
            if table.rows > FRAMES_MAX {
                return Err(too_large(format!("A ladder shows {FRAMES_MAX} frames at most. Filter the table first.")));
            }
            let mut frames = Frames::default();
            let mut first = 0;
            while let Some(block) = desk.next().await {
                let [times, from, to] = block.columns.as_slice() else { continue };
                let times = times.as_numbers().unwrap_or_default();
                for (at, time) in times.iter().enumerate() {
                    if let (true, Some(from), Some(to)) = (is_place(*time), from.text(at), to.text(at)) {
                        let (from, to) = (frames.peer(from)?, frames.peer(to)?);
                        frames.list.push(Frame { row: first + at as u32, time: *time, from, to });
                    }
                }
                first += times.len() as u32;
            }
            if frames.list.is_empty() {
                return Err(unfit(Place::Table(0), "No frame has a time, a sender and a receiver."));
            }
            let unit = table.columns.first().map_or("", |time| &time.column.unit);
            Ok(frames.ladder(unit))
        })
    }
}
```

### Place the marks

Each peer has a column of its own, in the order in which the peers appear.

<!-- whole: crates/fixtures/eventfull_example_chart/src/lib.rs -->
```rust
/// A frame of the table.
struct Frame {
    row: u32,
    time: f64,
    /// The places of its sender and its receiver among the peers.
    from: u32,
    to: u32,
}

/// What the ladder shows.
#[derive(Default)]
struct Frames {
    /// Each peer once, in the order they are first seen.
    peers: Vec<String>,
    list: Vec<Frame>,
}

impl Frames {
    /// The place of the peer `name`, which may be new.
    fn peer(&mut self, name: &str) -> ChartResult<u32> {
        let known = self.peers.iter().position(|peer| peer == name);
        let at = known.unwrap_or(self.peers.len());
        if at == PEERS_MAX {
            let place = Place::Column(ColumnAt { table: 0, column: 1 });
            return Err(unfit(place, format!("A ladder shows {PEERS_MAX} peers at most. Filter the table first.")));
        }
        if known.is_none() {
            self.peers.push(name.to_owned());
        }
        Ok(at as u32)
    }
```

A **sheet** collects the columns of numbers, and a mark names them. The same column can be used more than once: `times` is both ends of each arrow, and `from` is also what the card says. A mark has a **role**, such as the first series or a fault, and never a color. The app picks the color that fits its theme.

<!-- whole: crates/fixtures/eventfull_example_chart/src/lib.rs -->
```rust
    fn ladder(self, unit: &str) -> Sent {
        let mut sheet = Sheet::default();
        let times = sheet.numbers(self.list.iter().map(|frame| frame.time));
        let from = sheet.whole(self.list.iter().map(|frame| frame.from));
        let to = sheet.whole(self.list.iter().map(|frame| frame.to));
        let mark = Arrows { from_x: from, from_y: times, to_x: to, to_y: times };
        let mut arrows = layer("", MarkOwned::Arrows(mark), Role::Series(0));
        arrows.card = vec![choice("From", self.peers.clone(), from), choice("To", self.peers.clone(), to)];
        let rows = sheet.whole(self.list.iter().map(|frame| frame.row));
        arrows.click = Some(ClickOwned::Select { table: 0, rows });
        let time = AxisOwned { reversed: true, ..axis("Time", unit) };
        sheet.chart(vec![pane(xy(names_axis("", self.peers), time), vec![arrows])], &[])
    }
}
```

The click selects the row of the frame in the app's table. A click can also show a track, filter a table, or copy a line of the card. The app does what the click says, and the card tells the person what that is before they click.

A click can set a property of a device only where the person allowed it, both for charts in general and for this module. `may_set` in the request says so, and without it the request names no property. A chart that was not allowed must leave such a click out, or the app refuses the drawing. An overlay can never set anything.

### Test a chart

`check_charts` draws each chart from plain tables and awkward ones, in tiles of several sizes, and it lays each drawing out as the app does. It expects the same drawing however the rows are cut. A table without rows is one of the awkward ones: this chart refuses it with a reason, because an axis of names needs a name.

<!-- from: crates/fixtures/eventfull_example_chart/tests/it/main.rs -->
```rust
#[test]
fn the_chart_keeps_the_contract() {
    check_charts(&module(), &Given::default());
}

#[test]
fn the_program_keeps_the_contract() {
    check_charts_program(Path::new(env!("CARGO_BIN_EXE_ladder_chart")), &Given::default());
}
```

For tests of your own, `draw` gives the picture for one request. The binary of a chart calls `run_charts`:

<!-- from: crates/fixtures/eventfull_example_chart/src/bin/ladder_chart.rs -->
```rust
fn main() -> ExitCode {
    eventfull_chart_program::run_charts(eventfull_example_chart::module())
}
```

## What a module cannot do

A module is code the person did not write, so the app confines its program as far as the system can.

- It opens no file of the person. A reader gets bytes, and a step or a chart gets rows. Writing temporary files needs a permission.
- It uses no network and listens for no connection, unless the person grants network access.
- It draws nothing on the screen. It gives tables, notes, bands, and marks, and the app draws them.
- It sends no pictures, fonts, colors, links, or commands. A click on a chart does one of the few things listed above.
- It starts no other program.

Where a system cannot close the person's files to a program, the app starts the module only if the person accepts that for this module.

## Give the same bits every time

The same input gives the same bits, however the app cuts the rows into blocks. The test kit checks this. To keep it true:

- Do not read the clock or random numbers.
- Do not depend on the order of a hash map.
- Do not use threads.
- Take functions such as `exp` and `ln` from the `libm` crate, because the standard library may differ between systems.

## Limits

The app refuses a module that goes past a limit. The main ones are these.

| What | Limit |
|---|---|
| One call of the module | 10 s, or 5 s for a chart, then the app ends it |
| A picture of a chart in all | 30 s |
| Marks in a chart | 100,000 |
| Circles in a chart | 4,000 |
| Jobs that run at once | 16 |
| Steps, readers, or charts in one module | 64 |
| The text of `about` | 300 bytes |
| A name of a column, table, or condition | 255 bytes |
| A sentence for the person | 1000 bytes |
| A block of rows | 1 MiB, which the kit cuts for you |
| Bytes a reader asks for at once | 1 MiB |
| Bytes a reader asks for in all | 16 times the file, plus 16 MiB |

A panic in your code ends the module, and the app tells the person. The limits of your own, such as the largest table or file, are yours to choose and to name in the code.

## Change the settings later

The app keeps the settings a person chose as text, by the names of the fields. So these changes keep old settings working:

- Add a field at the end, with a default value.
- Add a variant at the end of an enumeration.

These changes break them, so do not make them:

- Rename, remove, or reorder a field or a variant.
- Change the type or the unit of a field.
- Narrow a range, because a stored value outside it is refused.

A field that no longer exists is dropped by name, and its text stays until the person changes the group. When you change the types, raise the wire version in `Cargo.toml`, and follow the [evolution rules of wire_weaver](https://github.com/vhrdtech/wire_weaver/tree/master/docs/evolution).
