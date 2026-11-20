# eventfull_core

The contract of eventfull: the types a store, a file, a widget and a tool share, as wire_weaver types.

- Identity: `TrackIdentity` (a key plus declared dimensions), `TrackId`, `RunId` and item ids (`ids.rs`).
- Runs: `RunRecord`, the `Abort` reason and the store's notes (`run.rs`); the store journal (`journal.rs`).
- The user log: ops with stored inverses, user items placed by an anchor, markers and labels (`user.rs`).
- Media references and the frame index item (`media.rs`).
- Time types are `eventfull_time`'s; type refs, typed items, dimensions and track kinds are ww_tape's. Both are re-exported.

It may depend on `eventfull_time`, wire_weaver's and ww_tape's type crates only: no I/O, no threads, no UI.

The types are on wire_weaver's wire version `w0.0`, checked by `tests/it/evolution.rs` (`just api-check`). `BUNDLE` is the crate's API bundle, built from its source, and `API_HASH` its hash.
