# eventfull_home

An open project that answers windows, in its own program and over links.

- `Answerer`: one ask in, its answer in pages out, all of one version of the project, with stamps. Nothing is read again
  for an ask whose stamps still stand.
- `LocalSource`: a `ViewSource` over a store of the same program. It gives exactly what a window elsewhere would get, as
  its answers go through the same pages.
- `Home`: many windows over links, each answered within its `Grant`. The application hands it what came and the time, and
  asks for the next message and for when to ask again. `HomeLimits` says how much of it all there may be.
- `Grant`: the lanes, runs and user items a window may see, and whether it may ask questions or call the application. The
  default grants nothing. The application is asked for it before each message, so a change holds at once.

Nothing here starts a thread or reads a clock. The application says what time it is, and runs each `QuestionWork` where
it likes.
