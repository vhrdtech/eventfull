# eventfull_packets_ffmpeg

FFmpeg over the packet tracks of [`eventfull_packets`](../eventfull_packets): packets that FFmpeg demuxes or encodes go onto a track, and a track goes to its decoders.

- `PacketTape` routes a `Pump`'s streams (`PacketSink`), `EncodedTape` an encoder's packets (`PacketOut`), each to an `eventfull_packets::PacketWriter`. `PacketIn` is one packet in FFmpeg's plain data, which `PacketWriter::push` takes too.
- `TapePackets` is a run's packet tracks as a `PacketSource`: the pump, the video and sound readers and the player decode from the mapped stream file, each packet a `PacketBytes` over the mapping. It seeks through the keys and follows a run while it is written.
- `LiveTape` takes a live stream's segments apart from their container and keeps its last minutes in memory; `LiveReader` gives players the packets as media sources.
- `to_tape`, `from_tape` and `frame_type` convert a stream's parameters and a packet's type.

The crate needs FFmpeg's development files, as `eventfull_ffmpeg` does. An app that only writes or reads tracks takes `eventfull_packets` alone.
