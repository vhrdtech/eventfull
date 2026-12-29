# eventfull_module_client

The app's side of a module that is a program of its own, whatever contract it serves.

- `Program<C>`: a program the person allowed, started, with a limit for each call. It says how it ended.
- `Program::over`: the same over a process of the app's own program, which the app started and confined itself. Never for a module of others.
- `Level`: the calls every module answers, with the same limit.
- `link` connects a client without a program of the host, for a test.
- `client!` makes the client of a contract and a program type that the contract's own trait can be implemented for.

`eventfull_export_client` and `eventfull_table_client` are made with it.
