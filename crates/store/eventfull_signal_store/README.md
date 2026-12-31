# eventfull_signal_store

Digital signals of an eventfull store, read through `SignalRead` of
[`eventfull_signal`](../../model/eventfull_signal): the channels of a series of bits as wires, each change where a
sample differs from the one before, and a gap wherever samples are missing, damaged or dropped.

`RunSignals::open` takes a run and `series` a track of it. A run still being written gives what it holds now, its
open samples too; a reader that follows it refreshes, takes new signals and goes on from its cursor's position.
