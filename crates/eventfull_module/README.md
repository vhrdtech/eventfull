# eventfull_module

The kit for the author of a module: a separate program that serves a contract to an app of eventfull.

1. Implement the contract's local trait for a type of your own, with a `Described` as its module level.
2. Name the contract in `eventfull_module::serve!`, and call `served::run` in `main`.
3. Run work that takes long through `Described::long`: it reports, and a cancel reaches it.
4. Build it, run it with `--shape`, and ship the shape file it writes beside the program.

A module is one program file. The app runs a private copy of it, so a library or a data file beside it is not found: build what it needs in.

`eventfull_module_trial/src/bin/module_trial.rs` is a whole module.

| Argument | What the program does |
|---|---|
| none | serves on standard input and output until the app closes them |
| `--shape` | writes `<program>.shape` beside the program |
| `--check-shape` | fails when that file is missing or out of date |

Standard output carries the contract: print nothing there. Standard error is shown to the person.
