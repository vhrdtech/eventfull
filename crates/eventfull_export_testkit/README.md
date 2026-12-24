# eventfull_export_testkit

What the export formats are tested with. Development dependency only.

- `every_kind()`: a table with a column of every kind: a plain value, an awkward one, one not recorded, an empty cell.
- `clip(stored)`: two channels of samples in the type asked, the ends of its range among them, with a gap.
- `written()` and `written_samples()`: an export in memory.
- `golden()`: bytes compared with a file under `tests/golden`, or written there with `UPDATE_SNAPSHOTS=1`.

The tests of `eventfull_export_host` stand here too: the base crate cannot depend on this one.
