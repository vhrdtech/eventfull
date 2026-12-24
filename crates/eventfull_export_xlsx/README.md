# eventfull_export_xlsx

XLSX for the exports of `eventfull_export_host`.

- `Xlsx`: a table as a sheet. Numbers are number cells, text is text, a value not recorded is a grey `n/a`.
- A second sheet, `Parameters`, holds the table's facts and what each column is.
- A number a spreadsheet would round, such as an integer of more than 15 digits, is written as text and told before the export.
- Rows go straight into the archive as they come, so memory does not grow with the table. A table longer than a sheet goes on in the next one.
- Pure Rust: the XML is written here, the archive by `zip` over `miniz_oxide`. Nothing in it depends on the clock, so equal tables give equal files.
