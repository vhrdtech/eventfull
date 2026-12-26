# eventfull_chart_testkit

What chart modules are tested with. Development dependency only.

- `check_charts`: every chart of a module over made tables, plain and awkward, whole and cut into rows, in tiles of several
  sizes, stopped at every call. An app must take each drawing and be able to lay it out.
- `check_charts_program`: the same for a module that is a program of its own.
- `asked` and `draw`: one picture, for a module's own tests of what is drawn.
- `under`: a chart of the app for overlays.

Each fails the test with what the module did.
