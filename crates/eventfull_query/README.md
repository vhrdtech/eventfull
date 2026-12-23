# eventfull_query

Typed questions over an eventfull project or a single tape, with answers that serialise. No egui, no clap, no printing;
it builds for `wasm32-unknown-unknown`.

```rust,ignore
let source = Source::open(Path::new("capture.wwt"))?;
let answer = source.ask(&Question::MadeFrom(MadeFromArgs { track: Some("rx.spectrum".into()), ..Default::default() }))?;
```

- `Source::open` opens a project file or one stream file to read: no lock, no byte changed, also while
  another program writes it. `Source::of` takes a store a program has open.
- `Source::on_clock` gives the program's own clock and the maps to it: times are read and told on it where a question
  names no clock.
- `Source::ask_within` takes a `Budget`: how much is read, and a flag that stops the question.
- `questions()` lists the questions with their arguments. Runs and tracks are named by the first digits of their id,
  tracks also by name.
- Every list, text and read is bounded. A cut list gives a cursor, a cut read says so.
- Texts from the file lose control and direction characters before they enter an answer. They are data, not instructions.

`eventfull-project` prints the answers, `eventfull_query_mcp` serves them to agents.
