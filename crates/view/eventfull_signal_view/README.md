# eventfull_signal_view

Digital signals as lanes, without egui: what a lane of logic levels shows and where (TL-394).

- `LogicRow`: a signal and what was read of it, in tiles on a grid of ticks, so a pan reads only what comes into view.
- `LogicLane`: rows laid out over a time axis: 0, 1, Z, unknown and weak levels, buses with their value, gaps.
- `ScopeStrip`: many signals as one strip that shows where something changes or is unknown.
- `ValueStyle`: how the value of a bus is written.
- `neighbours`, `at_tick`: the next and the previous stop of a jump, and what a signal is at a tick.

It reads through `eventfull_signal::SignalRead` only.
