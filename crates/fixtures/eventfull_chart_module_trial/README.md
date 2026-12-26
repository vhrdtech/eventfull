# eventfull_chart_module_trial

Tests only: chart modules that show what the kit, the host and the programs do.

- `honest`: points of a table, coloured cells that show tracks, a supply whose click sets a limit where that is allowed, and
  an overlay. Also as the program `trial_charts`.
- `faulty`: charts that hang, panic, wait for ever or draw what they may not, caught by the kit, the host or the limit of a
  call. Also as the program `faulty_charts_program`.
- `Lying`: a module without the kit whose answers break the contract, caught by the host.
- `Gated`: a module whose calls wait until a test lets them go, for a tile whose module hangs.
