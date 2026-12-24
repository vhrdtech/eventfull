# eventfull_book_shots

The data figures of the ww_tape book as eventfull screenshots, so a figure never drifts from how eventfull looks.

example_drive records the drive's hour, the book's running example; eventfull's reader opens its pieces as ww_tape wrote them. Each shot is a stack of panels, a compact ruler over the `mode`, `can0` and `phase_a` lanes, drawn by the timeline's painters at a fixed size on a CPU rasteriser, in the light and the dark theme:

| Shot | Shows |
|---|---|
| `drive-hour` | the hour: the mode's puts, the CAN frames as groups, the phase current's envelope |
| `fault` | 40 ms up to the fault at minute 52, then 6 ms of it with each frame named |
| `summary-zoom` | the phase current over the hour, the second before the trip and 4 ms at its peak |

```sh
just book-shots   # render into crates/apps/eventfull_book_shots/shots/ with manifest.toml, then commit
```

`manifest.toml` names the ww_tape commit whose example_drive recorded the hour, from Cargo.lock. ww_tape's `just book-shots EVENTFULL_DIR` copies the PNG files and the manifest into its `docs/shots/` and adds the eventfull commit.

The tests render every shot twice and compare the bytes, compare each with the committed file pixel by pixel, and check the manifest's ww_tape commit, so `just test` fails when a committed shot is stale.
