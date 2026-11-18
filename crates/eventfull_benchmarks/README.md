# eventfull_benchmarks

Benchmarks of event time representations: candidate codecs for the start ticks of a sealed chunk (raw i64,
fixed-width offsets, frame of reference, linear frame of reference, delta and delta-of-delta bit-packing and
varints, Elias-Fano), live append with a reorder window, bit layouts for SIMD decoding, and per-pixel rendering of a
timeline row. Workloads come from `eventfull_datagen`; real captures are read from a data folder when present.

```sh
cargo run --release -p eventfull_benchmarks -- run DATA_DIR --quick
cargo run --release -p eventfull_benchmarks -- series-ingest /tmp
cargo run --release -p eventfull_benchmarks -- summary-kernel
cargo run --release -p eventfull_benchmarks -- ruler
cargo run --release -p eventfull_benchmarks -- series-row ~/data/eventfull-bench [HOURS]
cargo run --release -p eventfull_benchmarks -- simd
RUSTFLAGS="-C target-cpu=x86-64-v3" cargo run --release -p eventfull_benchmarks -- simd
```

`simd` also times hand-written AVX-512 kernels (`src/simd_avx512.rs`: interleaved over 8 or 16 lanes, and
horizontal with VBMI byte permutes) when the CPU has AVX-512F, BW, VBMI and VBMI2, and hand-written AVX2 kernels
for the horizontal layout (`src/simd_avx2.rs`, pshufb byte gathers) when it has AVX2; elsewhere the scalar code runs.
On aarch64 it times hand-written NEON kernels (`src/simd_neon.rs`: horizontal with tbl byte shuffles, interleaved
over 8 lanes) instead.

Every codec is checked against the raw sequence before it is timed; `cargo test -p eventfull_benchmarks` runs the
same checks on small workloads.

`series-ingest SCRATCH` times one high-rate series through its `SeriesWriter` (complex i16 and i32, raw and delta
codecs, with and without summaries) in MB/s of sample bytes. `summary-kernel` times a single-pass kernel for the
level-0 summary nodes of complex i16 against ww_tape's `SeriesSummaries::push` on the same data.

Measured on build-1 (AMD Genoa VM, load 1.4 to 4.4, 16 Nov 2026), complex i16 raw with every summary, on ww_tape's
single-pass summary kernels (wire_weaver STD-133, cd108b96b):

| Into | Ingest | Plain writes of random bytes | `dd` of zeros |
|---|---|---|---|
| tmpfs | 878 to 902 MB/s | 3462 to 3792 MB/s | |
| btrfs `compress=zstd:1` on a shared virtio disk | 156 to 436 MB/s | 102 to 426 MB/s | 807 MB/s |

On that disk the ingest is as fast as the disk takes incompressible bytes. A compressing file system writes constant
bytes almost for free, so `dd` of zeros is no measure of it; the plain-write rows use random bytes for that reason.
With one piece and no sync until the finish, the pushes take 2.1 s for 2 GiB and the final sync takes 10 s.

`ruler` times the time ruler's layout (eventfull_view, frame 12) per frame: each style in both orientations at the
five zooms of frame 12 on a 2000 point ruler, and a true-time window over 100 000 idle and data stretches, against a
budget of 0.2 ms.

`series-row SCRATCH [HOURS]` times the series row's layout (eventfull_view, frame 4) on a 2000 point row over frame
4's phase currents: three `i16` channels at 48 kHz, 10 h by default. It writes the run into a new folder inside
SCRATCH, about 1.2 GB an hour (12 GB for 10 h), and deletes it when done; give a folder on disk, never `/tmp`.
Windows: the whole run, then zooms by 100, overlay and lanes in both orientations, against a budget of 3 ms, with
the store's read of the same nodes or samples alone beside them.

Measured on build-1, 19 Nov 2026, median ms of the row (horizontal overlay) and of the store alone:

| Run | Window | Read | Row | Store |
|---|---|---|---|---|
| 10 h | 36 000 s | level 3, 6 646 nodes | 13.1 | 11.1 |
| 10 h | 360 s | level 1, 16 885 nodes | 31.4 | 21.7 |
| 10 h | 3.6 s | level 0, 2 702 nodes | 5.1 | 4.0 |
| 10 h | 36 ms | 1 730 samples | 0.30 | 0.20 |
| 1 h | 36 s | level 0, 27 001 nodes | 36.6 | 31.4 |
| 1 h | 0.36 s | 17 282 samples | 0.68 | 0.16 |

Zoomed out the store's summary read takes about 1.1 to 1.7 µs a node, which keeps the row over budget
(P2555#19nov-0130). The 10 h rows ran again on 18 Nov 2026 with columns as fixed sample sets;
writing the run took 14 min.
