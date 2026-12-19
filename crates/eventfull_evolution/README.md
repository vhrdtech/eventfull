# eventfull_evolution

The binary `eventfull-evolution`: the wire_weaver evolution check of eventfull's saved data, and the save of its snapshots at a release.

```sh
just lint       # runs `eventfull-evolution check` over eventfull_time, eventfull_core, eventfull_view and eventfull_audio_in
just release-files   # in `perch release`, after its version bump: `eventfull-evolution save` over the same crates
```

The types of the three crates outlive the build that wrote them: project and stream files, saved layouts. They are on wire_weaver's w1 line and change only as its evolution rules allow (`docs/evolution/rules.md` in wire_weaver): fields appended with defaults, variants appended, nothing renamed, retyped or removed without a new wire line.

`check` compares each crate's source with the newest snapshot in its `api_snapshots/` that is not newer than its version. It fails on a change the crate's wire version is not bumped for, and on a crate on the design line (w0). The crate version is the release's: a session bumps only the wire version.

`save` writes the snapshot of each crate's current version and refuses a version not bumped enough for what changed, then checks. eventfull_core embeds the saved snapshot of its version (`own_snapshot!()`), so right after a version bump it does not compile until that snapshot exists. This binary depends on no eventfull crate, so it builds in either state.
