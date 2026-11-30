# eventfull_scenarios_app

The binary `eventfull-scenarios`: eventfull's demo in a window. Each scenario is a page that runs its steps over the
timeline widget; each UI element has its own page under theme, orientation and scale switches (the gallery's frame).

```sh
eventfull-scenarios                                  # the window, on the page it showed last
eventfull-scenarios crash-recovery                   # the window, running that scenario
eventfull-scenarios project-layers --size bench      # at its measured size
```

The same scenarios run headless with `eventfull-scenarios-run` (crate `eventfull_scenarios_run`), which links no egui.
Completion: `source <(COMPLETE=bash eventfull-scenarios)`.
