# eventfull_signal_testkit

What an implementation of `SignalRead` is tested with. For tests only.

- `Model`: a signal as a plain list of ticks, each with every level it had there or the cause of a gap. It answers every question by looking at each tick, so it is slow and easy to check by eye.
- `Maker`: how a test turns a model into the signal under test. `MemoryMaker` and `JoinedMaker` are two of them.
- `signal_promises!`: the promises of `SignalRead` as tests of their own, over one maker.
- `check_signal`: every answer of a signal compared with its model's, over every range.

A store that gains a new kind of signal writes a `Maker` for it and calls the macro.
