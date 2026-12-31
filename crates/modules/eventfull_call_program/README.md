# eventfull_call_program

The `main` of a module that is called from a menu and is a program of its own: `run_calls`.

An app starts the program for each call and ends it after the answer. With `--shape` it writes the shape file beside itself, which
an app reads before it starts anything; with `--check-shape` it compares that file. A menu entry that runs a call without a
function is refused in every case.
