# eventfull_spectrogram

The spectrogram producer: power spectra of a real or complex series track, written as a grid track over frequency for a heat-map lane.

- `Settings`: FFT size, window, overlap, time step, tile of bins, channel, engine. A rerun with other settings is a new run; its record names the settings and the input read.
- `Engine`: the arithmetic of whole time steps over contiguous samples, a time step's frames' power averaged, split over threads. `ExactEngine` (`eventfull_dsp::ShortTime`) has the same bits on every platform; `RustFftEngine` (rustfft, SIMD on x86_64 and aarch64) is faster and agrees within a relative error per bin of 1e-6 times the square root of the step's peak over the bin. Another engine is another run.
- `Stepper`: keeps the samples as they come and hands its engine the time steps they make.
- `Producer`: reads the input's sealed chunks without a copy, live or after the recording, and writes the result's run. It lags or backfills; it never holds up the recording.

A cell is a time step's linear power in one bin, as a mean square at full scale 1. The track's one fixed axis is `frequency` in hertz: a complex input's bins centred on 0 Hz, a real input's from 0 Hz to half the rate. Zoomed out in time, the summaries' mean is the averaged power and their maximum the max-hold. Zoomed out in frequency, the overviews average neighbouring bins. A lane shows decibels.
