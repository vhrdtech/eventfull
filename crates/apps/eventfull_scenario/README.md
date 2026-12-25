# eventfull_scenario

The frame of eventfull's scenarios: a `Scenario` is a story told in steps (write a run, crash, reopen), registered
with `inventory`. The same steps run headless (`run`), timed, with their metrics and checks, or on a worker thread
(`Worker`) that a window drives step by step. A run's results become `ww_tape_bench_report` tables.

No egui and no command line here: the scenarios live in `eventfull_scenarios`, the window in
`eventfull_scenarios_ui`, the binary in `eventfull_scenarios_app`.
