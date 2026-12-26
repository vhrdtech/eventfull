# eventfull_chart_host

The app's side of charts from modules (`eventfull_chart_api`). Nothing a module sends is drawn before all of
it is checked. That guards the picture. Code that is built into the app can do all the app can, so a module nobody knows runs as a
program of its own.

- `Source`: a module. All tiles of a module come from one source, else their calls wait for each other inside the program
  while the time of each runs.
- `Tile`: one chart of a module. `ask` and `show` return at once, whatever the module does.
- `Ask`: a request with its rows, the app's keys, and the app's chart where the module draws over it.
- `Picture`: a checked drawing as a chart of `ve_chart`, laid out once.
- `Drafter`: one drawing without a thread, for an app that has threads or an executor of its own.
- `Rights`: whether clicks may set properties of devices. Off unless a person allowed it twice.

## What a tile shows

- A source draws one picture at a time, for one tile after the other. Of the asks of a tile only the newest is kept.
- The last good picture stays until a newer one is there. `State` says whether it is old: late after 1 s (`LATE`), or
  failed, with a reason that can be shown as it is.
- A picture has 30 s (`WORK_MAX`), looked at between two calls. A single call has the limit of the contract, which ends a
  program. A module in the app that never returns keeps one thread, and its tiles stay late.
- Nothing wakes the app because time passed: while a tile is `Waiting`, look again after `LATE`.

What the app adds:

- The head of the tile, or the legend of an overlay, says which module drew it: `Source::name`.
- A picture was laid out once, at the size it was asked for. At another size `Drawn::lay_out` may refuse it; then say so.
- For an overlay whose chart changed meanwhile, `Picture::over` puts the marks on the chart of now. Where that is refused,
  the app draws its own chart alone.

## What a click does

- `Tile::card` gives the lines of the module and what a click does. Show both: the lines alone may promise something else.
- `Tile::deed` asks again at the click, with what is there at that moment, and gives only what the card on the screen said. The
  app does it, never the module.
- A property is set only with both parts of `Rights`, from the picture the person saw, while that is not old, and never from
  an overlay. Before it, the app says in its own words which device, which property and which value. Where it waits for a yes, it asks
  `Tile::still_may` after that.
- Without both rights a module is not told of any property.
