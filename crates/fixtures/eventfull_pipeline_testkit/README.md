# eventfull_pipeline_testkit

What the author of a pipeline module tests it with. For tests only: it panics where a test should fail.

- `Tape` makes the tracks that go in, in a store in memory: items, samples, gaps.
- `check_pipeline` runs one job over them on a thread of its own and in short turns with small batches. Where a program is
  given, the job runs in that too. It compares every item and every sample that comes out. It gives back what came out.
