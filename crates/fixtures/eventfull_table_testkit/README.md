# eventfull_table_testkit

What step and reader modules are tested with. Development dependency only.

- `check_steps`: every step of a module over made curves, plain and awkward, whole and cut into rows, stopped at every call.
- `check_steps_but`: the same where some steps need more than the fewest columns, such as three scans.
- `check_readers`: every reader over given files, then over the same files cut short and damaged.
- `check_recordings`: the same for a reader of recordings. Each recording is equal in frames of any size, alone and among
  others, and the reader is stopped and refused while one is written. `RecordedBank` tells what each digital signal did.
- `read_all` and `read_whole`: what a reader makes of a file, for a module's own tests.
- `check_steps_program` and `check_readers_program`: the same for a module that is a program of its own.

Each fails the test with what the module did. A module's own tests check what its numbers are.
