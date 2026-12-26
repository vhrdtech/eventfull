# eventfull_export_arrow

Samples and events as an Arrow IPC file, which Polars, pandas, DuckDB and pyarrow open. It is not compressed, so it can be mapped into memory.

Samples have a row for each frame recorded:

- `run` is the number of the run in the list `eventfull.runs`. No batch holds rows of two runs.
- `frame` counts from the first frame of the run in the file, which is at `first_frame_ns`. Frames not recorded are counted and have no row, so a gap is a jump.
- One column per channel holds the stored numbers in the stored type; 24 bits are in 32. They are never scaled.

Events have `run`, `start` and `duration` from the start of the run, then a typed column per field. No duration: still open.

A field's metadata has its `unit` and `about`, and for a scaled channel `scale` and `offset` as fractions:

```text
value = stored * scale + offset
```

The schema's metadata has:

| Key | Value |
|---|---|
| `eventfull.version` | `1` |
| `eventfull.kind` | `samples` or `events` |
| `eventfull.title`, `eventfull.program` | what the data is called, and the program that wrote it |
| `eventfull.rate` | frames per second as a fraction, for samples |
| `eventfull.runs` | a JSON list: `run`, `name`, `track`, `source`, `clock_hz`, `start_unix_ns`, `first_frame_ns`, `facts` |
| `eventfull.facts` | a JSON list of facts of the whole export |

The footer's metadata, known once the data is written, has:

| Key | Value |
|---|---|
| `eventfull.rows` | a JSON list with the rows of each run |
| `eventfull.gap_count` | how many gaps there are |
| `eventfull.gaps` | a JSON list of `[run, first frame, frames]`, of the first 65,536 gaps |
