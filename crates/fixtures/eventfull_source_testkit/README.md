# eventfull_source_testkit

What a source of a window (`eventfull_source::ViewSource`) is tested with. For tests only.

- `World`: a small made-up project in memory, with runs, layers, clocks and user items to ask for.
- `Maker` and `Rig`: how a test puts the source under test before a store, and lets it settle.
- `MadeLink`: a link in memory that is late, repeats and reorders by seed, and loses what is on it when it breaks.
- `source_promises!`: the promises of `ViewSource` as tests of their own, over one maker.

A new kind of source writes a `Maker` for it and calls the macro. It passes the same tests as every other source, so a window does not notice which one it has.
