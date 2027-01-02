# eventfull_home

An open project that answers a window.

- `Answerer`: one ask in, its answer in pages out, all of one version of the project, with stamps. Nothing is read again
  for an ask whose stamps still stand.
- `LocalSource`: a `ViewSource` over a store of the same program. It gives exactly what a window elsewhere would get, as
  its answers go through the same pages.

Nothing here starts a thread or reads a clock. The application says what time it is, and runs each `QuestionWork` where
it likes.
