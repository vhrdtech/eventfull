# eventfull_export_json

A table as one JSON object: `title`, `facts`, `columns` and `rows`, written in pieces, whole numbers digit for digit.

- A value not recorded is the text `n/a`, an empty cell is `null`.
- NaN and the infinities are the texts `NaN`, `inf` and `-inf`: JSON has no number for them.
- A row stands on a line of its own.
