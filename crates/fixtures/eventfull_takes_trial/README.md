# eventfull_takes_trial

Tests only: the honest reader of recordings, which the guide to modules shows (`docs/modules.md`).

- `takes`: the reader, its item type and its settings, and `takes_file`, which makes a file of takes.
- `runs`: a file for tests and the `digest` of the runs that come of it. A page, the app and a confined program are held to one `DIGEST`.

It builds for `wasm32-unknown-unknown`, so it starts no program: the program `trial_takes` is in `eventfull_table_trial`. Its own tests
run natively and, by `just web-test`, in Node.
