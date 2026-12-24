# eventfull_scenarios_args

The clap arguments the two scenario binaries share, so neither copies them:

- `OptionsArgs`: `--size`, `--seed` and `--scratch`, flattened into a command, turned into `eventfull_scenario::Options`.
- `complete_scenario`: the registered scenario names with their titles, for the shell's completion.
- `chosen`: scenario names to registered entries, every one when none is named.

`eventfull-scenarios` (the window) and `eventfull-scenarios-run` (headless) take it; neither the frame nor the scenarios
depend on clap.
