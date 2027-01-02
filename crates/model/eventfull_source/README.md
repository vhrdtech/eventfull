# eventfull_source

A project as a window sees it. The window does not know whether the project lies here or on another PC.

- `ViewSource`: a view says what it wants, then gets each answer with how fresh it is. `get` never waits for a network.
- `Answer`: the answer to one ask, whole. It is shared, and stays the same one while nothing of it changed.
- `Laid`: any source with the edits an app has made and not yet seen in an answer. An edit shows at once. It goes when
  an answer has it, or when the app says that it was refused.
- `Collect`: joins the pages of an answer and checks that they are what was asked for, of one version.
- `FarSource`: a `ViewSource` over a link to another PC. The application carries its messages. They may come late, twice and
  in another order, and the link may break and come again.
- `NewsLog`: what changed, kept for several readers.

Writing is the app's own: `ViewSource::call` carries bytes that only the app and its home know.

No threads, no I/O, no clock.
