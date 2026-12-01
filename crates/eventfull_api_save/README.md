# eventfull_api_save

The binary `eventfull-api-save`: saves the API snapshots of eventfull's wire_weaver crates without compiling them.

```sh
just api-save   # saves eventfull_time, eventfull_core and eventfull_view into their api_snapshots/, then checks them
```

eventfull_core embeds the saved snapshot of its current version (`own_snapshot!()`), so right after a version bump it does not compile until that snapshot exists. A test inside it cannot write the file for the same reason. This binary depends only on wire_weaver_evolution, at the commit the workspace's `Cargo.lock` pins, so it builds in either state.

It takes crate directories and runs wire_weaver_evolution's check on each, requiring the current version's snapshot. With `WW_API_SAVE=1`, which the recipe sets, it saves that snapshot first. The first crate that fails ends the run with a non-zero status. The evolution tests of the three crates (`just api-check`) check the same snapshots.
