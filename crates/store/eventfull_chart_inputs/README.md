# eventfull_chart_inputs

Tracks read as the numbers that charts of timing and of protocols take: plain structs with times in seconds as `f64`, texts and indices. Each row keeps the number of its item, so a click on a mark leads back to the tape.

- `read_edges`: the edges of an edges track (`eventfull_edges`), or the starts of the items of any events track, as seconds from the first. Whole ticks are subtracted before the part of a tick is added, so jitter under a tick stays late in a recording.
- `read_exchange`: messages between partners from one or more tracks of one clock. A `Source` says where an item keeps its sender, receiver, name, id and fault, and which items ask and which answer. Answers and tries are matched here. `Exchange::answer_times` gives how long each answer took.
- `read_bus`: the frames of one track with their owner, an address or a message id.

Every read has a limit, takes the first items of the span up to it, and says in `left` how many it left out. A read blocks on the store: call it on a worker thread.

`EdgesRead`, `ExchangeRead` and `BusRead` are the same reads in steps: `step` reads the next items, and the rows so far can be shown in between. A view stops between two steps, and goes on with a new reader of the run when it has grown.
