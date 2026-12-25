# eventfull_reader_module

The author's kit for readers: how the file of another program becomes tables.

- `Reader`: what it reads (`info`), whether it knows a file (`recognise`), and the work (`read`).
- `Desk`: the work's end of the app. It asks for bytes at an offset, says what the file holds, learns which parts are wanted, and
  gives rows. A reader opens no file and never learns where the file is.
- `Module`: the readers of a module, served as the contract `eventfull_reader_api`, in an app or in a program of its own
  (`eventfull_table_program`).
- `Group` and `settings`: groups of settings, as the export kit has them.

The kit checks each request and each answer against the contract. `eventfull_table_testkit` has `check_readers`, the test every module
passes: it also cuts and damages the files it is given.
