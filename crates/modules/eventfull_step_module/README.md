# eventfull_step_module

The author's kit for steps: what makes a better table of a table.

- `Step`: what a step is (`info`), what would come out (`check`), and the work (`run`).
- `Desk`: the work's end of the app. It takes rows, gives rows, and rests between so that the app can show how far it is or stop.
- `Module`: the steps of a module, served as the contract `eventfull_step_api`, in an app or in a program of its own
  (`eventfull_table_program`).
- `band_pairs`: how the errors of the bands of a fit of `eventfull_curve` go together, for the findings.
- `Group` and `settings`: groups of settings, as the export kit has them.

The kit checks each request, block and answer against the contract, so a step sees only what fits what it said it needs.
`eventfull_table_testkit` has `check_steps`, the test every module passes.
