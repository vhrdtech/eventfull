# eventfull_module_trial

Tests only: `module_trial`, an honest module of the trial contract, `module_hostile`, one that misbehaves on request, and the
client that calls them. The tests of `eventfull_module` and `eventfull_module_host` are in `tests/it/`, because Cargo gives
a program its path only in the tests of its own package.
