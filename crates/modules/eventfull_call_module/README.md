# eventfull_call_module

The author's kit for calls from a menu: a person chooses an entry of the module, and the module does one act.

- `Module`: the calls of a module and its menu entries, served as the contract `eventfull_call_api`, in an app or in a program of
  its own (`eventfull_call_program`).
- `Module::call`: one call, as an async function that takes what was clicked (`Called`) and a `Desk`.
- `Desk::report`: says what the call does now. A call without a report for 10 s is ended.
- `settings`: a settings group out of a call.
- `done`, `unfit` and `failed`: the answers in their usual form.

A module that is a program is started for each call and ended after it, so it keeps nothing between two calls. A call may be cut
off at any point: a file is written beside and renamed when it is whole.

The kit refuses a call it does not have, a click of a newer kind and settings that were not sent, before the author's function runs.
`eventfull_call_testkit` has `check_calls`, the test every module passes.
