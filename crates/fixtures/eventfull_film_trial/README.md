# eventfull_film_trial

Tests only: films that are damaged or cut off, and the body of the fuzz target `film-damage`.

- `damage` takes bytes, damages a small film as they say, and repairs, opens, reads and copies it.
- `seeds/` is the start of the fuzz corpus. `just test` replays it.
