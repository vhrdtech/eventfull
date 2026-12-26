# eventfull_chart_host

The app's side of charts from modules (`eventfull_chart_api`). No module is trusted, in the app or as a program of its own:
nothing it sends is drawn before all of it is checked.

- `Tile`: one chart of a module. `ask` and `show` return at once, whatever the module does.
- `Ask`: a request with its rows, the app's keys, and the app's chart where the module draws over it.
- `Picture`: a checked drawing as a chart of `ve_chart`, laid out once.
- `Drafter`: one drawing without a thread, for an app that has threads or an executor of its own.
- `Rights`: whether clicks may set properties of devices. Off unless a person allowed it twice.

## What a tile shows

- One picture is drawn at a time. Of the asks that come meanwhile only the newest is kept.
- The last good picture stays until a newer one is there. `State` says whether it is old: late after 1 s (`LATE`), or
  failed, with a reason that can be shown as it is.
- A picture has 30 s (`WORK_MAX`), looked at between two calls. A single call has the limit of the contract, which ends a
  program. A module in the app that never returns keeps one thread, and its tile stays late.

What the app adds:

- The head of the tile, or the legend of an overlay, says which module drew it: `Tile::maker`.
- For an overlay whose chart changed meanwhile, `Picture::over` puts the marks on the chart of now. Where that is refused,
  the app draws its own chart alone.

## What a click does

- `Tile::card` gives the lines of the module and what a click does. Show both: the lines alone may promise something else.
- `Tile::deed` asks again at the click, with what is there at that moment. The app does it, never the module.
- A property is set only with both parts of `Rights`, from the picture the person saw, while that is not old, and never from
  an overlay. Before it, the app says in its own words which device, which property and which value.
