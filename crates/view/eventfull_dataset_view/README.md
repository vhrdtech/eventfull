# eventfull_dataset_view

What a table or a grid without time looks like. It has no egui: a painter draws what is laid out here, in points.

- `plot`: any column of numbers against any other. Linear and log axes, a second axis for another unit, error bars, the row under a point and the rows in a box.
- `map`: two axes of a grid as a picture of coloured cells, and a cut through a grid as a table.
- `family`: tables with the same columns and other conditions, and the difference of two tables.
- `limits`: lower and upper limits per column, masks over two columns, and which rows lie outside.

A plot and a map are described by plain values, `PlotSpec` and `MapSpec`, so a saved layout, a script and an agent describe them alike.
