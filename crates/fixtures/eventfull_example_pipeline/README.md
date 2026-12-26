# eventfull_example_pipeline

The example pipelines of the [guide to modules](../../../docs/modules.md):

- `bursts` takes items: it joins pulses with short pauses into bursts, and gives the pauses as an output that can be off.
- `level` takes samples: the mean power of IQ over windows, and an item for each time the power is above a threshold.
- `names` has a text as its setting: rules that name pulses by their height. A mistake in it is told with its line and column.

`example_pipeline` is the module as a program. The tests run all of them in the app and as that program, over the same
tracks, and compare every item and every sample.
