# eventfull_feed_store

Joins a block feed (`eventfull_feed`) to a store (`eventfull_store`).

- `StoreSource` is a `Source` over tracks of a store's runs, written now or closed. Sealed chunks go as they are, open
  items in blocks of their own once the oldest of them has waited `delay_max`.
- `StoreSink` is a `WriteItems` into a run of a store. A feed that ends halfway leaves a run that says so.
  `StoreSink::for_module` marks the run as made by a module, `StoreSink::for_app` is for copies and an app's own output.
- `StoreRuns` is what a job of a pipeline reads and writes: its outputs are replaced, taken back and found after a crash.
- `StoreRecordings` takes the recordings of a file: runs that carry the name of the import and that nothing shows until the
  app makes one `ShowPuts`. Its documentation has the steps, also those after a crash.

Items that came too late for their run are in its backfill run, which a feed of the run does not carry.
