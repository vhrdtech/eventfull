# eventfull_call_api

The contract by which an entry in a menu of the app calls the module that offers it, as wire_weaver types. The entry is in the
module's shape file (`Runs::Call` of `eventfull_module_api`), so the app shows it without starting the module.

- `CallModuleApi`: one method, `call`. It takes a `Called` and answers with `CallDone` or `CallFault`.
- `Called`: the name of the call, what was clicked (`Clicked`) and the settings that the call reads.
- `Calls`: the calls of a module, as its shape carries them. `Calls::of` reads and checks them, and that each entry names one.
- `CalledOwned::check`: a call within the limits. The host asks it before it sends, the kit before it works.
- `CallDoneOwned::cleaned` and `CallFaultOwned::cleaned`: every answer goes through them before a person sees it.

A module is told the kinds of a track, spans, column names with their units, the number of rows and the API of a device. It is
never told the name of a track, a table, a file or a clock.

A call is for an act. A module that needs rows, items or bytes gets them by a work of another contract.

The crate does no I/O, is `no_std` and builds for `wasm32-unknown-unknown`. Feature `std` adds the owned types, the check and the
cleaning, `local` the async trait `CallModule`.
