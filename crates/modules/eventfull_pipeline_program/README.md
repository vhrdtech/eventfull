# eventfull_pipeline_program

The `main` of a pipeline module of eventfull that is a program of its own:

```rust,ignore
fn main() -> std::process::ExitCode {
    eventfull_pipeline_program::run(module())
}
```

It serves the module on standard input and output, and runs its one job on a thread of its own. So it
answers the calls of the app also while a batch is at work. The engine is that of `eventfull_pipeline`, as in an app.
