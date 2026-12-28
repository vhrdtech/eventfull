# eventfull_packets

Media packets on tape: one stream's compressed packets kept bit for bit in a run of an eventfull store, and decoded from there with no copy.

- The packet track: an events track in a stream file of its own. Each item is an `eventfull_core::Packet` (timestamps, frame type, group, the stream's setup where it starts or changes, side data, the bytes with FFmpeg's input padding), its start the packet's decode tick on the media clock. A frame's id is its stream and its presentation tick.
- The keys track: a small track in the project file, a `Key` per keyframe (the packet's item and frame type) at its presentation tick. A seek finds the IDR picture at or before a tick there, and a frame id the group it lies in (`Keys`, `find_frame`).
- `PacketWriter` writes one stream's packets and pushes a key once its packet's chunk is sealed, so the keys never name a packet a stop lost. `PacketTape` routes a `Pump`'s streams (`PacketSink`), `EncodedTape` an encoder's packets (`PacketOut`).
- `TapePackets` is a run's packet tracks as a `PacketSource`: the pump, the video and sound readers and the player decode from the mapped stream file, each packet a `PacketBytes` over the mapping. It seeks through the keys and follows a run while it is written, in the process or in a store open to read.
- `LiveTape` keeps the last minutes of a stream that comes in segments in memory, and `LiveReader` gives players its packets, frame index and reach. The stream's clock may jump or wrap: what comes goes on right after what is held.
- `Recovered` makes the two files agree after a stop: keys past the packets the stream file kept are cut, and a resumed writer pushes the keys of kept keyframes the keys track lost.

The crate links FFmpeg through `eventfull_ffmpeg`; the store does not.
