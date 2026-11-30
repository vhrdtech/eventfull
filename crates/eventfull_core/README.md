# eventfull_core

The contract of eventfull: the types a store, a file, a widget and a tool share, as wire_weaver types.

- Identity: `TrackIdentity` (a key plus declared dimensions), `TrackId`, `RunId` and item ids (`ids.rs`).
- Runs: `RunRecord`, `RunDescribe` (a run's id, record, store notes and chains) and the store's notes (`run.rs`).
- The project: the `Project` trait, one call per change; `Entry` and `Call` hold one on a run's facts track or the project track (`entry.rs`); `Refusal` (`project.rs`); `ProjectModel`, what each call does and what undoes it (`model.rs`).
- User items placed by an anchor, markers, labels and actors (`user.rs`).
- Media references and the frame index item (`media.rs`).
- Time types are `eventfull_time`'s; type refs, typed items, dimensions and track kinds are ww_tape's. Both are re-exported.

It may depend on `eventfull_time`, wire_weaver's API crates (`ww_api` for the trait's macros) and ww_tape's type crates only: no I/O, no threads, no UI.

The types are on wire_weaver's wire version `w0.0`, checked by `tests/it/evolution.rs` (`just api-check`). `SNAPSHOT_BUNDLE` is the crate's API bundle, taken from its saved snapshot in `api_snapshots/` (`just api-save`), and `SNAPSHOT_API_HASH` its hash.
