# eventfull_series_op

The series operator: a series track made from series tracks, as a run of its own. Its first operation takes one channel of a series of several (a sound's left channel, one value of an ADC's or a CSV import's N), its samples copied in their own type and scale.

- `SettingsOwned`: the operation (`Op`), an optional span of the input, the result's instance and label.
- `Producer`: reads the inputs' samples through the readers its caller refreshes, live (open frames included) or after the recording, and writes the result. The input's stretches (gaps, restarts, scale changes) carry over to the result.
