# eventfull_table_client

The app's side of a step or reader module that is a program of its own: `StepProgram` and `ReaderProgram`.

Each starts what the person allowed (`eventfull_module_host`) and puts a limit on every call. It is a module of its contract, as one
built into the app is. So `eventfull_table_host` runs either without a difference.

`ReaderProgram::attach` attaches the block feed for a recording. Its carrier works only while it is polled, also during a call.

`ReaderProgram::over` takes a process that the app started and confined itself. It is for the app's own program only: no allow list is
asked, and the app answers for what the process may do. A module of others comes only by `ReaderProgram::start`.
