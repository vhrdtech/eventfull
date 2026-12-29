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

## Read a file in a page

A page has one thread. While a job runs on it, nothing is drawn and no click is heard. `Opening::in_turns` cuts the job into
short turns: after about 4 ms (`TURN`) the job is pending, and the next poll goes on where it stopped. The module, the host and the
sink take turns within it, by the same code that reads a file on a PC, and the recordings are the same bit for bit.

Prefer a worker: a turn can be longer than its time by one step, which takes many milliseconds until the browser has compiled
the code. In turns, a worker still hears that the person wants to stop, and it tells how far the job is.

1. Give the job a clock: `let began = web_time::Instant::now();`, then `opening.in_turns(move || began.elapsed(), TURN)`.
   `std::time::Instant` panics in a browser.
2. Keep the job in the worker as one boxed future that owns the module, its `FeedLink`, the bytes of the file, and the sink.
3. Poll it once for each message:

   ```rust
   /// One turn. The worker posts a message to itself after each `None`.
   fn turn<T>(job: &mut Pin<Box<dyn Future<Output = T>>>) -> Option<T> {
       match job.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
           Poll::Ready(ended) => Some(ended),
           Poll::Pending => None,
       }
   }
   ```

4. Post the next message through a `MessageChannel`. The messages of the page come in between, and one that asks to stop sets
   a flag. The function `pace` of the job reads that flag, returns `ControlFlow::Break`, and the job ends in the next turns.

Do not hand the job to `spawn_local`. It polls a woken job again before the browser takes the next message or draws, so the turns
follow each other without a pause. Nobody has to wake a job in turns: it always goes on when it is polled.

`Opening::found` and `Reading::run` need the bytes when they ask for them. In a worker, `FileReaderSync` reads a slice of a
`File` at once, so a large file is never in memory as a whole.

## Trust

No module is trusted: each answer is checked against the contract, the bytes of a result have a limit, and a run that ends early is
cancelled in the module. Rows are those of `eventfull_table_api`; `eventfull_dataset_blocks` makes tables of `eventfull_dataset` of them.
