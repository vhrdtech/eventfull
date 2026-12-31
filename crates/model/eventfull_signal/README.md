# eventfull_signal

Digital signals for eventfull: one interface, `SignalRead`, through which every reader of logic goes, whatever holds the levels.

- `SignalRead` and `SignalCursor`: changes in batches, gaps as steps of their own, the level at a tick, the next and the previous change, columns for drawing. The trait's docs say what an implementer promises.
- `pick`: some wires of a signal as a signal of their own. `joined` and `joined_mapped`: several signals as one, on one clock or through clock maps.
- `MemorySignal`: a signal held in memory.
- `Facts` and `Steps`: a source tells plain facts in time order, and `Steps` makes the cursor that keeps the promises.

A wire has one of two, four or nine levels, stored on up to four planes of bits. Where a signal is not known, a read gives a gap and never a guessed change.

The crate is `no_std` with `alloc`; it has no I/O and no threads. `eventfull_signal_store` reads the tracks of a store through this interface, and `eventfull_signal_testkit` checks an implementation of it.
