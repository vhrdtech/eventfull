# eventfull_table_host

The app's side of steps (`eventfull_step_api`) and readers (`eventfull_reader_api`), for a module in the app and for a program alike.

- `Stepper`: asks a step what would come out, and runs it over rows the app gives.
- `Opening` and `Reading`: a file on its way, one call of the module at a time. What it holds is known before any row is taken in.
- `Reading::run` takes recordings into a `RecordingSink`: `begin` and `end` for each, `close` once and last. An app of tables
  gives `NoRecordings`. `eventfull_feed_store` has a sink into a store.
- `FeedLink`: attaches the feed of each recording, one link for each module as long as it lives. `FeedLink::in_app` for a
  reader in the app, `FeedLink::new` for a program. With `with_timer` a job in the app can be stopped while the disk is stuck.
- `Opening::in_turns`: the job gives its thread back after each turn, for a page or its worker. What comes out is the same.
- `recognise`: which readers of a module know a file.
- `RunError`: why it ended early, with the module's fault apart from the app's own.

Each recording is written on a thread of its own, or in turns with the module (`Opening::store_here`). What the sink takes
never counts against the module. `Busy` at `Opening::read` ends that job: another one of the module reads recordings.

No module is trusted: each answer is checked against the contract, the bytes of a result have a limit, and a run that ends early is
cancelled in the module. Rows are those of `eventfull_table_api`; `eventfull_dataset_blocks` makes tables of `eventfull_dataset` of them.
