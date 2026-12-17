# eventfull_dsp

Signal processing for eventfull's producers:

- `Fft`: an in-place radix-2 FFT of `Complex` f32 values, twiddles from libm.
- `Window`: rectangular, Hann and Blackman-Harris, coefficients from libm.
- `ShortTime`: one frame windowed and transformed, its power as a mean square per bin: one-sided for a real signal, both sides centred on 0 Hz for a complex one.

Every result has the same bits on every platform: libm, no SIMD, no platform maths. `no_std` with `alloc`; builds for `wasm32-unknown-unknown`. Moved from Zyablik's audio DSP (P2555#14nov-2106c), arithmetic unchanged.
