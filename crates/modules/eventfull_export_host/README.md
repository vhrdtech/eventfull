# eventfull_export_host

The app's side of every export of eventfull. It reads tracks in blocks, gives them to a module of the contract
`eventfull_export_api` and writes the bytes the module gives back. A module opens no file and learns no path.

- `Source`: a track read block by block. `Rows` builds the blocks of a table from cells and checks each row. `SamplesTable` shows samples as a table, for formats that take only tables.
- `Exporter`: `check` tells what a format would not keep and which files it makes; `export` writes them, `export_to` writes to buffers, `preview` gives the first rows as text.
- An export is whole or not there: each file is written beside its target and renamed at the end. A stop or an error leaves the old files, all of them. Only files that `Exporter::replacing` names are written over.
- An export leaves a hundredth of the disk free and stops where it would not.
- Every answer of a module is checked before it is used: names of files, which a system must not open as programs, places of bytes, lengths and texts.
- `to_file`: the same way to a file for what is not made by a module, such as a picture.
