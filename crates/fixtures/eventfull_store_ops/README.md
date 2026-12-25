# eventfull_store_ops

Tests only. A store's operations as data (`Op`): runs begun, tracks added, items pushed in any order, seals, closes,
reopens, cuts, snapshots and reads. `check` applies them to a store kept in memory and to a store of a project file,
and compares what each reads with a naive model of the items. `decode` makes operations from bytes.

- `tests/it/model.rs`: the property test, random operations through proptest.
- `tests/it/seeds.rs`: every file of `seeds/` replayed, the fuzz target's corpus.
- `tests/it/marks.rs`: comments on the clocks of runs that go and come back (`MarkOp`), and `seeds-marks/` replayed.
- `fuzz/` at the repository root: the cargo-fuzz target `store-ops` over `decode` and `check` (`just fuzz-smoke`).
