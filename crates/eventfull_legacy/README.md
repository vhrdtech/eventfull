# eventfull_legacy

The in-memory event engine the timeline widget runs on today: `Track`, segmentation, repeating sequences, a synthetic event generator, `Ty` and `BinaryFormat`, moved here from `eventfull_core` when that crate became the contract types (CORE-63). A `Track` is plain data with no locks or async runtime; sharing tracks between threads and processes is the store's job (`eventfull_store`).

Nothing new may depend on it. It is deleted when the widget runs on the store (P2555#14nov-2105d, widget-on-store).
