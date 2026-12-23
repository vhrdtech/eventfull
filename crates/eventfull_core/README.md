# eventfull_core

The contract of eventfull: the types a store, a file, a widget and a tool share, as wire_weaver types.

- Identity: a `TrackIdentity` is a key plus declared `Dimension`s, its `TrackId` the same hash ww_tape uses (`ids.rs`).
- Tracks: ww_tape's `TrackDef` defines a track (identity, clock, item type); its `TrackKind` says whether it is events (`EventsDef`) or a fixed-rate series (`GridDef`).
- Runs: a `RunRecord` says what a producer run was, its `RunId` is the record's hash plus a nonce. A `RunDescribe` carries both, the `StoreNote`s and the run's chains (`run.rs`). ww_tape's close records end each write session of a file.
- The project: the `Project` trait is every change to a project, one call each (`project.rs`). A call made is an `Entry`, by an `Actor` at a wall time with its inverse, on the facts track of the run it is about or on the project track (`Call::track`, `entry.rs`). A `Put` shows a run over tracks above the puts it names by `FactRef`, a `Withdraw` takes one back, a `Cut` removes stretches, `Call::Closed` ends a writer's session, a `PruneTrack` drops a track's data and keeps its `TrackHead`, a `Gap` says a track recorded nothing over a stretch, a `GapFrom` that it records nothing from a time on. `ProjectModel` is what each call does and what undoes it (`model.rs`).
- User items: `UserItem`s placed by `Anchor`s on the clock of what they point at, each `On` a time, a track, a range of items or another user item, with an optional parent. `Marker`, `Label`, `Grade`, `Drawing` and `Comment` are payloads; a `Clip` plays ranges of source tracks over its anchors on edit tracks. `ActorDef`s name the actors (`user.rs`).
- Hints: `TrackHints` a producer gives one of its tracks (place, shown, size class, colour family), a `HintedTrack` in its run. A `TrackNote` says why a track holds nothing over a span, a `TrackOrigin` where its items come from.
- Time: `eventfull_time`'s own types, which carry their wire form, re-exported.
- Media: `MediaRef`, the `Frame` item of a frame index, and a packet track's `Packet` and `Key` items (`media.rs`).
- Analysis: the `Burst` item of a bursts track, a burst detector's result.
- Map tracks: a producer's estimate of a clock map, one `MapItem` per segment, one identity per clock pair (`map_track_identity`).

Item types come from wire_weaver bundles, named by a `TypeRef`: there is no value type model of eventfull's own. Each `TypeRef` states `VERSION` in its `wire` field, so every track and typed item of a file says the wire of the values it holds; a build refuses those of a newer revision or of another wire line.

It may depend on `eventfull_time`, wire_weaver's API crates (`ww_api` for the trait's macros) and ww_tape's type crates only: no I/O, no threads, no UI.

The types are saved data, on the wire_weaver wire version `Cargo.toml` declares (`VERSION`): they change only as wire_weaver's evolution rules allow, which `just lint` checks against `api_snapshots/` (`eventfull_evolution`). `SNAPSHOT_BUNDLE` is the crate's API bundle, taken from the saved snapshot of its version (`just release-files` in a release, before its tag), and `SNAPSHOT_API_HASH` its hash. Every file carries the bundle with the types' docs in one definition of at most 65535 bytes, so docs of the types stay short (a test holds the next bundle to it).
