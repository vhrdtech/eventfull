# eventfull_scenarios

eventfull's scenarios, a module each, registered with `inventory` through `eventfull_scenario`'s `ScenarioEntry`:

- `project-layers`: a rerun put over part of a run as a result layer, undone, redone, read back by another open.
- `crash-recovery`: a project file cut at seeded random bytes, as a crash leaves it, and opened: what comes back.

No egui: the window is `eventfull_scenarios_ui`, the binary `eventfull-scenarios` (`eventfull_scenarios_app`).
The tests run every scenario at its test size.
