# eventfull_export_program

Makes a program of the formats of `eventfull_export_module`, so an app can use them without having them compiled in:

```rust
fn main() -> std::process::ExitCode {
    eventfull_export_program::run(my_formats::module())
}
```

The app starts it and talks to it on its standard input and output. `my_module --shape` writes the shape file, which an app
reads before it starts anything. Test it with `check_program` of `eventfull_export_testkit`.
