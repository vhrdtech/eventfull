# eventfull_export

Comment threads of an eventfull project, written out and read back.

- Markdown: review notes, a section per thread, with times and track names.
- CSV: a row per comment, for spreadsheets.
- JSON: the threads with their anchors, for agents and scripts.
- CSV import: time-only comments become new threads, all in one undoable entry.

An export takes a refreshed `eventfull_view::comments::CommentView`, so what its filter passes is what is written.
