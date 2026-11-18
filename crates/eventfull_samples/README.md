# eventfull_samples

Seeded sample runs written to an eventfull store in a scratch folder, read back as a finished run: an events
track of any items on a clock of choice, and frame 2's CAN run of the UI design with a decoder that names its
frames. The gallery draws them; view tests and benches read them through the real store.

```rust,no_run
let run = eventfull_samples::can::frame2_run(2).expect("a run");
let reads = run.reads().expect("reads");
```
