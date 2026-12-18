# eventfull_core

The contract of eventfull: the types a store, a file, a widget and a tool share, as wire_weaver types.

- Identity: `TrackIdentity` (a key plus declared dimensions), `TrackId`, `RunId` and item ids (`ids.rs`).
- Runs: `RunRecord`, `RunDescribe` (a run's id, record, store notes and chains) and the store's notes (`run.rs`).
- The project: the `Project` trait, one call per change; `Entry` and `Call` hold one on a run's facts track or the project track (`entry.rs`); `Refusal` (`project.rs`); `ProjectModel`, what each call does and what undoes it (`model.rs`).
- User items placed by an anchor, markers, labels and actors (`user.rs`).
- Media references and the frame index item (`media.rs`).
- Time types are `eventfull_time`'s; type refs, typed items, dimensions and track kinds are ww_tape's. Both are re-exported.

It may depend on `eventfull_time`, wire_weaver's API crates (`ww_api` for the trait's macros) and ww_tape's type crates only: no I/O, no threads, no UI.

The types are saved data, on wire_weaver's wire version `w1.0`: they change only as wire_weaver's evolution rules allow, which `just lint` checks against `api_snapshots/` (`eventfull_evolution`). `SNAPSHOT_BUNDLE` is the crate's API bundle, taken from the saved snapshot of its version (`just release-files` in a release, before its tag), and `SNAPSHOT_API_HASH` its hash.
