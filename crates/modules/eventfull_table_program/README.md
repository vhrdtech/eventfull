# eventfull_table_program

The `main` of a step or reader module that is a program of its own: `run_steps` and `run_readers`.

The program serves the module on standard input and output until the app closes them. With `--shape` it writes the shape file beside
itself, which an app reads before it starts anything; with `--check-shape` it compares that file.
