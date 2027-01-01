# eventfull_reader_module

The author's kit for readers: how the file of another program becomes tables and recordings.

- `Reader`: what it reads (`info`), whether it knows a file (`recognise`), and the work (`read`).
- `Desk`: the work's end of the app. It asks for bytes at an offset, says what the file holds, learns what is wanted of it, and
  gives rows. A reader opens no file and never learns where the file is. Small reads in a row are read ahead, so they cost few calls.
- `Recording`: a recording that is being written, from `Desk::open`: samples, items, changes of digital signals, gaps. The kit cuts them into
  blocks, keeps the time after a gap and the signals until they are complete, and rests while the app has no room.
- `Module`: the readers of a module, served as the contract `eventfull_reader_api`, in an app or in a program of its own
  (`eventfull_table_program`). In an app, `Module::attach` takes the carrier for a recording's feed, such as a queue in memory.
- `Item`, `items!` and `definition`: types of the author that are items of a track.
- `Group` and `settings`: groups of settings, as the export kit has them.

The kit checks each request and each answer against the contract. `eventfull_table_testkit` has `check_readers`, the test every module
passes: it also cuts and damages the files it is given.
