# eventfull_store_consumer

Tests only: what an application does with a store, compiled and documented at the compiler's default depth of proofs.

- `src/lib.rs` leaves `recursion_limit` at its default of 128. It holds a store and its handles in public types and moves them to threads.
- `tests/it/main.rs` proves the handles of a store `Send`, and `Sync` where they are, at a limit of 96, so an application always has 32 levels for types of its own.
- It depends on `eventfull_store` only. `just test` compiles it and runs `cargo doc` of it.

A failure here (E0275, "overflow evaluating the requirement") means that a type of `eventfull_store` leads too deep. The way out is a
`Hidden` or a `HiddenArc` (`eventfull_store/src/hidden.rs`) where the type holds what it shares, never a higher limit.
