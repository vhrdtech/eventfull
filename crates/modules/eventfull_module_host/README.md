# eventfull_module_host

The host of modules: programs of others that serve an app a contract. A module is somebody else's code, so everything
it says is checked, and nothing runs that the person did not allow.

- `find` lists the module folders and reads the shape file beside each program. It starts nothing.
- `AllowList` knows a module by the SHA-256 of its program and shape file together.
- `start` confines an allowed module, starts it without an environment and connects the contract's client.
- `Grants` holds what the person granted: memory, temporary files, the GPU, the network. All is off at first.
- `Running` limits each call, shows the reports of a long one, and ends the module with everything it started.
- `TokioTimer` is the clock of the runtime for what waits for a module.
- `over` takes a process of the app's own program that the app started and confined itself (`OwnProcess`, `OwnEnd`). It asks no allow list, so
  it is never for a module of others.
- `GroupModel` merges the settings of a group over its layers, by the model the module gives.

An app calls `relay_main` first of all in its `main` for one hidden subcommand: its own program confines itself and then
becomes the module.

On `wasm32-unknown-unknown` only shapes, the allow list and settings are built.
