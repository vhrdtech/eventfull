# Writing a module

A module is a separate program that adds one ability to an app built on eventfull. This guide shows how to write five kinds. Three of them work on tables:

- A **step** takes a table and settings, and gives better tables.
- A **reader** reads the file of another program, and gives tables and grids.
- A **chart** takes tables, and gives marks on scales that the app draws.

The fourth kind works on the timeline:

- A **pipeline** takes tracks, such as the pulses of a wire, and gives new tracks, such as decoded messages.

The fifth kind does something at once:

- A **call** is one act behind a menu entry, such as "Measure the selection". It takes what the person clicked, and gives one sentence.

The guide is for a programmer who knows Rust and does not know eventfull. It builds a small step first, then a small reader, a small chart, a small pipeline, and a small call. If you came for a pipeline, read the step up to "Say what the step is", and then go to "Write a pipeline" or "Write a call". All examples are in this repository, in `crates/fixtures/eventfull_example_step`, `crates/fixtures/eventfull_example_reader`, `crates/fixtures/eventfull_example_chart`, `crates/fixtures/eventfull_example_pipeline`, and `crates/fixtures/eventfull_example_call`. A test compares the code on this page with them.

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
- The **shape** is what a module says about itself: its name, its steps, readers, charts, pipelines, or calls, and its settings. The **shape file** holds it, so that the app can read it without starting the module.
- A **settings group** is one Rust struct whose fields the person can set.

## Start a new crate

A module is a library with the module in it, plus a binary of a few lines. The library can be used inside an app, and tested without a process.

```toml
[package]
name = "my_smoothing"
version = "1.0.0"
edition = "2024"
rust-version = "1.100"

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
    CONTRACT, FindingsOwned, InputInfoOwned, OutputColumnOwned, OutputOwned, PlanOwned, Relation, RequestOwned, RoleNeeded, Rows,
    StepInfoOwned,
};
use eventfull_step_module::module_api::{EntryOwned, PlaceOwned, RunsOwned};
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
        .entry(menu_entry())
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

A step ends with its **findings**: bands, marks, single figures, limits, and notes, each with its place. This step has none, so it gives the default. A step that fits bands gives each band with the error of every number. Bands of one fit are not independent: where two overlap, one is larger when the other is smaller. The app needs that for the error of a figure of both, such as the ratio of their areas. So fill `band_pairs` too:

- For a fit by `eventfull_curve`, call `band_pairs(&fit, &places)` of the kit. `places` says where each band of the fit stands in `bands` of the findings.
- For another fit, give the correlation of the areas and that of the heights, from -1 to 1. Name each pair once, the smaller place first.
- Leave out a correlation you do not know. The app then knows that it is missing. A 0 says that the two errors have nothing to do with each other.

## Offer it in the menus of the app

The app lists every step by itself. A module can also name entries for the menus where a person looks for them. The shape file holds the entries, so the app shows them without starting the module.

<!-- whole: crates/fixtures/eventfull_example_step/src/lib.rs -->
```rust
/// The entry in the menu of a table and in that of the modules.
fn menu_entry() -> EntryOwned {
    EntryOwned {
        id: "smooth".to_owned(),
        label: "Smooth with a running mean".to_owned(),
        help: "Averages the rows around each row of a column, and keeps what it took away.".to_owned(),
        places: vec![PlaceOwned::Table { columns: vec![] }, PlaceOwned::Modules],
        group: 0,
        runs: RunsOwned::Work {
            contract: CONTRACT.id.to_owned(),
            name: "running-mean".to_owned(),
        },
    }
}
```

`places` says where the entry stands, in one place or in several:

| Place | The entry stands in |
|---|---|
| `Modules` | the app's menu of modules |
| `Lane { fits }` | the menu of a lane whose track fits |
| `Selection { fits }` | the menu of what is selected in such a lane |
| `Table { columns }` | the menu of a table that has all these columns, each with its name and unit |
| `Device { api, wire }` | the menu of a device that serves this API, on the same wire line |

An empty list fits everything. The entry above stands on every table, because the person picks the column later. A track fits by its kind, and then by the types of its items or by the elements of its samples. This is only a hint for the menu. The check of your step or pipeline still decides what it takes.

`runs` says what happens when the person chooses the entry:

- `Work` starts a step, a reader, an export, or a pipeline of this module. `name` is its id, and `contract` is a contract that the module serves.
- `Host` asks the app for one of its own commands. The documentation of the app says which commands a module may name and what their arguments are. The app checks the arguments, and refuses a command that is not for modules.
- `Call` calls the module, which does one thing and answers with a sentence. "Write a call" shows how.
- `Panel` opens a panel of the module. No app has panels yet, so such an entry is listed as not available.

A `Call` states an `effect`: it reads, edits, sends something out, or destroys something. This is your word, and the app cannot check it. So an app never allows anything because of it. It only asks the person more often: before each call that sends something out, destroys something, or has an effect that the app does not know.

An older app leaves out a place it does not know, and keeps the entry in the other places. It turns the whole entry off, with the reason, if it knows none of the places or does not know what the entry runs. An entry has no icon, no shortcut, and no conditions of its own.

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

A reader turns the file of another program into tables and recordings. It never opens the file: it asks the app for bytes at an offset. The example reads a format made up for this guide, a temperature log:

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

A reader's crate has the same form as a step's, with `eventfull_reader_module` in place of `eventfull_step_module`, and without `exact_units`. A reader of recordings needs more: see [Set up the crate](#set-up-the-crate).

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

The work asks for bytes, says what the file holds, and then gives rows. `desk.all` takes a small file whole; for a large one, use `desk.bytes` and read it in pieces. `choose` says what the file holds, once, before any row is given, and gives what the person wants of it: `parts` for tables and `recordings`. This reader has one table, so it need not look. Many small reads in a row cost few calls: the kit reads ahead.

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
            ..FoundOwned::default()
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

### Read a recording

A **recording** is a set of tracks of samples or items that share a clock, such as a sound file or a capture of a bus. The app stores each recording as a **run** of its project and shows its tracks on the timeline. A reader can give recordings, tables, or both from one file.

A **track** holds one thing over time. There are three kinds:

- A **series** has samples at a fixed rate, such as the two channels of a sound file. You give the numbers, and the app computes the time of each.
- An **events** track has items, each with a time of its own, such as the messages of a bus or the notes of a person.
- A **bank** has digital signals, each with its changes, such as the lines of a logic analyser. [Write digital signals](#write-digital-signals) tells how.

The code of this section is from a reader of takes, a format made up for tests. A take has 16-bit samples at a fixed rate, notes with a time, and marks where samples were lost. The part that finds the takes in the file reads bytes as [the reader of tables](#write-a-reader) does, so it is not repeated here. You find the whole file at the path above each block, in the repository of eventfull.

#### Set up the crate

A reader of recordings needs three more crates than a reader of tables:

```toml
# the items are saved in the person's project, so their wire line is stable
[package.metadata.wire_weaver]
wire = "w1.0"

[dependencies]
eventfull_reader_module = { git = "https://github.com/vhrdtech/eventfull" }
eventfull_table_program = { git = "https://github.com/vhrdtech/eventfull" }
# the clock of a recording
eventfull_time = { git = "https://github.com/vhrdtech/eventfull", features = ["std"] }
exact_units = { git = "https://github.com/romixlab/exact_units", default-features = false, features = ["std", "shrink_wrap", "counting"] }
shrink_wrap = { git = "https://github.com/romixlab/shrink_wrap", default-features = false, features = ["std"] }
ww_api = { git = "https://github.com/vhrdtech/wire_weaver", default-features = false, features = ["std"] }
# the definition of a track
ww_tape = { git = "https://github.com/vhrdtech/ww_tape", default-features = false, features = ["std"] }

[dev-dependencies]
eventfull_table_host = { git = "https://github.com/vhrdtech/eventfull" }
eventfull_table_testkit = { git = "https://github.com/vhrdtech/eventfull" }
```

Set the wire version to `w1.0` or later. The types of your items are saved in the project, and a project takes no items of a `w0` version: the import fails.

These are the names that the code below uses:

<!-- from: crates/fixtures/eventfull_takes_trial/src/takes.rs -->
```rust
use eventfull_reader_module::api::{
    Amount, FileHeadOwned, FoundClockOwned, FoundOwned, FoundTrackOwned, LeftOutOwned, PartOwned, PartShapeOwned, ReaderInfoOwned,
    RecordingOwned, RequestOwned, RestOwned, Short, SignatureOwned, Sure,
};
use eventfull_reader_module::tables::{CellsOwned, ColumnOwned, KindOwned, Place, Role, Stored, ValuesOwned};
use eventfull_reader_module::{
    Desk, Group, Item as _, Module, Reader, Recording, Result as ReadResult, Work, definition, items, settings, unfit,
};
use eventfull_time::{ClockDefOwned, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::{Micros, Nanos};
use shrink_wrap::prelude::*;
use ww_tape::samples::Scalar;
use ww_tape::{
    ClockNum, ElementDesc, Ends, EventsDef, GridDefOwned, ItemsOwned, Magnitude, MagnitudeOf, Ratio64, TrackDefOwned, TrackKey,
    TrackKindOwned, TrackNum, TrackRepeat,
};
```

#### Name the tracks and the item types

Give each track a number that is unique within its recording. You use it again when you write. An item type is one struct, and `items!` makes it usable. [Define the items](#define-the-items) says how such a type may change later.

<!-- from: crates/fixtures/eventfull_takes_trial/src/takes.rs -->
```rust
/// The track of the samples.
pub const SOUND: TrackNum = TrackNum::new(1);
/// The track of the notes.
pub const NOTES: TrackNum = TrackNum::new(2);

/// What was noted during a take.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Note {
    /// A number.
    pub value: u32,
}

items!(Note);
```

A reader of samples alone needs no item type and no `items!`.

#### Say what the file holds

A recording is said in `recordings` of what the file holds, before anything of it is written. The person sees this list and chooses from it.

<!-- from: crates/fixtures/eventfull_takes_trial/src/takes.rs -->
```rust
/// Take `n`: its samples, whose number the file states, and its notes, over a clock of nanoseconds.
pub fn recording(n: u8, channels: u32, period: Nanos<u64>, samples: u64) -> ReadResult<RecordingOwned> {
    let clock = ClockDefOwned {
        key: ClockKey(1),
        origin: ClockOrigin::RunStart,
        rate: Rate::new(Magnitude::pow10(9)),
        resolution: MagnitudeOf::new(Magnitude::pow10(-9)),
        label: "take".to_owned(),
    };
    let grid = GridDefOwned {
        channels: UNib32(channels),
        period: Ratio64::new(period.get(), 1).ok_or_else(|| unfit(Place::All, "The samples have no rate."))?,
        scale: Magnitude::ONE,
        summaries: None,
        media: None,
        axes: vec![],
    };
    let element = ElementDesc::of_scalar(Scalar::I16, 1);
    let sound = track(SOUND, "Sound", ItemsOwned::Numbers { element, unit: None }, TrackKindOwned::Series(grid));
    let notes = EventsDef { ends: Ends::Instants, flags: false };
    let notes = track(NOTES, "Notes", ItemsOwned::ShrinkWrap(Note::ty().reference()), TrackKindOwned::Events(notes));
    Ok(RecordingOwned {
        name: format!("Take {n}"),
        conditions: vec![],
        start: None,
        about: None,
        clocks: vec![FoundClockOwned { number: ClockNum::new(1), clock }],
        bundles: vec![definition::<Note>()],
        tracks: vec![
            FoundTrackOwned { def: sound, amount: Some(Amount::Stated(samples)) },
            FoundTrackOwned { def: notes, amount: None },
        ],
    })
}
```

<!-- from: crates/fixtures/eventfull_takes_trial/src/takes.rs -->
```rust
fn track(number: TrackNum, label: &str, items: ItemsOwned, kind: TrackKindOwned) -> TrackDefOwned {
    TrackDefOwned {
        number,
        key: TrackKey::new(number.get().into()),
        clock: ClockNum::new(1),
        dimensions: vec![],
        items,
        label: label.to_owned(),
        repeat: TrackRepeat::Stream,
        kind,
        owner: [0; 32],
        relations: vec![],
        defined_twice: false,
    }
}
```

The parts of this code are:

- **The clock** says what one **tick** is, the unit in which times are counted. Here the rate is 10⁹ ticks per second, so a tick is 1 ns. `ClockOrigin::RunStart` means that tick 0 is the start of the recording. Say the date and time of that start in `start`, where the file has it.
- **The grid** belongs to a series. `channels` is the count of numbers in one sample, and `period` is the count of ticks between two samples. It is a fraction, so 44.1 kHz is exact: the period is 10⁹/44100 ticks.
- **The element** is the type of one number in the file. Give the numbers as they are stored, and do not convert them to floating point.
- **The bundles** hold the definitions of your item types. Add `definition::<T>()` once for each type that a track of this recording holds.
- **The key** of a track tells the app which tracks of two recordings are the same thing. Keep it the same for the same thing in every file, and in later versions of your reader.
- **The amount** says how many samples or items the track has, lost ones included. `Amount::Stated` is a number that the file itself says, and the app holds you to it. Take `Amount::About` for a guess, and `None` where nothing is known.
- **The owner** is the recording itself, which the zeros stand for.

#### Give the recordings that are wanted

`desk.choose` returns what the person wants. Give the rows of all tables first. Then open the recordings in the order of `wanted`, and finish each before you open the next one:

<!-- from: crates/fixtures/eventfull_takes_trial/src/takes.rs -->
```rust
            let mut rest = RestOwned::default();
            for recording in &wanted.recordings {
                let take = takes.get(usize::from(recording.recording));
                let take = take.ok_or_else(|| unfit(Place::All, "The take is not there."))?;
                let mut out = desk.open(recording).await?;
                let written = write(&mut out, take, batch).await?;
                out.finish().await?;
                if written < take.samples && recording.tracks.contains(&SOUND) {
                    let text = format!("Take {} ends {} samples too early.", recording.recording + 1, take.samples - written);
                    rest.short.push(Short {
                        recording: recording.recording,
                        track: SOUND,
                        left_out: rest.left_out.len() as u16,
                    });
                    rest.left_out.push(LeftOutOwned { text, at: None });
                }
            }
            Ok(rest)
```

This code also shows what to do with a file that ends too early. The good part is still useful, so the reader gives it. It then adds a sentence for the person to `left_out`, and names the track that it is about in `short`. A track with fewer samples than stated and no entry in `short` is a fault of the module, and the import fails.

#### Write samples and items

Write samples and items as they come out of the file, in pieces of any size, and the tracks in any order:

<!-- from: crates/fixtures/eventfull_takes_trial/src/takes.rs -->
```rust
/// Writes the pieces of a take as they lie in the file, up to where it is cut short. The number of its samples.
async fn write(out: &mut Recording<'_>, take: &Pieces, batch: u64) -> ReadResult<u64> {
    let (mut at, mut written) = (take.at, 0);
    let mut signals = Logic::default();
    while at + PIECE_LEN <= take.end {
        let head = out.bytes(at, PIECE_LEN).await?;
        let (letter, number) = head.split_first_chunk().map_or((0, 0), |([letter], number)| (*letter, four(number)));
        at += PIECE_LEN;
        if matches!(letter, b'S' | b'L') && written + number > take.samples {
            return Err(unfit(Place::All, format!("The take has more samples than it states, at byte {at}.")));
        }
        match letter {
            b'S' => {
                written += write_samples(out, take, (at, number), batch).await?;
                at += number * take.channels * 2;
            }
            b'L' => {
                out.gap(SOUND, number).await?;
                written += number;
            }
            b'M' => out.gap(NOTES, number).await?,
            b'N' if at + 8 <= take.end => {
                let time = out.bytes(at, 8).await?;
                let time = Tick(i64::from_le_bytes(time.first_chunk().copied().unwrap_or_default()));
                let value = u32::try_from(number).unwrap_or(u32::MAX);
                out.items(NOTES, &[(time, Note { value })]).await?;
                at += 8;
            }
            b'N' => break,
            b'C' | b'X' | b'A' | b'B' if take.has_signals => {
                let len = Logic::len(letter);
                if at + len > take.end {
                    break;
                }
                let bytes = out.bytes(at, len).await?;
                signals.write(out, letter, number as u32, &bytes).await?;
                at += len;
            }
            _ => return Err(unfit(Place::All, format!("The file is damaged at byte {at}."))),
        }
    }
    Ok(written)
}

/// Writes the `number` samples that lie from byte `at` on, `batch` of them at a time. How many of them the file has.
async fn write_samples(out: &mut Recording<'_>, take: &Pieces, (at, number): (u64, u64), batch: u64) -> ReadResult<u64> {
    let sample = take.channels * 2;
    let there = number.min((take.end - at) / sample);
    for from in (0..there).step_by(usize::try_from(batch).unwrap_or(usize::MAX)) {
        let bytes = out.bytes(at + from * sample, (there - from).min(batch) * sample).await?;
        let values: Vec<i16> = bytes.as_chunks().0.iter().map(|two| i16::from_le_bytes(*two)).collect();
        out.samples(SOUND, &values).await?;
    }
    Ok(there)
}
```

- **Bytes come from `out.bytes`** while a recording is open. It is the same as `desk.bytes`. Small reads in a row are read ahead, so a header of 5 bytes costs no call of the app.
- **Samples are interleaved.** A stereo sample is two numbers, left and right. One call takes whole samples only.
- **Say what is lost with `gap`.** The samples after it keep their time, so you never compute one. Items of an unknown number are no gap: name them in `left_out`.
- **`start_samples` sets a time.** Use it for a track that does not start at tick 0, or for a pause that the file tells the length of.
- **Items never go back in time.** The time of an item is that of the one before it, or later. Sort the items of a file that keeps them in another order.
- **What nobody wants is dropped.** Ask `out.wants(track)` first where a track costs work to decode.
- **You never wait for room.** The kit rests while the app is busy. A decoder that works long without writing calls `out.rest`.

The app shows nothing of a file before all of it came. Where a recording fails or the person stops, it takes back those before it too. A module that promises more and then sends nothing for 10 seconds is ended.

One job at a time reads recordings. A write that is wrong ends the job with a sentence that names the track and the item.

#### Write digital signals

A logic analyser or a simulator records many digital signals at once. They lie in one track, a **bank**, and the app shows each signal on a line of its own. The definition of the track says how many wires each signal has, which levels a wire takes, and the names of the signals:

<!-- from: crates/fixtures/eventfull_takes_trial/src/logic.rs -->
```rust
/// The track of the digital signals of a take. Nobody knows how many changes it has before all of them are read.
#[must_use]
pub fn bank() -> FoundTrackOwned {
    let signal = |(_, width, alphabet): (&str, u32, Alphabet)| SignalDefOwned {
        width: UNib32(width),
        levels: if alphabet == Alphabet::Two {
            SignalLevels::Two
        } else {
            SignalLevels::Four
        },
        type_name: String::new(),
        value_names: UNib32(0),
    };
    let name = |(signal, (name, ..)): (u32, (&str, u32, Alphabet))| SignalNameOwned {
        signal: UNib32(signal),
        scope: UNib32(1),
        name: name.to_owned(),
        range: None,
    };
    let signals = LevelsDefOwned {
        signals: SIGNALS.into_iter().map(signal).collect(),
        scopes: vec![ScopeDefOwned { parent: UNib32(0), name: "take".to_owned(), kind: String::new() }],
        names: (0..).zip(SIGNALS).map(name).collect(),
        value_names: vec![],
        early: 0,
    };
    let def = track(BITS, "Signals", ItemsOwned::RawBytes, TrackKindOwned::Levels(signals));
    FoundTrackOwned { def, amount: None }
}
```

`SIGNALS` lists the name of each signal, its wires and their levels. The number of a signal is its place in `signals`. A scope is a part of the design, such as a module, and scopes can lie in each other. Two names can have the same signal, so a signal that appears under two names in the file is written once. Where the signals were sampled at a fixed rate, set `early` to the time between two samples in ticks: a change then happened up to that much before its tick.

The reader of takes writes the pieces of its signals like this. `check` refuses a signal, a level or a time that only a damaged file has:

<!-- from: crates/fixtures/eventfull_takes_trial/src/logic.rs -->
```rust
    /// Writes a piece of which `bytes` are behind the number.
    pub async fn write(&mut self, out: &mut Recording<'_>, letter: u8, signal: u32, bytes: &[u8]) -> ReadResult<()> {
        let eight = |at: usize| bytes.get(at..).and_then(|rest| rest.first_chunk().copied()).unwrap_or_default();
        let at = Tick(i64::from_le_bytes(eight(0)));
        match letter {
            b'C' => {
                let (value, other) = ([u64::from_le_bytes(eight(8))], [u64::from_le_bytes(eight(16))]);
                let level = Levels { value: &value, other: Some(&other), strength: None };
                self.check(signal, at, Some(level))?;
                out.change(BITS, signal, at, level).await
            }
            b'X' => {
                self.check(signal, at, None)?;
                out.lose(BITS, signal, at, GapCause::Damaged).await
            }
            b'A' => {
                self.complete = self.complete.max(Some(at));
                out.advance(BITS, at).await
            }
            _ => {
                // the signals are known up to the last thing that any of them did
                let end = self.last.values().max().and_then(|last| last.0.checked_add(1)).map(Tick);
                self.complete = self.complete.max(end);
                out.gap(BITS, signal.into()).await
            }
        }
    }
```

- **`change` says a new level.** A signal is unknown before its first change. `Levels::of_bits` takes the bits of a level in words of 64, wire 0 in the lowest bit. Levels such as Z and X need the other planes of `Levels`.
- **The changes of one signal go forward in time.** Those of different signals can come in any order, so a file that lists one signal after the other needs no sorting.
- **`advance` says that everything before a time is written.** Changes wait in the module until then, because another signal can still change earlier. Call it as often as the time of the file moves on. More than 64 MiB of waiting changes end the job.
- **Call `advance` once more at the end,** with the time at which the file ends. The last levels hold up to there.
- **`lose` says that one signal is unknown from a time on,** and `gap` says it of all signals. Each signal is unknown until its next change.
- **A design with very many signals needs several banks.** The definition of a track has at most 1 MiB, which is enough for about 40 000 signals with short names.

#### What a first reader of recordings gets wrong

- **The wire version is `w0.0`.** A project then keeps none of your items. The test kit says so. Set `w1.0`.
- **The number stated is that of single numbers.** A stereo file of 1000 samples has 2000 numbers. State 1000.
- **`finish` is forgotten.** Each recording that you open needs it, also an empty one.
- **A lost part is left out in silence.** Everything after it then moves to an earlier time. Call `gap`.
- **A bank never advances.** The changes then wait in the module, and a large file ends the job. Call `advance`.
- **A whole file is read into memory.** Read and write in pieces, so that a file of many gigabytes needs no more memory than a small one.
- **Times are added up in floating point.** The error grows over a long file. Let the app compute the times of samples, and compute those of items from whole numbers.

### Test a reader

The test kit reads each sample file whole, then cuts it short, damages its bytes, and stops the reader at every call. A reader that panics or gives more rows than fit in memory fails the test. Give one sample file for each reader. Make these files in the test, and never use a file that belongs to someone else.

A reader of tables goes through `check_readers`:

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

A reader of recordings goes through `check_recordings`, which checks its tables too. It takes the function `attach` of your module, by which the samples and items travel:

<!-- from: crates/fixtures/eventfull_table_trial/tests/it/takes/honest.rs -->
```rust
#[test]
fn the_reader_of_takes_keeps_the_contract() {
    let module = takes();
    let link = FeedLink::in_app(|request, carrier| module.attach(request, carrier));
    let file = short();
    check_recordings(&module, link, &[Sample { reader: "takes", name: "a.take", bytes: &file }], &[]);
}
```

Beside what `check_readers` does, it compares each recording bit for bit:

- In frames and blocks of other sizes, written on a thread of its own and in turns with the module
- Alone, and with one track alone, as among the others

It also refuses recordings as an app does that has no room, and asks for two jobs at once. A track with fewer samples than stated has to be in `short`, and each item has to read as its type.

Keep the sample file short, a few hundred bytes, because it is read again for each byte that is damaged. Put a gap, an empty recording, and every kind of track in it. Add a second file of some hundred kilobytes, so that the feed has to wait for room.

`check_readers_program` checks tables and recordings of a program:

<!-- from: crates/fixtures/eventfull_table_trial/tests/it/takes/honest.rs -->
```rust
#[test]
fn a_program_of_recordings_keeps_the_contract() {
    check_readers_program(Path::new(PROGRAM), &[sample(&short())], &[]);
}
```

These tests say that a reader keeps the contract. They do not say that it reads the right numbers. Test that with `read_whole`, which gives what came as lists:

<!-- from: crates/fixtures/eventfull_table_trial/tests/it/takes/honest.rs -->
```rust
/// A file that ends too early gives what is there, and says what is not.
#[test]
fn a_file_cut_short_gives_its_good_part() {
    let module = takes();
    let link = FeedLink::in_app(|request, carrier| module.attach(request, carrier));
    let file = takes_file(
        &[],
        &[Take {
            channels: 1,
            period: Micros::new(10),
            pieces: vec![Piece::Samples(samples(9, 1))],
        }],
    );
    let read = |bytes: &[u8]| {
        let settings = vec![value(&TakesSettings::default()).unwrap()];
        read_whole(&module, &link, &module.readers().readers[0], "a.take", bytes, settings).unwrap()
    };
    let cut = read(&file[..file.len() - 5]);
    assert_eq!(cut.recordings[&0].tracks[&SOUND].samples[0].values.get::<i16>().unwrap(), &samples(9, 1)[..6]);
    assert_eq!(cut.rest.left_out[0].text, "Take 1 ends 3 samples too early.");
    assert_eq!((cut.rest.short.len(), cut.rest.short[0].track), (1, SOUND));
    assert_eq!(read(&file).rest.short, []);
}
```

In a list, samples without a break are one **stretch**, with the number and the time of its first sample. So the test does not depend on the pieces in which you wrote them. For a reader of tables, `read_all` gives the rows.

The test kit also builds for `wasm32-unknown-unknown`. An app in a browser runs a reader as part of itself, so test there too if your reader is meant for one.

#### The program

The binary of a reader calls `run_readers`. It is the same for tables and for recordings:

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

## Write a pipeline

A pipeline takes tracks and gives tracks. A **track** is a row of things in order of time, recorded or live. It holds one of two kinds:

- An **item** has a start, an end, and a value of one type, such as a pulse or a decoded message.
- A **sample** is a number, or a few numbers, at a fixed distance in time from the one before it, such as a voltage.

A decoder is a pipeline, and so is a level detector. The example module has three pipelines. We build the first one in full, and show what is new in the other two:

- `bursts` takes items. It joins pulses with short pauses into bursts.
- `level` takes samples. It gives the mean power of a radio signal.
- `names` has a text as its setting. It names pulses by rules that the person writes.

With a longest pause of 100 µs, `bursts` turns four pulses into two bursts:

| Pulses, start to end | Bursts, start to end | `pulses` |
|---|---|---|
| 0 to 10 µs, 50 to 60 µs, 100 to 110 µs | 0 to 110 µs | 3 |
| 1000 to 1010 µs | 1000 to 1010 µs | 1 |

The kit calls your code with the next items or samples whenever there are some. Each such portion is a **batch**. The same code runs over a recording at full speed and over a track that is still being recorded, inside the app and as a program.

### Start the crate of a pipeline

The crate has the same form as that of a step, with other kits:

```toml
# the items are saved in the person's project, so their wire line is stable
[package.metadata.wire_weaver]
wire = "w1.0"

[dependencies]
eventfull_pipeline = { git = "https://github.com/vhrdtech/eventfull" }
eventfull_pipeline_program = { git = "https://github.com/vhrdtech/eventfull" }
# for the second program of the tests
eventfull_program_testkit = { git = "https://github.com/vhrdtech/eventfull" }
eventfull_time = { git = "https://github.com/vhrdtech/eventfull", features = ["std"] }
exact_units = { git = "https://github.com/romixlab/exact_units", default-features = false, features = ["std", "shrink_wrap", "counting"] }
shrink_wrap = { git = "https://github.com/romixlab/shrink_wrap", default-features = false, features = ["std"] }
ww_api = { git = "https://github.com/vhrdtech/wire_weaver", default-features = false, features = ["std"] }
# the rate and the type of samples
ww_tape = { git = "https://github.com/vhrdtech/ww_tape", default-features = false, features = ["std"] }

[dev-dependencies]
eventfull_pipeline_testkit = { git = "https://github.com/vhrdtech/eventfull" }
```

The **wire version** says which form the bytes of your types have. The app writes the items into the project of the person, who may open it years later without your module. So a pipeline needs a stable version, `w1.0` or later. A version that starts with `w0` promises nothing, and is not for saved items.

### Define the items

Each item type is one struct. `items!` makes the types of a file usable as items, and adds their definitions to the module. The app can then show the fields of a type it has never seen.

<!-- whole: crates/fixtures/eventfull_example_pipeline/src/bursts.rs -->
```rust
//! Items in, items out: pulses with short pauses are one burst.

use eventfull_pipeline::{Events, Gap, Group, Info, Look, Outputs, Pipeline, Port, Result, Tracks, items};
use eventfull_time::{Tick, Ticks};
use exact_units::Micros;
use shrink_wrap::prelude::*;

/// A pulse, from its rising edge to its falling edge.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Pulse {
    /// Its height, in steps of the converter.
    pub height: u16,
}

/// Pulses with short pauses between them.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Burst {
    /// How many pulses.
    pub pulses: u32,
    /// The height of the highest, in steps of the converter.
    pub height: u16,
}

/// The time between two bursts.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Pause {
    /// The number of the burst before it, counted from 0.
    pub after: u32,
}

items!(Pulse, Burst, Pause);
```

A saved type follows the rules of the section "Change the settings later": add fields only at the end, with a default value, and raise the wire version. Never rename, remove, or retype a field.

An item that holds a text or a list has two types: `Named<'i>`, which borrows the text, and its twin `NamedOwned`, which owns it. The twin is the item. The section "Take a text as a setting" shows both.

The settings are a group, as in a step:

<!-- whole: crates/fixtures/eventfull_example_pipeline/src/bursts.rs -->
```rust
/// Which pulses are one burst.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct BurstSettings {
    /// The longest pause within a burst.
    pub pause_max: Micros<u32>,
}

impl Default for BurstSettings {
    fn default() -> Self {
        Self { pause_max: Micros::new(100) }
    }
}

impl Group for BurstSettings {
    const ID: &'static str = "org.example.pipelines.bursts";
    const LABEL: &'static str = "Bursts";
    const MODEL: &'static [u8] = ww_api::type_bundle!(crate::BurstSettings);
}
```

### Say what goes in and what comes out

`info` names the inputs and the outputs, each with a short name for the file and a label for the person. A **port** is the place of an input or an output in that list. The first input is `Port(0)`, and so is the first output.

An output of items has a **look**, which says how the app shows an item. A look is data, so it is saved beside the items and works without your module. In its texts, `{pulses}` stands for the field `pulses`. The second output here is `optional`: the person can turn it on, and it starts turned off.

<!-- whole: crates/fixtures/eventfull_example_pipeline/src/bursts.rs -->
```rust
/// The outputs, in the order of [Bursts::info].
const BURSTS: Port = Port(0);
const PAUSES: Port = Port(1);

/// Joins pulses into bursts.
pub struct Bursts {
    pause_max: Ticks,
    /// The burst that may still go on: its start, its end so far and what it is
    open: Option<(Tick, Tick, Burst)>,
    /// The end of the burst before
    last: Option<Tick>,
    count: u32,
}

impl Pipeline for Bursts {
    type Settings = BurstSettings;

    fn info() -> Info {
        Info::new("bursts", "Bursts", "Joins pulses with short pauses.")
            .menu("Examples")
            .takes::<Pulse>("pulses", "Pulses")
            .gives::<Burst>("bursts", "Bursts", Look::line("{pulses} pulses").label("{pulses}"))
            .gives::<Pause>("pauses", "Pauses", Look::line("after burst {after}"))
            .optional(false)
    }
```

This pipeline has no function `plan`, because each output of items gets one track by itself. The next example needs one.

### Take the settings to ticks

`start` makes the work ready. Times in a pipeline are **ticks**, the steps of the clock of a track. One tick can be 1 ns in one recording and 10 ns in another. So never assume a length: `ticks` turns a time with a unit into ticks of the track.

<!-- whole: crates/fixtures/eventfull_example_pipeline/src/bursts.rs -->
```rust
    fn start(settings: BurstSettings, tracks: &Tracks) -> Result<Self> {
        Ok(Self {
            pause_max: tracks.first(Port(0))?.ticks(settings.pause_max)?,
            open: None,
            last: None,
            count: 0,
        })
    }
```

### Take the items

`events` gets the next items of one input. `read` gives them as your type. An item that does not read as that type is counted and left out, and the app shows the count.

`out.put` gives an item at a time or over a span of time. The items of one output must start in order. An item may end after the next one starts.

<!-- whole: crates/fixtures/eventfull_example_pipeline/src/bursts.rs -->
```rust
    fn events(&mut self, _from: Port, items: Events<'_>, out: &mut Outputs) -> Result<()> {
        for item in items.read::<Pulse>() {
            match &mut self.open {
                Some((_, end, burst)) if item.start.0.saturating_sub(end.0) <= self.pause_max.0 => {
                    *end = item.end.max(*end);
                    burst.pulses = burst.pulses.saturating_add(1);
                    burst.height = burst.height.max(item.value.height);
                }
                _ => {
                    self.close(out)?;
                    self.open = Some((item.start, item.end, Burst { pulses: 1, height: item.value.height }));
                }
            }
        }
        if let Some((start, ..)) = self.open {
            // this burst is still to come, and the pause before it
            out.hold(BURSTS, start)?;
            out.hold(PAUSES, self.last.unwrap_or(start))?;
        }
        Ok(())
    }
```

The end of this function matters most. A burst that is still open will be put later, but it started earlier. After each batch the kit tells the app that the outputs are **complete** up to where the inputs are, so that a live view and the next pipeline can go on. `out.hold` keeps that back: it says that an item from this time on is still to come. The hold ends when such an item is put, or when you call `out.release`.

Without the hold, the late item ends the job with this error:

```text
The module is faulty: an item of `Bursts` starts at tick 50000, after the output was complete up to 90000. `Outputs::hold` says that an item is still to come.
```

You may not see this error with a short recording, because it can fit into one batch. The test kit cuts the batches small, so it finds a missing hold.

### Close what is open at a gap and at the end

A **gap** is a place where something is missing: items or samples were lost, the time of samples makes a step because the recording paused, or another recording begins. The kit calls `gap` there. A pause between items is no gap, because items may come at any time. Nobody knows what happened in a gap, so do not join things across it. This pipeline closes the open burst and gives no pause.

`finish` is called once, when the inputs are over. Put there what is still open, or the last burst is lost. A job that the person stops ends without it, and keeps what was put before.

Two cases need care on a live track:

- **The track goes quiet.** The kit calls your code only when something comes. The last burst stays open until the next pulse, a gap, or the end.
- **The module crashes.** The app starts it again after the last items it worked off. Your pipeline begins anew with `start`, without a call of `gap`. What was open is lost, and a counter such as `after` begins at 0 again.

<!-- whole: crates/fixtures/eventfull_example_pipeline/src/bursts.rs -->
```rust
    fn gap(&mut self, _gap: Gap, out: &mut Outputs) -> Result<()> {
        self.close(out)?;
        // nobody knows how long the pause is
        self.last = None;
        out.release(PAUSES)
    }

    fn finish(mut self, out: &mut Outputs) -> Result<()> {
        self.close(out)
    }
}

impl Bursts {
    fn close(&mut self, out: &mut Outputs) -> Result<()> {
        let Some((start, end, burst)) = self.open.take() else {
            return Ok(());
        };
        if let Some(last) = self.last {
            out.put(PAUSES, last..start, &Pause { after: self.count.saturating_sub(1) })?;
        }
        out.put(BURSTS, start..end, &burst)?;
        self.last = Some(end);
        self.count = self.count.saturating_add(1);
        Ok(())
    }
}
```

### Put the pipelines into a module

A module can have several pipelines. Each brings its own settings group.

<!-- from: crates/fixtures/eventfull_example_pipeline/src/lib.rs -->
```rust
/// The module: its pipelines and their settings.
pub fn module() -> Module {
    Module::new("org.example.pipelines", "Example pipelines", "1.0.0", "MIT OR Apache-2.0")
        .pipeline::<Bursts>()
        .pipeline::<Level>()
        .pipeline::<Names>()
}
```

The program calls `run`:

<!-- from: crates/fixtures/eventfull_example_pipeline/src/bin/example_pipeline.rs -->
```rust
fn main() -> ExitCode {
    eventfull_pipeline_program::run(eventfull_example_pipeline::module())
}
```

One program runs one job at a time. The app starts the program once for each job, so a crash costs one result and no other.

### Plan an output of samples

The pipeline `level` takes **IQ** samples, the pairs of numbers that a radio receiver gives, and takes the mean power over windows of a fixed number of samples. It declares its input with `takes_samples` and its output with `gives_samples`.

The type and the rate of samples follow from the input and the settings. So `plan` must say them, and it runs before anything starts. It is also the place to refuse a track, with a sentence that the person reads.

<!-- from: crates/fixtures/eventfull_example_pipeline/src/level.rs -->
```rust
    fn plan(settings: &LevelSettings, tracks: &Tracks, plan: &mut Planning) -> Result<()> {
        let iq = tracks.first(IQ)?;
        if iq.shape()?.element != ElementDesc::of_scalar(Scalar::I16, 2) {
            return Err(iq.refuse("The level is made of IQ of 16 bits only."));
        }
        // one level per window: the period is exact, whatever the rate
        let (ticks, samples) = iq.period()?.parts();
        let ticks = ticks.checked_mul(settings.window.get().into());
        let period = ticks.and_then(|ticks| Ratio64::new(ticks, samples));
        let period = period.ok_or_else(|| iq.refuse("The window is too long for this rate."))?;
        plan.samples::<f32>(LEVEL, 1, period, None)
    }
```

`iq.period()` is the exact number of ticks between two samples, as a fraction. Multiply that fraction, and do not go through a floating-point rate. A rounded period drifts away from the signal over a long recording.

### Cut samples into windows

A mean, a filter, or a Fourier transform needs a fixed number of samples at once. A batch has any number of them, so a window can begin in one batch and end in the next. `Windows::new(len, step)` takes care of that. It gives windows of `len` samples, each `step` samples after the one before. A `step` smaller than `len` makes them overlap.

<!-- from: crates/fixtures/eventfull_example_pipeline/src/level.rs -->
```rust
    fn start(settings: LevelSettings, _tracks: &Tracks) -> Result<Self> {
        let window = settings.window.get();
        Ok(Self {
            windows: Windows::new(window, window)?,
            gate: Gate { threshold: settings.threshold, above: None, until: None },
        })
    }

    fn samples(&mut self, _from: Port, iq: Samples<'_>, out: &mut Outputs) -> Result<()> {
        for window in self.windows.over(&iq)? {
            let level = power(window.values);
            out.sample(LEVEL, window.start, level)?;
            self.gate.level(&window, level, out)?;
        }
        // an item may still begin at the start of what is open
        let above = self.gate.above.map(|(start, _)| start);
        match above.or(self.windows.open()) {
            Some(open) => out.hold(ABOVE, open),
            None => out.release(ABOVE),
        }
    }

    fn gap(&mut self, _gap: Gap, out: &mut Outputs) -> Result<()> {
        self.windows.clear();
        self.gate.end(None, out)?;
        out.release(ABOVE)
    }
```

Each window has its `start`, its `end`, and its `values`. The first sample you put after the start or after a gap sets the time of the output. Each later one must follow at the planned distance, or the job ends with an error.

`windows.open()` is the start of the oldest window that is not full yet. An item can still begin there, so it goes into `hold`. Where nothing is open, `release` takes the last hold back. Without that call the output would stay incomplete from there on, and a live view would wait. After a gap the windows begin anew by themselves. The call of `clear` in `gap` also makes `open` forget the time before the gap.

### Take a bank of digital signals

A logic analyser records many digital signals at once, and they lie in one track: a **bank**. A pipeline declares such an input with `takes_signals`, and an output with `gives_signals`. A bank comes to `levels`, in parts that follow each other in time without a hole between them. The code below is from a pipeline made for tests. It writes down what every signal does, and puts the signals out again.

<!-- from: crates/fixtures/eventfull_pipeline_trial/src/logic.rs -->
```rust
    fn levels(&mut self, _from: Port, bank: Signals<'_>, out: &mut Outputs) -> Result<()> {
        let mut all = Vec::new();
        for signal in bank.signals() {
            let is_known = self.known.entry(signal).or_default();
            let read = bank.read(signal)?;
            let done = steps(&read, bank.span(), is_known, |at, did| {
                all.push((at, Logged::of(signal, did)));
                match did {
                    Did::Lost(cause) => out.lose(COPY, signal, at, cause),
                    Did::Known(level) | Did::Changed(level) => out.change(COPY, signal, at, level),
                }
                .map_err(Stop)
            });
            done.map_err(|Stop(error)| error)?;
        }
        // the signals were read one after another, and items come in order
        all.sort_by_key(|(at, logged)| (*at, logged.signal));
        all.iter().try_for_each(|(at, logged)| out.put(STEPS, *at, logged))
    }
```

`bank.read` gives one signal over the span of the part, and it reads like any other digital signal. A part also says the level that each signal had before it, so a job that goes on after a restart knows the levels at once.

<!-- from: crates/fixtures/eventfull_pipeline_trial/src/logic.rs -->
```rust
    let mut cursor = signal.changes(span, Repeats::Last)?;
    loop {
        match cursor.next()? {
            Step::Start { .. } => {}
            Step::Changes(changes) => {
                for (tick, level) in changes.iter() {
                    told(Tick(tick), Did::Changed(level))?;
                }
            }
            Step::Gap { span, cause, then } => {
                if std::mem::replace(is_known, then.is_some()) {
                    told(span.start(), Did::Lost(cause))?;
                }
                if let Some(level) = then {
                    told(span.end(), Did::Known(level))?;
                }
            }
            Step::Held(_) | Step::End(_) => return Ok(()),
        }
    }
```

- **A gap means that nobody knows the level.** Do not hold the last level on over it. A decoder drops the byte it was in, and waits for the next start condition.
- **Put the items of an output in order of time.** Signals are read one after another, so collect what you found in a part and sort it first.
- **Keep what is open between two parts.** A byte can begin in one part and end in the next one.

A decoder of two wires has no use for the other 30. Say so in `plan` with `plan.only(track.number(), [0, 1])`, and only those signals are sent. An output that is a bank needs `plan.bank(OUTPUT, def)`, with its signals. Then `out.change` says a new level, and `out.lose` says that it is not known any more.

### Take a text as a setting

A setting can be a text of several lines, such as rules, a table of names, or a script. The pipeline `names` takes rules like these:

```text
# steps of the converter
low = 0..999
high = 1000..65535
```

The setting is a text. A type that holds a text borrows it, and `owned` makes its twin that owns it, `NameSettingsOwned` here. The code of a pipeline uses the twin:

<!-- from: crates/fixtures/eventfull_example_pipeline/src/names.rs -->
```rust
/// Which pulse has which name.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct NameSettings<'i> {
    /// One rule in a line: a name, `=`, and the lowest and the highest height, as in `low = 0..999`. The first rule that
    /// fits counts. A line that starts with `#` is a comment.
    pub rules: &'i str,
}
```

`Group` is implemented for the twin. `MODEL` still names the type that you wrote, `type_bundle!(crate::NameSettings)`.

The same holds for an item with a text. You write the borrowed type, and `items!`, `gives`, `put`, and `read` take the twin:

<!-- from: crates/fixtures/eventfull_example_pipeline/src/names.rs -->
```rust
/// A pulse with a name.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct Named<'i> {
    /// The name that the rules give it.
    pub name: &'i str,
}

items!(NamedOwned);
```

A person makes mistakes in a text, and must find them. So an error in a text setting has a **spot**: its line and its column, both counted from 1. An app can then mark the place in its editor. `Error::setting` takes the group, the field, the reason, and the spot.

<!-- from: crates/fixtures/eventfull_example_pipeline/src/names.rs -->
```rust
    /// The error at byte `at` of the line, for `reason`, a sentence.
    fn wrong(self, at: usize, reason: impl Into<String>) -> Error {
        // a person counts characters from 1, not bytes from 0
        let before = self.text.char_indices().take_while(|(byte, _)| *byte < at).count();
        let column = u32::try_from(before).map_or(u32::MAX, |before| before.saturating_add(1));
        Error::setting(NameSettingsOwned::ID, "rules", reason, Some(Spot { line: self.number, column }))
    }
```

Columns count characters, not bytes. The name `höhe` has four characters and five bytes, and a column that counts bytes points beside the mistake.

Read the text in `plan`, so that the person sees the mistake before the job starts:

<!-- from: crates/fixtures/eventfull_example_pipeline/src/names.rs -->
```rust
    fn plan(settings: &NameSettingsOwned, _tracks: &Tracks, _plan: &mut Planning) -> Result<()> {
        // a mistake in the text is told before anything runs
        rules(&settings.rules).map(drop)
    }
```

For the rule `low = x..99` the person sees the reason "A height is a whole number from 0 to 65535", at line 1 and column 7. The text comes from a person, so give it a limit too. This pipeline takes 100 rules at most.

### Test a pipeline

`check_pipeline` runs a pipeline over a recording that your test makes. It runs it in the app in large batches, then in small ones, and then as a program. Every item and every sample must be the same each time, bit for bit. It does the same with copies of the recording that miss some items, so your function `gap` is called too. It also stops the job early at many places: what came out until then must be a part of the whole result.

The function gives back what came out, so the same test also compares your numbers.

<!-- from: crates/fixtures/eventfull_example_pipeline/tests/it/bursts.rs -->
```rust
/// Pulses of 10 us every 50 us, and every `len` of them a pause of 1 ms.
fn pulses(count: u16, len: u16) -> impl Iterator<Item = (std::ops::Range<Tick>, Pulse)> {
    (0..count).map(move |n| {
        let start = i64::from(n) * 50_000 + i64::from(n / len) * 1_000_000;
        (Tick(start)..Tick(start + 10_000), Pulse { height: n })
    })
}

#[test]
fn pulses_with_short_pauses_are_one_burst() {
    let tape = Tape::new().items("pulses", pulses(1000, 300)).closed();
    let given = check_pipeline(&module(), "bursts", &BurstSettings::default(), (&tape, &[1]), &[true, true], Some(PROGRAM));
    let bursts = given.track("Bursts").read::<Burst>();
    let end = |n: i64| n * 50_000 + (n / 300) * 1_000_000 + 10_000;
    assert_eq!(bursts.len(), 4, "{bursts:?}");
    assert_eq!(bursts.first(), Some(&((0, end(299)), Burst { pulses: 300, height: 299 })));
    assert_eq!(bursts.last(), Some(&((end(900) - 10_000, end(999)), Burst { pulses: 100, height: 999 })));
    let pauses = given.track("Pauses").read::<Pause>();
    assert_eq!(pauses.first(), Some(&((end(299), end(300) - 10_000), Pause { after: 0 })));
    assert_eq!(pauses.len(), 3, "one between two bursts each");
}
```

The two lists in the call say how many tracks each input gets, and which outputs are on. To test the program, the test kit needs the paths of two binaries:

<!-- from: crates/fixtures/eventfull_example_pipeline/tests/it/main.rs -->
```rust
/// The module as a program.
const PROGRAM: Program<'_> = Program {
    module: env!("CARGO_BIN_EXE_example_pipeline"),
    relay: env!("CARGO_BIN_EXE_pipeline_relay"),
};
```

The second one is only for the tests. It starts your program confined, as an app does, and its `main` is one call:

<!-- from: crates/fixtures/eventfull_example_pipeline/src/bin/pipeline_relay.rs -->
```rust
fn main() -> ExitCode {
    eventfull_program_testkit::relay()
}
```

Do not copy it into the module folder.

One mistake stays hidden from `check_pipeline`. Without a function `gap`, a pipeline joins things over a gap in the same way every time, so nothing differs. Test that with your own numbers. `with_gaps` gives a copy of a recording that misses some items, and its number chooses which ones:

<!-- from: crates/fixtures/eventfull_example_pipeline/tests/it/bursts.rs -->
```rust
#[test]
fn no_burst_goes_on_over_a_gap() {
    // one long burst, but for the pulses that the copy misses
    let tape = Tape::new().items("pulses", pulses(1000, 1000)).closed().with_gaps(1);
    let settings = BurstSettings { pause_max: Micros::new(1_000_000) };
    let request = job("bursts", &settings, (&tape, &[1]), &[true, true]);
    let given = linked(&module(), &request, &tape).expect("the job runs");
    let bursts = given.track("Bursts").read::<Burst>();
    assert!(bursts.len() > 1, "{bursts:?}");
    for ((start, end), burst) in &bursts {
        let whole = (end - start - 10_000) / 50_000 + 1;
        assert_eq!(i64::from(burst.pulses), whole, "no pulse is missing in the burst at {start}");
    }
    assert!(given.track("Pauses").items.is_empty(), "nobody knows how long these pauses are");
}
```

Here `linked` runs the job once, in the app. Every burst must have all the pulses that fit between its start and its end, so none of them reaches over a missing pulse.

### Write a source

A **source** is a pipeline without inputs. Its items come from outside while it runs, such as the packets of a network card. Write a type with the trait `Source`, and add it with `Module::source`.

A module may not open a network card or a USB bus itself, and it may start no program that can. So the app opens it, after the person agreed, and hands the bytes to your source:

- In `info`, call `.opens(opener, group, field)`. `opener` is the id of the part of the app that opens it. `group` and `field` name the setting that says what is opened, such as the name of a card. The setting is one text or a list of texts.
- Ask for the same id in `Module::needs`, as a permission of the kind `Opener`. It is off until the person grants it.
- The app shows the opener and the values of the setting at each start. It opens exactly what the person agreed to there.
- `opened` gets the news: it is open, the next bytes, a loss, or the end with its reason. The bytes are cut anywhere, so keep the rest of a message until more comes.

A source that needs nothing opened leaves `.opens` out. It works in `poll`, and says with `Turn::wake_at` when it wants to be called again.

### How a source differs from a pipeline

What a source reads cannot be read again, so some rules differ:

- **Losses are told.** While the app has no room, it does not call the source, and it takes no more bytes. What is lost then comes as `Opened::Lost`. Give it on with `out.lost`, and the person sees a gap. Where nobody knows how many items were lost, give `None`.
- **Times come from the source.** Plan its clocks in `plan`. Without one, the source gets a clock of the PC, whose time `Turn::tick` gives. That clock goes on steadily, also when the PC sets its time of day.
- **An item that starts before the one before it is left out** and counted as late. This happens when you take the time of day and the PC sets it back.
- **A quiet source says how far it is.** Call `out.reached` from time to time, or other modules that read its track wait.
- **A stop is a normal end.** The source gets the last bytes first, then `finish`. The whole takes 5 s at most.
- **A new setting starts a new run.** The runs before stay, because nobody can record them again.

### What a first pipeline gets wrong

- **The wire version is `w0.0`.** Items are saved data. Set `w1.0` or later before the first person uses the module.
- **An open item has no hold.** Call `out.hold` at the end of each batch while something is open that started earlier.
- **The result depends on the batch size.** A batch ends anywhere, also in the middle of a message. Keep what is open in your struct, and never close it because the batch is over. Do not give one item for each batch, or a mean over a batch.
- **The code reads the time of day or random numbers.** The app runs a job again after a crash or a new build, and expects the same result. Take times from the items. For noise, use a generator with a fixed start value.
- **A gap is ignored.** Without a function `gap`, a burst or a message goes on over the missing part.
- **A long loop never asks for a stop.** One batch should take well under a second. Where it cannot, ask `out.stopped()` in the loop, and return when it is true. An app may end a program that works on one batch for too long.

## Write a call

A call is one act behind a menu entry, such as "Measure the selection" or "Set the counters back". The app starts the module, calls it once, shows its sentence, and ends it.

A call gets no rows, items, or samples. If your work needs them, write a step, a chart, or a pipeline, and let the menu entry start that with `Work`.

The example says how long a selection is in all. If the person selected 20 ms and 5 ms in a lane, the answer is "2 spans, 25 ms in all."

A call's crate has the same form as a step's, with `eventfull_call_module` and `eventfull_call_program` in place of `eventfull_step_module` and `eventfull_table_program`. This example has no settings, so it needs no other crate.

<!-- whole: crates/fixtures/eventfull_example_call/src/lib.rs -->
```rust
//! The example call of the guide to modules (MOD-31): how long a selection is in all.
#![forbid(unsafe_code)]

use eventfull_call_module::api::{CallInfoOwned, CalledOwned, ClickedOwned};
use eventfull_call_module::module_api::{Effect, EntryOwned, PlaceOwned, RunsOwned};
use eventfull_call_module::time::{Clock, Rounding, Tick, TickSpan};
use eventfull_call_module::{Answer, Desk, Module, done, failed, unfit};

/// The name of the call, and the id of its menu entry.
const MEASURE: &str = "measure";
/// The spans added up between two reports.
const SPANS_PER_REPORT: usize = 256;

/// The module: its one call and the menu entry that makes it.
pub fn module() -> Module {
    Module::new("org.example.selection", "Selection", "1.0.0", "MIT OR Apache-2.0")
        .call(CallInfoOwned { name: MEASURE.to_owned(), settings: vec![] }, measure)
        .entry(menu_entry())
}
```

### Name the call and its menu entry

`CallInfoOwned` names the call and the settings groups it reads. The entry names the call in `runs`. The kit writes no shape file for a module whose entry names a call that does not exist.

<!-- whole: crates/fixtures/eventfull_example_call/src/lib.rs -->
```rust
/// The entry in the menu of what is selected in a lane, whatever its track holds.
fn menu_entry() -> EntryOwned {
    EntryOwned {
        id: MEASURE.to_owned(),
        label: "Measure the selection".to_owned(),
        help: "Says how long the selected spans are in all.".to_owned(),
        places: vec![PlaceOwned::Selection { fits: vec![] }],
        group: 0,
        runs: RunsOwned::Call { name: MEASURE.to_owned(), effect: Effect::Read },
    }
}
```

### Do the act

A call is one asynchronous function. It takes what the person clicked and a **desk**, through which it reports.

<!-- whole: crates/fixtures/eventfull_example_call/src/lib.rs -->
```rust
async fn measure(called: CalledOwned, desk: Desk) -> Answer {
    let ClickedOwned::Selection { clock, spans, .. } = called.clicked else {
        return unfit("Select a part of a lane first.");
    };
    let clock = Clock::try_from(&clock).map_err(failed)?;
    let mut total = 0;
    for (at, part) in spans.chunks(SPANS_PER_REPORT).enumerate() {
        let share = (at * SPANS_PER_REPORT) as f64 / spans.len() as f64;
        desk.report("Adding up the spans", share).await;
        total = part
            .iter()
            .try_fold(total, |total, span| length(*span)?.checked_add(total))
            .ok_or_else(|| failed("The selection is too long."))?;
    }
    match clock.display(Tick(total), Rounding::NearestEven) {
        Some(length) => done(format!("{} spans, {length} in all.", spans.len())),
        None => unfit("The clock of this lane does not count time."),
    }
}

/// The ticks from the start of `span` to its end.
fn length(span: TickSpan) -> Option<i64> {
    span.len().map(|ticks| ticks.0)
}
```

The function ends in one of three ways:

- `done` says what was done, in one sentence. An empty text means that there is nothing to say.
- `unfit` says why the call can't be done with this click or these settings. Nothing was done.
- `failed` says what went wrong. A part may be done.

The app shows the sentence on one line and cuts it after 300 bytes.

`report` says what the call does now, and how much of it is done. The app ends a module that gives neither a report nor an answer for 10 s, so report in every step of a long work. The app can also cancel the call at each report, and at every other `.await`.

### Know what the app passes

`clicked` says what the person clicked, and nothing about where it comes from:

| Clicked | What the call gets |
|---|---|
| `Nothing` | nothing, from the menu of modules |
| `Lane` | the type of the items, or the element of the samples |
| `Selection` | the same, the selected spans, and the clock they are on |
| `Table` | the name and the unit of each column, and the number of rows where it is known |
| `Device` | the name and the wire version of its API |

The names of columns are data of the person, and the call gets them because an entry can ask for certain columns. It never gets the name of a track, a table, a file, or a clock. The spans are on the reference clock of the project. Where the clock of a lane has no known relation to it, the app does not make the call.

### Expect to be cut off

The app starts the module for each call and ends it afterward. So the module keeps nothing between two calls, neither in memory nor in files.

A call can stop at any point. The person can cancel it, and the program or the PC can fail. The app never makes a call again by itself, because it does not know how far the call got. So put the step that counts last, and make a call that the person repeats do no harm.

The effect of the entry permits nothing. A call that sends something out needs network access from the person, as any other module does.

### Test a call

`check_calls` checks what an app needs before any call: a shape that it takes, and a refusal of each call that makes no sense. It never runs your function, so it is safe for a call that destroys something.

<!-- from: crates/fixtures/eventfull_example_call/tests/it/main.rs -->
```rust
#[test]
fn the_call_keeps_the_contract() {
    check_calls(&module());
}

#[test]
fn the_program_keeps_the_contract() {
    check_calls_program(Path::new(env!("CARGO_BIN_EXE_selection_call")));
}
```

`run_call` makes one call, and gives its answer and its reports. `check_stops` makes the call again and again, and cancels it one wait later each time. Both do what the call does, so use them only for calls that harm nothing.

<!-- from: crates/fixtures/eventfull_example_call/tests/it/main.rs -->
```rust
#[test]
fn a_selection_is_measured() {
    let module = module();
    let call = call_of(&module, "measure", selection(&[(0, 20), (50, 55)]));
    let ran = run_call(&module, call.clone());
    assert_eq!(ran.answer.unwrap().said, "2 spans, 25 ms in all.");
    assert_eq!(ran.reports.len(), 1);
    check_stops(&module, &call);
}
```

The binary of a call hands the module to `run_calls`:

<!-- from: crates/fixtures/eventfull_example_call/src/bin/selection_call.rs -->
```rust
fn main() -> ExitCode {
    eventfull_call_program::run_calls(eventfull_example_call::module())
}
```

## What a module cannot do

A module is code the person did not write, so the app confines its program as far as the system can.

- It opens no file of the person. A reader gets bytes, a step or a chart gets rows, a pipeline gets items and samples, and a call gets what was clicked. Writing temporary files needs a permission.
- It uses no network and listens for no connection, unless the person grants network access.
- It draws nothing on the screen. It gives tables, notes, bands, marks, and tracks, and the app draws them.
- It sends no pictures, fonts, colors, or links. A click on a chart does one of the few things listed above, and a menu entry can only call its own module or name a command that the app offers to modules.
- It starts no other program. What needs more rights is opened by the app, which hands over the bytes.

Where a system cannot close the person's files to a program, the app starts the module only if the person accepts that for this module.

## Give the same bits every time

The same input gives the same bits, however the app cuts the rows into blocks, or the items into batches. The test kit checks this. A source has no input, so this does not hold for it. To keep it true:

- Do not read the clock or random numbers.
- Do not depend on the order of a hash map.
- Do not use threads.
- Take functions such as `exp` and `ln` from the `libm` crate, because the standard library may differ between systems.

## Limits

The app refuses a module that goes past a limit. The main ones are these.

| What | Limit |
|---|---|
| One call of the module | 10 s, or 5 s for a chart, then the app ends it |
| A call from a menu without a report | 10 s, then the app ends it |
| Calls that run at once in one module | 1 |
| A picture of a chart in all | 30 s |
| Marks in a chart | 100,000 |
| Circles in a chart | 4,000 |
| Jobs of steps, readers, or charts that run at once | 16 |
| Jobs of pipelines that run at once in one program | 1 |
| Jobs of readers that read recordings at once in one module | 1 |
| Steps, readers, charts, or pipelines in one module | 64 |
| The text of `about` | 300 bytes |
| Menu entries of one module | 32 |
| Calls of one module | 32 |
| Spans in the selection of a call | 1024 |
| The sentence of a call | 300 bytes |
| Places of one menu entry | 8 |
| The label and the help of a menu entry | 120 and 300 bytes |
| The arguments of a command that a menu entry names | 4 KiB |
| A name of a column, table, or condition | 255 bytes |
| A sentence for the person | 1000 bytes |
| A block of rows | 1 MiB, which the kit cuts for you |
| Bands in the findings of a step | 1024 |
| Things that the app opens for one source | 8 |
| Clocks of one source | 64 |
| Pairs of bands in the findings of a step | 32,768 |
| Items in a batch | 256 |
| Samples in a batch | 65,536 |
| What a pipeline puts out in one batch | 64 MiB |
| Tracks that go into a job of a pipeline, and tracks that come out | 1024 each |
| A window of samples, and the step between two | 1,048,576 samples each |
| Bytes in one window | 64 MiB |
| The settings of one group | 64 KiB |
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
