# eventfull_chart_module

The author's kit for charts from modules: what puts marks on scales, which an app draws.

- `Chart`: what a chart is (`info`), and its picture as one async function (`draw`).
- `Desk`: the work's end of the app. It takes rows, and rests between so that the app can show how far it is or stop.
- `Sheet`: the columns of a drawing. It ends as a chart or as layers over a chart of the app.
- `axis`, `xy`, `pane`, `layer`, `series`, `even`, `number` and `choice`: the parts of a drawing in their usual form.
- `Module`: the charts of a module, served as the contract `eventfull_chart_api`, in an app or in a program of its own
  (`eventfull_chart_program`).
- `Group` and `settings`: groups of settings, as the other kits have them.

The kit cuts texts to their limits and checks each drawing as an app does, before anything is sent. So a chart that would be
refused says why in the module's own tests. `eventfull_chart_testkit` has `check_charts`, the test every module passes.
