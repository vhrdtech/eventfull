# eventfull_table_program

The `main` of a step or reader module that is a program of its own: `run_steps` and `run_readers`.

The program serves the module on standard input and output until the app closes them. With `--shape` it writes the shape file beside
itself, which an app reads before it starts anything; with `--check-shape` it compares that file.

`serve_readers_over` serves readers over any two streams, for an app that starts and confines its own program.

The recordings of a reader go through the block feed of the link. An author has nothing to do for it.
