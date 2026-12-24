# eventfull_export_base

What every export of eventfull shares. A source gives a table, a format writes it, a job carries it to a file.

- `Source`: typed columns with name, unit and description, and rows in pieces. `Samples`: samples at a rate, which `SamplesTable` turns into a table.
- `Value`: exact. An integer, a decimal, a ratio or a tick never passes through a float. "Not recorded" differs from zero and from an empty cell.
- `Format`: writes the pieces, and says before the export what it cannot hold exactly (`Loss`).
- `SampleFormat`: writes samples in the type they were recorded in, and refuses before the export what it would have to convert.
- `export`, `export_samples`: write beside the target and rename. A stop or an error leaves no half file and keeps the old one.
- `Options`: separator, decimal mark, line end, units, times, decimals, provenance.
- `Csv` and `Tsv`: the first formats. Heavy formats have crates of their own, such as `eventfull_export_xlsx`.
