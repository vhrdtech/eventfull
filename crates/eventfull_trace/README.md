# eventfull_trace

Prototype of the self-trace marks: an operation is marked once in code as a span (`span(&KIND)`), kept in its thread's buffer, and drained by a collector that writes the spans as tracks. Off, a mark costs one relaxed load.

The bench `eventfull_benchmarks trace` measures a mark off and on, the `tracing` subscriber beside it, and the timeline widget over a large store with the store's reads and parses marked.
