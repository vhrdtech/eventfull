# eventfull_filter

The filter producer: the items of an events track whose numeric field passes a filter (CAN frames of IDs 0x100 to 0x10F), copied with their times, flags and payloads into an events track of a run of its own.

- `SettingsOwned`: the filter (`eventfull_field`'s `Filter`), an optional span of the input, the result's instance.
- `Producer`: reads the input's sealed items through the reader its caller refreshes, live or after the recording, and writes the items that pass. The result's run carries the API bundle of their type, so a reader decodes them as it does the input's.
- `Judge`: names the items that pass without copying them, for a lane to dim the others (`eventfull_view::filter`). It takes a bounded step at a time on a worker's thread, the window in sight first, and follows a live track; items whose field does not read are counted apart.
