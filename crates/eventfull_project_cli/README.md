# eventfull_project_cli

`eventfull-project`: looks after eventfull project files (`.wwt`, or a folder of pieces).

```sh
eventfull-project check capture.wwt
eventfull-project check --all *.wwt
```

`check` says whether a project's state holds every call its entries make. It only reads: no lock, no byte changed, also
while another program writes the project. Every call the state lacks is listed with its place and its time.

| Exit | Meaning |
|---|---|
| 0 | whole |
| 1 | damaged: the state lacks calls or differs from what the calls make |
| 2 | can't be told: the first pieces were trimmed or pruned, entries are damaged, or a newer eventfull wrote some |
| 3 | not checked: no such file, or no project |

Of several projects the worst counts: 1, then 3, then 2. A wrong command line exits with 2 as well, its usage on stderr.

The work is `eventfull_store::check`'s.
