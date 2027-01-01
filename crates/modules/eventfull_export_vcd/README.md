# eventfull_export_vcd

Levels and banks of digital signals as a VCD file that GTKWave, Surfer and PulseView open.

- `vcd` takes a track of levels, up to 1024 signals.
- `vcd-signals` takes a bank of digital signals over recorded blocks: its scopes, buses, `x` and `z`. A module adds it with `block_format(VcdSignals)`.
- A dump has four states: `L` is written as `0`, `H` as `1`, and `W`, `U` and `-` as `x`, which the losses say.
- A level not recorded is `x`.
- The timescale holds every tick exactly where one can.
- The last time of the file is the end of the span.
