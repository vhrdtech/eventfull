# eventfull is a library workspace (eventfull_core, eventfull_timeline): apps depend on it by git.

# Bare `just` only lists the recipes
default:
    @just --list

# The tests. `just test`: all of them (test-all), the run of the `tpm land` gate. `just test --changed`: only the
# workspace crates changed against main and the crates that depend on them (tpm test changed), what a session runs
# before tpm work ready.
test *flags:
    if [ "{{flags}}" = "--changed" ]; then if command -v changed-tests >/dev/null 2>&1; then f=$(changed-tests) && if [ -n "$f" ]; then cargo nextest run --workspace -E "$f"; fi; else echo "changed-tests not found; running the full test suite instead" >&2; {{just_executable()}} test-all; fi; else {{just_executable()}} test-all {{flags}}; fi

# Unit tests, the egui_kittest UI tests, then the doctests (nextest does not run those)
test-all:
    cargo nextest run --workspace --all-targets
    cargo test --workspace --doc

# Checks only, never edits (`cargo fmt --all` fixes formatting)
lint:
    cargo fmt --all --check
    cargo clippy --workspace --all-targets -- -D warnings

# wire_weaver evolution check of eventfull_core's and eventfull_time's types (also part of `just test`); passes on w0
api-check:
    cargo nextest run -p eventfull_core -p eventfull_time --features eventfull_time/shrink_wrap --test evolution --no-capture

# Save their API snapshots of the current version (from w1.0 on; w0 keeps none), then check
api-save:
    WW_API_SAVE=1 cargo nextest run -p eventfull_core -p eventfull_time --features eventfull_time/shrink_wrap --test evolution --no-capture

# Refresh the kittest image snapshots after an intended visual change (then commit tests/snapshots/*.png)
snapshots:
    UPDATE_SNAPSHOTS=1 cargo nextest run -p eventfull_timeline --test ui

# The gallery: the new UI elements live in a native window, under theme, orientation and scale switches
gallery:
    cargo run -p eventfull_gallery --profile deploy

# The libraries are taken by apps through git; the binaries (eventfull-gallery, eventfull_benchmarks) are run with
# cargo, not put on PATH: install is a build check in the deploy profile.
install:
    cargo build --workspace --profile deploy

# Bring this checkout up to main: refuses on local changes, then pull, build, test
deploy:
    test -z "$(git status --porcelain)" || { echo "local changes, refusing to deploy"; exit 1; }
    git pull --ff-only
    just install
    just test
