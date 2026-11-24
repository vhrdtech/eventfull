# eventfull_testfork

Tests only, unix: `HeldChild`, a child process forked from a test and held, keeping the test's descriptors open until dropped. The race between an application's fork and its exec then happens every time, with no sleep and no retry.

The child only reads a pipe and exits with `_exit`: nothing of the parent runs in it. Its `unsafe` code (fork, pipe, `_exit`) has a `SAFETY:` comment on each block; spirit_level.toml's map marks it unsafe.

It depends on `libc` only and is a dev-dependency of `eventfull_store`.
