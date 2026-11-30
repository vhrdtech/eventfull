# eventfull_scenarios_app

The binary `eventfull-scenarios`: eventfull's demo, benchmark and end-to-end tests in one app.

```sh
eventfull-scenarios                                  # the window, the Scenarios page first
eventfull-scenarios list                             # the scenarios, with what each shows
eventfull-scenarios run crash-recovery               # the window, running that scenario
eventfull-scenarios run --headless --size bench --json report.json
```

Headless, each scenario's steps run in order and print as Markdown tables: steps, metrics, checks. The machine and the
build head them. `--json` writes the report in `ww_tape_bench_report`'s format. The exit status is non-zero
when a step failed or a check did not pass. Completion: `source <(COMPLETE=bash eventfull-scenarios)`.
