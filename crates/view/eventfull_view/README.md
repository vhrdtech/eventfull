# eventfull_view

The view model of eventfull, without egui:

- one view's state (reference clock, visible window, cursor, hover, selection)
- a context several views share
- the saved layout as wire_weaver types
- the lane list built from track identities
- view commands by stable id
- edit intents turned into `eventfull_core` ops

The egui widget (`eventfull_timeline`) draws from it; a host, another view or an agent can read and set the same
state.
