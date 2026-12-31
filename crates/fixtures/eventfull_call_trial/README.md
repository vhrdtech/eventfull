# eventfull_call_trial

Tests only: modules that are called from a menu, and what the host makes of them.

- `honest`: calls with every kind of click, with settings, with reports, and one that waits until it is cancelled. Also as the
  program `honest_calls`.
- `Hostile`: a module that does not answer, reports for ever, ends in the middle of a call, ignores a cancel, reports after its
  answer, tries what it was not granted, and answers with texts that mislead. As the program `hostile_calls`.
- `answers`: the body of the fuzz target `call-answers`, a module's output with edits. Its seeds are in `seeds/`, in the form that
  `eventfull_module_trial::tampered` describes.
- `call_relay`: the app of the tests as the relay that confines a module.
