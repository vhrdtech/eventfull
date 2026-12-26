# eventfull_chart_draw

The marks of a module as a chart: `eventfull_chart_api`'s `Checked` in, `ve_chart`'s `Chart` out. No egui, no GPU, no I/O.

- `chart` makes a chart of what a module sent as one.
- `overlay` puts layers with a chart that the app draws. Their planes, units and scales must be those of its panes. The axes
  stay over the app's own data. Marks that fill an area lie under the app's layers, the others over its
  fills and under its lines.
- `Drawn` is the result. `Drawn::lay_out` refuses a scene with a place that is not finite, and `Drawn::hit` says whose mark
  is at a place: a line or point of the app in reach wins.
- When an overlay is refused or has no layout, the app draws its own chart alone. A module can still take that room.
- `Grounds` says what a chart of the app has, for the `Offered` that a module draws against.

Each kind of mark, axis and look has one counterpart in `ve_chart`. Columns are shared: one that several marks use is in
memory once. Colours, fonts and the layout come from the app that draws the chart.
