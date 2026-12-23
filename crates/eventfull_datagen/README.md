# eventfull_datagen

Seeded synthetic event workloads for tests, UI demos and benches:

- bursty protocol traffic
- nearly and exactly periodic events
- video frames
- sparse events
- spans (back to back, with gaps, nested)
- CAN traffic with ids, data, warnings and errors (`can`)
- a type known only by its API bundle, and a later revision of it (`bundled`, `revised`)

Every generator is deterministic for a given seed.

```rust
let w = eventfull_datagen::bursty(100_000, 1);
assert_eq!(w.starts.len(), 100_000);
assert!(w.starts.is_sorted());
```

Ticks are `i64` on the clock each generator states (1 ns unless the name says otherwise).
