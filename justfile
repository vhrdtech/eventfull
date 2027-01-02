# eventfull is a library workspace (eventfull_core, eventfull_timeline): apps depend on it by git.

# `just jobs=N <recipe>` caps build and test parallelism for that run (test, test-all, lint and anything they call);
# unset (the default) leaves CARGO_BUILD_JOBS / NEXTEST_TEST_THREADS as inherited, or as cargo's own default (the CPU
# count) when not set.
jobs := ""
export CARGO_BUILD_JOBS := if jobs != "" { jobs } else { env_var_or_default('CARGO_BUILD_JOBS', num_cpus()) }
export NEXTEST_TEST_THREADS := if jobs != "" { jobs } else { env_var_or_default('NEXTEST_TEST_THREADS', 'num-cpus') }

# The seed and failure persistence of every `proptest!` of the workspace are `.cargo/config.toml`'s (BUILD-12), so a
# plain `cargo test` or `cargo nextest run` is deterministic too, not only through `just`.

# A random seed for `just explore`; replay a failure with `just seed=12345 explore`
seed := `od -An -N8 -tu8 /dev/urandom | tr -d ' '`

# The description of a table, and the producers, whose runs save their settings, with the filter some of these name
saved_producers := "eventfull_dataset eventfull_field eventfull_bursts eventfull_edges eventfull_rate eventfull_filter eventfull_series_op eventfull_histogram eventfull_spectrogram"
# The folders of the crates of saved data, on stable wire_weaver lines, each after the crates whose types it names
saved_crates := prepend("crates/model/", "eventfull_time eventfull_core eventfull_look eventfull_orientation eventfull_marks_api") + " crates/view/eventfull_view crates/model/eventfull_audio_in crates/model/eventfull_camera_in " + prepend("crates/store/", saved_producers)
# Their snapshots as git pathspecs, quoted so that git, not the shell, matches a snapshot gone from the tree
saved_snapshots := append("/api_snapshots/*.ron'", prepend("'", saved_crates))

# Bare `just` only lists the recipes
default:
    @just --list

# The tests. `just test`: all of them (test-all). `just test --changed`: only the workspace crates changed against
# main and the crates that depend on them.
test *flags:
    {{ if flags == "--changed" { "changedtests run" } else { just_executable() + " test-all " + flags } }}

# Run it in a check checkout: it changes Cargo.lock there (`just test-against ve_basics 3e41f0f wire_weaver`).
# ALSO: shared git deps the library moved too, updated to their newest so the lock holds one revision of each.
# The tests with the git repo of library CRATE moved to commit REV, before that library's release
test-against crate rev *also:
    cargo update -p {{ crate }} --precise {{ rev }}
    {{ if also != "" { "cargo update -p " + replace(also, " ", " -p ") } else { "true" } }}
    just test-all

# Unit tests, the egui_kittest UI tests and the fuzz corpus replayed, then the doctests (nextest does not run those),
# the docs of a crate that uses a store (rustdoc proves its types Send and Sync, E0275 where that nests too deep),
# then a short run of every fuzz target
test-all:
    cargo nextest run --workspace --all-targets
    cargo test --workspace --doc
    cargo doc --no-deps -p eventfull_store_consumer
    just fuzz-smoke

# No other recipe builds the feature: `test`, `lint` and `coverage` pass while logweaver does not build on this eventfull.
# The gallery with its Trace switch (TL-382), on logweaver as Cargo.lock names it: clippy (`trace-build`), then its tests
trace: trace-build
    cargo nextest run --locked -p eventfull_gallery --features trace

# Red alone: logweaver does not build on this eventfull; the way out is in AGENTS.md, Consumers
trace-build:
    cargo clippy --locked -p eventfull_gallery -p eventfull_scenarios_app --features eventfull_gallery/trace --all-targets --no-deps -- -D warnings

# Every `proptest!` of the workspace on a random seed, printed so a failure can be replayed (`just seed=N explore`)
# or pinned as a fixed test; failure persistence stays off, so nothing lands in the checkout either way.
explore *flags:
    @echo "proptest seed: {{ seed }}"
    PROPTEST_RNG_SEED={{ seed }} cargo nextest run --workspace --all-targets {{ flags }}

# The pinned nightly of the fuzz recipes
nightly := "nightly-2026-11-19"
# cargo-fuzz builds for the host's own triple, not the one its binary was built for
fuzz_host_triple := `rustc -vV | sed -n 's/^host: //p'`
# libFuzzer's limits: 1 GiB of memory, no allocation over 128 MiB, 10 s an input; past one is a crash.
# The arguments of a fuzz recipe are libFuzzer's too and go after these, so they win: `just fuzz-module-shape -max_total_time=600`
fuzz_limits := "-rss_limit_mb=1024 -malloc_limit_mb=128 -timeout=10"

# Those of feed-store. One input of it writes, copies and reads whole runs: a seed at the limits takes 0.5 s in release and 20 s
# under the sanitizer, so only what takes far longer hangs
fuzz_limits_feed_store := "-rss_limit_mb=1024 -malloc_limit_mb=128 -timeout=120"

# Every fuzz target for 300 runs (the slow ones 30) from the seeds, new inputs in fuzz/smoke, emptied first: a smoke run, part of `just test` (eventfull_store_ops, eventfull_module_trial, eventfull_call_trial, eventfull_chart_trial, eventfull_film_trial, eventfull_pulse and eventfull_camera_v4l2 replay every seed)
[working-directory('fuzz')]
fuzz-smoke:
    rm -rf smoke && mkdir smoke
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} store-ops smoke ../crates/fixtures/eventfull_store_ops/seeds -- -runs=300 -max_len=1024 {{ fuzz_limits }}
    rm -rf smoke-unsaved && mkdir smoke-unsaved
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} unsaved-ops smoke-unsaved ../crates/fixtures/eventfull_store_ops/seeds-unsaved -- -runs=30 -max_len=320 {{ fuzz_limits }}
    rm -rf smoke-marks && mkdir smoke-marks
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} mark-ops smoke-marks ../crates/fixtures/eventfull_store_ops/seeds-marks -- -runs=30 -max_len=192 {{ fuzz_limits }}
    rm -rf smoke-shows && mkdir smoke-shows
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} show-ops smoke-shows ../crates/fixtures/eventfull_store_ops/seeds-shows -- -runs=30 -max_len=192 {{ fuzz_limits }}
    rm -rf smoke-shape && mkdir smoke-shape
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} module-shape smoke-shape ../crates/fixtures/eventfull_module_trial/seeds-shape -- -runs=300 -max_len=1024 {{ fuzz_limits }}
    rm -rf smoke-answers && mkdir smoke-answers
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} module-answers smoke-answers ../crates/fixtures/eventfull_module_trial/seeds-answers -- -runs=300 -max_len=1024 {{ fuzz_limits }}
    rm -rf smoke-calls && mkdir smoke-calls
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} call-answers smoke-calls ../crates/fixtures/eventfull_call_trial/seeds -- -runs=300 -max_len=1024 {{ fuzz_limits }}
    rm -rf smoke-frames && mkdir smoke-frames
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} feed-frames smoke-frames ../crates/fixtures/eventfull_module_trial/seeds-frames -- -runs=300 -max_len=512 {{ fuzz_limits }}
    rm -rf smoke-blocks && mkdir smoke-blocks
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} feed-blocks smoke-blocks ../crates/fixtures/eventfull_module_trial/seeds-blocks -- -runs=300 -max_len=512 {{ fuzz_limits }}
    rm -rf smoke-store && mkdir smoke-store
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} feed-store smoke-store ../crates/fixtures/eventfull_module_trial/seeds-store -- -runs=30 -max_len=512 {{ fuzz_limits_feed_store }}
    rm -rf smoke-pulse && mkdir smoke-pulse
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} pulse-messages smoke-pulse ../crates/media/eventfull_pulse/seeds -- -runs=300 -max_len=1024 {{ fuzz_limits }}
    rm -rf smoke-camera && mkdir smoke-camera
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} camera-replies smoke-camera ../crates/media/eventfull_camera_v4l2/seeds -- -runs=300 -max_len=4096 {{ fuzz_limits }}
    rm -rf smoke-drawing && mkdir smoke-drawing
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} chart-drawing smoke-drawing ../crates/fixtures/eventfull_chart_trial/seeds -- -runs=300 -max_len=1024 {{ fuzz_limits }}
    rm -rf smoke-film && mkdir smoke-film
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} film-damage smoke-film ../crates/fixtures/eventfull_film_trial/seeds -- -runs=300 -max_len=256 {{ fuzz_limits }}

# Fuzz the store: a memory store and a file store against the model, operations from bytes (CORE-129). The corpus
# grows in fuzz/corpus, a crash lands in fuzz/artifacts, both out of git; a finding goes to the seeds once fixed
[working-directory('fuzz')]
fuzz-store-ops *args:
    mkdir -p corpus
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} store-ops corpus ../crates/fixtures/eventfull_store_ops/seeds -- -max_len=1024 {{ fuzz_limits }} {{ args }}

# Fuzz unsaved runs: pushes, bounds, saves, discards and reads against the same runs written saved (CORE-188). The
# corpus grows in fuzz/corpus-unsaved, a crash lands in fuzz/artifacts, both out of git; a finding goes to the seeds once fixed
[working-directory('fuzz')]
fuzz-unsaved-ops *args:
    mkdir -p corpus-unsaved
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} unsaved-ops corpus-unsaved ../crates/fixtures/eventfull_store_ops/seeds-unsaved -- -max_len=320 {{ fuzz_limits }} {{ args }}

# Fuzz comments on the clocks of runs that go and come back: trims, saves, discards and a library (CORE-235). The corpus
# grows in fuzz/corpus-marks, a crash lands in fuzz/artifacts, both out of git; a finding goes to the seeds once fixed
[working-directory('fuzz')]
fuzz-mark-ops *args:
    mkdir -p corpus-marks
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} mark-ops corpus-marks ../crates/fixtures/eventfull_store_ops/seeds-marks -- -max_len=192 {{ fuzz_limits }} {{ args }}

# Fuzz puts prepared, shown and hidden by one entry: undo, redo, others' edits, compactions, trims and opens (CORE-259). The corpus
# grows in fuzz/corpus-shows, a crash lands in fuzz/artifacts, both out of git; a finding goes to the seeds once fixed
[working-directory('fuzz')]
fuzz-show-ops *args:
    mkdir -p corpus-shows
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} show-ops corpus-shows ../crates/fixtures/eventfull_store_ops/seeds-shows -- -max_len=192 {{ fuzz_limits }} {{ args }}

# Fuzz damaged and cut films: repaired, opened, read and copied, or refused (MOD-27). The corpus grows in
# fuzz/corpus-film, a crash lands in fuzz/artifacts, both out of git; a finding goes to the seeds once fixed
[working-directory('fuzz')]
fuzz-film-damage *args:
    mkdir -p corpus-film
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} film-damage corpus-film ../crates/fixtures/eventfull_film_trial/seeds -- -max_len=256 {{ fuzz_limits }} {{ args }}

# Fuzz a module's shape file: the reader and the settings models over untrusted bytes (MOD-7). The corpus grows in
# fuzz/corpus-shape, a crash lands in fuzz/artifacts, both out of git; a finding goes to the seeds once fixed
[working-directory('fuzz')]
fuzz-module-shape *args:
    mkdir -p corpus-shape
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} module-shape corpus-shape ../crates/fixtures/eventfull_module_trial/seeds-shape -- -max_len=4096 {{ fuzz_limits }} {{ args }}

# Fuzz what a module answers to a call from a menu: the client and the cleaning of the answer, never a hang (MOD-31). The corpus
# grows in fuzz/corpus-calls, a crash lands in fuzz/artifacts, both out of git; a finding goes to the seeds once fixed
[working-directory('fuzz')]
fuzz-call-answers *args:
    mkdir -p corpus-calls
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} call-answers corpus-calls ../crates/fixtures/eventfull_call_trial/seeds -- -max_len=4096 {{ fuzz_limits }} {{ args }}

# Fuzz what a module sends to the host: the client over untrusted bytes, an answer or an error and never a hang
# (MOD-7). The corpus grows in fuzz/corpus-answers, a crash lands in fuzz/artifacts, both out of git; a finding goes to the seeds once fixed
[working-directory('fuzz')]
fuzz-module-answers *args:
    mkdir -p corpus-answers
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} module-answers corpus-answers ../crates/fixtures/eventfull_module_trial/seeds-answers -- -max_len=4096 {{ fuzz_limits }} {{ args }}

# Fuzz the frames of a feed: the receiver against a naive model of its tracks (FEED-9). The corpus grows in
# fuzz/corpus-frames, a crash lands in fuzz/artifacts, both out of git; a finding goes to the seeds once fixed
[working-directory('fuzz')]
fuzz-feed-frames *args:
    mkdir -p corpus-frames
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} feed-frames corpus-frames ../crates/fixtures/eventfull_module_trial/seeds-frames -- -max_len=2048 {{ fuzz_limits }} {{ args }}

# Fuzz the blocks of a feed: honest blocks taken apart and changed, taken whole or refused by name (FEED-9). The corpus grows in
# fuzz/corpus-blocks, a crash lands in fuzz/artifacts, both out of git; a finding goes to the seeds once fixed
[working-directory('fuzz')]
fuzz-feed-blocks *args:
    mkdir -p corpus-blocks
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} feed-blocks corpus-blocks ../crates/fixtures/eventfull_module_trial/seeds-blocks -- -max_len=2048 {{ fuzz_limits }} {{ args }}

# Fuzz what a module's output does to a project: any items into the sink of a store, copied on and reopened (FEED-9). The corpus
# grows in fuzz/corpus-store, a crash lands in fuzz/artifacts, both out of git; a finding goes to the seeds once fixed
[working-directory('fuzz')]
fuzz-feed-store *args:
    mkdir -p corpus-store corpus-store-deep
    cp -rn corpus-store-deep/. corpus-store
    cargo +{{ nightly }} fuzz run -O --sanitizer none --no-trace-compares --target {{ fuzz_host_triple }} feed-store corpus-store ../crates/fixtures/eventfull_module_trial/seeds-store -- -fork=5 -ignore_timeouts=0 -ignore_ooms=0 -max_len=512 {{ fuzz_limits_feed_store }} {{ args }}

# The same target with the address sanitizer and the tracing of comparisons, about 30 times slower a run: it begins with 50
# files of the corpus by chance, as all of them take over an hour. What it finds goes to the corpus with the next run of either.
# The sanitizer keeps memory of its own, so the limit is 2 GiB
[working-directory('fuzz')]
fuzz-feed-store-deep *args:
    mkdir -p corpus-store corpus-store-deep
    cp -rn corpus-store-deep/. corpus-store
    rm -rf corpus-store-deep && mkdir corpus-store-deep
    find corpus-store -type f | shuf -n 50 | xargs -r cp -t corpus-store-deep
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} feed-store corpus-store-deep ../crates/fixtures/eventfull_module_trial/seeds-store -- -max_len=512 {{ fuzz_limits_feed_store }} -rss_limit_mb=2048 {{ args }}

# Fuzz what a sound server sends: every message of PulseAudio's native protocol over untrusted bytes (AUD-17). The
# corpus grows in fuzz/corpus-pulse, a crash lands in fuzz/artifacts, both out of git; a finding goes to the seeds once fixed
[working-directory('fuzz')]
fuzz-pulse-messages *args:
    mkdir -p corpus-pulse
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} pulse-messages corpus-pulse ../crates/media/eventfull_pulse/seeds -- -max_len=4096 {{ fuzz_limits }} {{ args }}

# Fuzz what a camera's driver answers: formats, controls and frames of Video4Linux from any bytes, no device opened
# (CAM-2). The corpus grows in fuzz/corpus-camera, a crash lands in fuzz/artifacts, both out of git; a finding goes to
# the seeds once fixed
[working-directory('fuzz')]
fuzz-camera-replies *args:
    mkdir -p corpus-camera
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} camera-replies corpus-camera ../crates/media/eventfull_camera_v4l2/seeds -- -max_len=16384 {{ fuzz_limits }} {{ args }}

# Fuzz a chart that a module sends: checked, drawn and clicked on (DATA-13). The corpus grows in fuzz/corpus-drawing,
# a crash lands in fuzz/artifacts, both out of git; a finding goes to the seeds once fixed
[working-directory('fuzz')]
fuzz-chart-drawing *args:
    mkdir -p corpus-drawing
    cargo +{{ nightly }} fuzz run -O --target {{ fuzz_host_triple }} chart-drawing corpus-drawing ../crates/fixtures/eventfull_chart_trial/seeds -- -max_len=4096 {{ fuzz_limits }} {{ args }}

# Where the coverage build goes; the CLI tests find their binaries there by CARGO_TARGET_DIR
cov_target := justfile_directory() / "target/llvm-cov-target"

# The tests of a page: in Node, on wasm32. Its runner has to be of the version of the wasm-bindgen in the lock file.
web-test:
    #!/usr/bin/env bash
    set -euo pipefail
    version=$(awk '/^name = "wasm-bindgen"$/ { getline; gsub(/version = |"/, ""); print }' Cargo.lock)
    runner="$PWD/target/web-test/$version"
    if [ ! -x "$runner/bin/wasm-bindgen-test-runner" ]; then
        cargo install --quiet --locked wasm-bindgen-cli --version "$version" --root "$runner"
    fi
    export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER="$runner/bin/wasm-bindgen-test-runner"
    cargo test --locked -p eventfull_takes_trial --target wasm32-unknown-unknown --test it

# nextest (unit tests, the egui_kittest UI tests, the fuzz corpus replayed) under cargo-llvm-cov, which needs the
# llvm-tools component. Doctests are not measured: cargo-llvm-cov runs them only on a nightly rustdoc.
# Tests end programs by force, and one ended while it writes its profile leaves a broken file: it is told and left out.
# Line coverage of the tests: target/coverage/lcov.info, and the table per crate in target/coverage/summary.md
coverage:
    mkdir -p target/coverage
    CARGO_TARGET_DIR={{ cov_target }} CARGO_LLVM_COV_TARGET_DIR={{ cov_target }} cargo llvm-cov nextest --failure-mode all --workspace --all-targets --lcov --output-path target/coverage/lcov.info
    cargo run -q -p eventfull_coverage -- target/coverage/lcov.info > target/coverage/summary.md
    cat target/coverage/summary.md

# Checks only, never edits (`cargo fmt --all` fixes formatting, `spl check --fix` the exact spirit_level fixes):
# spirit_level (its lints run rustfmt and clippy too), then the evolution check of saved data, with the snapshots on
# main left as they are, then the Windows-only crates
lint: && evolution windows
    spl check

# The Windows-only crates and the module crates built and linted for x86_64-pc-windows-msvc through cargo-xwin (it fetches the MSVC CRT and
# Windows SDK once); a part of `lint`
windows:
    cargo xwin clippy --target x86_64-pc-windows-msvc -p eventfull_audio_wasapi -p eventfull_audio_check_cli -p eventfull_camera_check_cli -p eventfull_camera_v4l2 -p eventfull_module_api -p eventfull_feed_api -p eventfull_feed -p eventfull_module -p eventfull_module_host -p eventfull_module_trial --all-targets -- -D warnings

# The evolution check of saved data, then main's snapshots left as they are (a part of `lint`, a CI job of its own)
evolution:
    cargo run -q -p eventfull_evolution -- check {{ saved_crates }}
    git diff --exit-code --stat --diff-filter=MD "$(git merge-base origin/main HEAD)" -- {{ saved_snapshots }}

# eventfull_core embeds its version's snapshot, so a tagged tree builds only with them. eventfull_evolution compiles
# none of them and runs while eventfull_core lacks that snapshot.
# The release's files: the snapshots of saved data and the examples' shape files at the new version (perch release, before commit and tag)
release-files: && example-shapes
    cargo run -q -p eventfull_evolution -- save {{ saved_crates }}

# A shape file holds the version of the kit, so each version bump makes these stale.
# Write the shape files of the example modules of docs/modules.md (then commit them)
example-shapes:
    cargo build -q -p eventfull_example_call -p eventfull_example_chart -p eventfull_example_pipeline -p eventfull_example_reader -p eventfull_example_step
    target/debug/selection_call --shape
    target/debug/ladder_chart --shape
    target/debug/example_pipeline --shape
    target/debug/thermolog_reader --shape
    target/debug/smoothing_step --shape
    cp target/debug/selection_call.shape crates/fixtures/eventfull_example_call/
    cp target/debug/ladder_chart.shape crates/fixtures/eventfull_example_chart/
    cp target/debug/thermolog_reader.shape crates/fixtures/eventfull_example_reader/
    cp target/debug/smoothing_step.shape crates/fixtures/eventfull_example_step/
    cp target/debug/example_pipeline.shape crates/fixtures/eventfull_example_pipeline/

# Refresh the kittest image snapshots after an intended visual change (then commit tests/snapshots/*.png)
snapshots:
    UPDATE_SNAPSHOTS=1 cargo nextest run -p eventfull_timeline --test ui
    UPDATE_SNAPSHOTS=1 cargo nextest run -p eventfull_gpu --test it
    UPDATE_SNAPSHOTS=1 cargo nextest run -p eventfull_gallery --test it snapshots::

# Render the ww_tape book's data figures into crates/apps/eventfull_book_shots/shots on llvmpipe (then commit them)
book-shots:
    LIBGL_ALWAYS_SOFTWARE=1 cargo run -p eventfull_book_shots

# The window: the scenarios and the UI elements' pages; `just scenarios crash-recovery` opens it running that scenario
scenarios *args:
    cargo run -p eventfull_scenarios_app --features trace --profile deploy -- {{ args }}

# The scenarios headless, without egui: `just scenarios-run --size bench --json report.json` for their report
scenarios-run *args:
    cargo run -p eventfull_scenarios_run --profile deploy -- {{ args }}

# The libraries are taken by apps through git, and the other binaries are run with cargo.
# Put `ef` on PATH, which tells what a project file or tape holds (cargo puts it in ~/.cargo/bin)
install:
    cargo install --locked --profile deploy --path crates/apps/eventfull_project_cli

# Bring this checkout up to main: refuses on local changes, then pull, build, test
deploy:
    test -z "$(git status --porcelain)" || { echo "local changes, refusing to deploy"; exit 1; }
    git pull --ff-only
    just install
    just test
