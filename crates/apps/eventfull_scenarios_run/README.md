# eventfull_scenarios_run

The binary `eventfull-scenarios-run`: eventfull's scenarios headless, for the command line and CI. It links no egui
and no GUI stack; `eventfull-scenarios` (crate `eventfull_scenarios_app`) is the same scenarios in a window.

```sh
eventfull-scenarios-run list                         # the scenarios, with what each shows
eventfull-scenarios-run                              # every scenario at test size, printed
eventfull-scenarios-run crash-recovery --size bench --json report.json
```

Each scenario's steps run in order and print as Markdown tables: steps, metrics, checks. The machine and the build head
them. `--json` writes the report in `ww_tape_bench_report`'s format. The exit status is non-zero when a step failed or
a check did not pass. Completion: `source <(COMPLETE=bash eventfull-scenarios-run)`.
