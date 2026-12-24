# eventfull_export_can

Frames of one or more CAN buses as a candump log, as Vector's ASC and as pcapng for Wireshark.

- `Candump` writes `candump -L` lines, times in microseconds.
- `Asc` writes an ASC log, times from its start.
- `Pcapng` writes one interface per bus, times in nanoseconds.
- What a format does not hold is named before the export.
