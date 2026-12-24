# eventfull_export_testkit

What the export formats are tested with. Development dependency only.

- `every_kind()`: a table with a column of every kind: a plain value, an awkward one, one not recorded, an empty cell.
- `clip(stored)`: two channels of samples in the type asked, the ends of its range among them, with a gap.
- `order()` and `with()`: an export with the default settings of its format, and one group changed.
- `check()`, `written()`, `text()`, `files()`: what a module says before, and an export in memory.
- `golden()`: bytes compared with a file under `tests/golden`, or written there with `UPDATE_SNAPSHOTS=1`.
