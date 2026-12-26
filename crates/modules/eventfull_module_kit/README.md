# eventfull_module_kit

What the authors' kits of all contracts share: `eventfull_export_module`, `eventfull_step_module`,
`eventfull_reader_module` and `eventfull_chart_module`. An author uses one of those, which give the names of this crate on.

- `About`: a module's id, name, version, licence, settings groups and needs. `Level` answers with them for any contract.
- `Group`: a group of settings, one struct with an id. `describe`, `value` and `read` turn it into bytes and back.
- `Jobs`: the works a module runs side by side, up to `JOBS_MAX`.
- `Numbers` and `share`: all rows that come in as numbers, and how much of a work is done.
- `Talk` and `Line`: a work written as one async function whose waits are the calls of the host.

It starts no thread, knows no runtime and builds for `wasm32-unknown-unknown`.
