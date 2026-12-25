# eventfull_table_host

The app's side of steps (`eventfull_step_api`) and readers (`eventfull_reader_api`), for a module in the app and for a program alike.

- `Stepper`: asks a step what would come out, and runs it over rows the app gives.
- `Opening` and `Reading`: a file on its way, one call of the module at a time. What it holds is known before any row is taken in.
- `recognise`: which readers of a module know a file.
- `RunError`: why it ended early, with the module's fault apart from the app's own.

No module is trusted: each answer is checked against the contract, the bytes of a result have a limit, and a run that ends early is
cancelled in the module. Rows are those of `eventfull_table_api`; `eventfull_dataset_blocks` makes tables of `eventfull_dataset` of them.
