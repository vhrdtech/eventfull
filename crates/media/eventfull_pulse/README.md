# eventfull_pulse

A small client of PulseAudio's native protocol, in Rust alone. PipeWire serves the same protocol (`pipewire-pulse`), so it reaches the sound server of nearly every Linux desktop. `eventfull_audio_alsa` captures shared through it.

- `Address::find` and `Cookie::find`: the server's local socket and the user's cookie, from the environment. A server on another machine is never used.
- `Client`: the server's name, its sources, the programs that record from them, a record stream, and what changes meanwhile.
- `tag` and `message`: the protocol's values and messages, without a socket.

What the server sends is not trusted: a message has at most 1 MiB, a block of samples 256 KiB, a list 1,024 entries, and memory grows with the bytes that came, never with a length announced. A server that does not answer within two seconds is given up. Shared memory is never agreed on.

The client changes nothing on the server: it sets no volume, no mute and no default.

`cargo run -p eventfull_pulse --example sources` prints the server's name and its sources, and opens no stream.

Feature `fakes` has `FakeServer`, a scripted server over socket pairs, and `fuzz::messages`, the body of the fuzz target `pulse-messages`; its corpus is in `seeds/`.
