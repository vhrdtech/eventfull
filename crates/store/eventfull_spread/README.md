# eventfull_spread

The spread of a whole track: how often which values come. It counts the fields of an events track, the samples of a series or the cells of a grid.

- `Spread`: what was counted of one field or channel. Least, middle, 95 %, most and mean, bins on a linear and a log scale, and what holds no number, counted apart: NaN, infinities, absent and unread.
- `Counter`: reads a track in bounded pieces and counts it, up to what it holds now. Called again on a run being written, it goes on where it was.
- `Job`: a `Counter` on a thread of its own, with progress, partial results, cancel, and a live run followed until it closes.

The bins need no range given beforehand: their width doubles as values further out come, so one read of the track is enough.
