# eventfull_table_trial

Tests only: step and reader modules that show what the kits, the hosts and the programs do.

- `steps` and `readers`: honest modules, also as the programs `trial_steps` and `trial_readers`.
- `takes`: an honest reader of recordings, also as the program `trial_takes`. `faulty_takes`: one author's fault each.
- `faulty_steps` and `faulty_readers`: works that hang, panic, wait for ever or give what they did not announce, caught by the kit, the
  host or the limit of a call; also as the programs `faulty_steps_program` and `faulty_readers_program`.
- `LyingSteps` and `LyingReaders`: modules without the kit whose answers break the contract, caught by the host.
- `LyingTakes`: a reader of recordings whose answers, feed or frames break the contract.
