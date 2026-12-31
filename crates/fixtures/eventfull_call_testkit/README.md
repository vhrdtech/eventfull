# eventfull_call_testkit

What modules that are called from a menu are tested with. Development dependency only.

- `check_calls`: an app takes the shape, and each call refuses what no call may take. No function of the module runs, so nothing is
  done.
- `check_calls_program`: the same for a module that is a program of its own.
- `call_of`: a call with what was clicked and the module's default settings.
- `run_call`: does one call, and gives its answer and its reports as an app shows them.
- `check_stops`: does one call again and again, each time cancelled one wait later. The module must be settled at once.

`run_call` and `check_stops` do what the call does, without the confinement of an app: give them calls that harm nothing.

Each fails the test with what the module did.
