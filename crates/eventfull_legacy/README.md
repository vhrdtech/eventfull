# eventfull_legacy

The in-memory event engine the timeline widget runs on today: `Track`, `Timeline`, segmentation, repeating sequences, the `TrackSink` dispatcher, `Ty` and `BinaryFormat`, moved here unchanged from `eventfull_core` when that crate became the contract types (CORE-63).

Nothing new may depend on it. It is deleted when the widget runs on the store (P2555#14nov-2105d, widget-on-store).
