# eventfull_dataset

Tables and grids that have no place in time: a sweep of a load, a frequency response, results per board, an efficiency map.

- `Columns`: what the columns of a table are, in order. Each has a name, a kind, a unit and a role: set, measured, the error of another column, or a label.
- `Conditions`: named values that hold for a whole table or grid, `temperature = 85 °C`.
- `TableSource`: how rows are read, from a project, from memory or computed. A page of rows, every nth row, rows picked one by one, or the rows that keep each peak of a long column.
- `GridSource`: the same for the cells of a grid over its own axes.
- `HeldTable`: a table whose rows are in memory, such as a cut through a grid.

A row is a place in an order, never a time. A cell can be missing in every kind of column, and a missing cell is said as such.

Feature `fakes` adds `MemoryTable` and `MemoryGrid` for the tests of whatever reads a table.
