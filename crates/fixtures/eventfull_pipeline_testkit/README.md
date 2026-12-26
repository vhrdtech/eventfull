# eventfull_pipeline_testkit

What the author of a pipeline module tests it with. For tests only: it panics where a test should fail.

- `Tape` makes the tracks that go in, in a store in memory: items, samples, gaps.
- `check_pipeline` runs one job over them on a thread's own, in short turns with small batches and, where a program is given,
  in that program, and compares every item and every sample that comes out. It gives back what came out.
