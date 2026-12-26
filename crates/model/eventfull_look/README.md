# eventfull_look

How the items of a type are shown, as data. A module states a `Look` for each kind of item it makes, and an app shows them
without code of the module. A `Look` gives the line in a lane, a short label, the details, the class, the severity and the
fields.

- `Look`: the texts name the fields of an item by path, as `{address:x}`.
- `Look::check`: what an app asks before it uses the `Look` of a module nobody vouches for.
- Red comes from `severity` alone, never from a class. Who writes the items sets `FLAG_ERROR` and `FLAG_WARNING` by it, so a
  lane shows an error at any zoom.

The crate does no I/O, is `no_std` and builds for `wasm32-unknown-unknown`. Feature `std` adds the owned types.
