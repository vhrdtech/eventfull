# eventfull_table

The instance table: one row per event of an events track, beside the timeline.

- Columns: start, duration, gap to the event before, and each field the track's decoder gives.
- Sort by any column; a click selects the event and moves the timeline's cursor; a double-click zooms the timeline to it.
- The row under the pointer is the timeline's hover; an event selected elsewhere is selected and scrolled to.
- egui_tabular draws it and lays out the rows in view alone, so 100 000 events scroll as ten do.

The rows come from `eventfull_view::table::EventTable`; the link to the timeline is an `eventfull_view::ViewContext`.
