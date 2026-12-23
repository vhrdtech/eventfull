# eventfull_project_cli

`eventfull-project`: what an eventfull project file (`.wwt`) or a single tape of it (`<run>-<track>.wwt`) holds.

```sh
eventfull-project summary capture.wwt
eventfull-project tracks capture.wwt
eventfull-project made-from capture.wwt                    # every stale result, and why
eventfull-project made-from capture.wwt "mic spectrogram"
eventfull-project items capture.wwt rx.level --from 1.5s --to 2s
eventfull-project stats capture.wwt rx.level --json
eventfull-project buckets capture.wwt rx.level --buckets 20
eventfull-project search capture.wwt can.frames --field id --equals 0x1f
eventfull-project compare capture.wwt mic --run 1f0a22c4 --other-run 77b0c1d2 --align
```

It only reads: no lock is taken and no byte changed, also while another program writes the project.

| Command | Answers |
|---|---|
| `summary` | runs, tracks, clocks, size, format, who wrote it |
| `tracks`, `track` | all tracks in short, one in full |
| `type` | the type of a track's items, as a tree and as the file records it |
| `runs`, `run` | who wrote each run, its state, notes and settings |
| `made-from` | what a result was made from, whether it is stale and why |
| `layers` | which run owns each stretch of a track, and its holes |
| `clocks` | the clocks and the maps between them |
| `storage` | what a track's bytes are used for |
| `items`, `stats` | the items or samples of a range; their count, rate, extremes, mean, RMS and percentiles |
| `buckets` | the shape of a range: count, extremes, mean and RMS in equal buckets of time |
| `histogram` | how often each value comes, and the most common ones |
| `spectrum` | the strongest peaks of a range of samples, its floor, its level by band |
| `search` | the items, or stretches of samples, past a level, equal to a value or with a text |
| `compare` | two tracks, runs or ranges: what is equal, what one lacks, how far they are apart |
| `check` | whether the state holds every call the entries make |
| `mcp` | the same questions for an agent, on stdin and stdout |

- A track is named by its name or the first digits of its id, a run by the first digits of its id.
- `--clock NAME` reads and shows times on another clock of the project.
- `--field` takes a field or channel, also `"(length)"` and `"(interval)"` of items.
- `--json` prints the same answer as JSON. A long list stops at a page; it says how to get the rest.
- `eventfull-project mcp PATH...` answers only about the files and folders named there.
- Completion of commands, tracks and runs: `source <(COMPLETE=bash eventfull-project)`, also `zsh` and `fish`.

## Exit codes

| Exit | Questions | `check` |
|---|---|---|
| 0 | answered | whole |
| 1 | not answered, the reason on stderr | damaged: the state lacks calls or differs from what they make |
| 2 | wrong command line | can't be told: pieces were trimmed or pruned, entries are damaged, or a newer eventfull wrote some; or a wrong command line |
| 3 | | not checked: no such file, or no project |

Of several projects given to `check` the worst counts: 1, then 3, then 2.

The questions are `eventfull_query`'s, the check is `eventfull_store::check`'s.
