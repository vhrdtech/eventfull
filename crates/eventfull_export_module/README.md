# eventfull_export_module

The author's kit for export modules of eventfull. A format is a `Format` (what it is, what it cannot keep) and a `Writer`
(blocks in, bytes out). The kit serves the contract `eventfull_export_api` with them: it checks requests and blocks, runs
several exports side by side and hands the bytes out in steps.

- `Format`, `Writer`, `Files`, `OutFile`: what an author writes against. `OutFile` is `Write + Seek`.
- `Module`: one or more formats as a module, for an app to call directly.
- `settings`: the settings groups that formats share, such as `eventfull.text`.
- `text`, `Cell`: exact numbers, times and cells as text. `losses`: the usual sentences about what a file does not keep.
