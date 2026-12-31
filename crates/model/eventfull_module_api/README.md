# eventfull_module_api

What a module says about itself, as wire_weaver types. A module is a separate program that serves a contract to an app:
an export format, a decoder, a machine.

- `Shape`: the module's id, label, version and licence, the contracts it serves, its settings groups, its needs, its menu entries.
- `Shape::read` reads a shape from bytes nobody vouches for and checks every length, count, id and text.
- `ModuleApi` is the trait a contract mounts in its API root, so that a started module gives its shape again.
- `Contract` holds what differs per contract and never crosses the wire: time limits, the safe stop, devices.

The crate does no I/O, is `no_std` and builds for `wasm32-unknown-unknown`. Feature `std` adds the owned types,
`local` the async trait `Module`, which a contract with a local trait of its own needs.

A contract on top of it:

```rust,ignore
#[ww_api_root]
pub trait ExportApi {
    /// What the module says about itself.
    ww_impl!(module: eventfull_module_api::ModuleApi);
    // the contract's own calls
}

pub const CONTRACT: Contract = Contract::new("eventfull_export_api", EXPORT_API_WIRE_VERSION, Duration::from_secs(60));
```
