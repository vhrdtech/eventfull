# eventfull_testfork

Tests only, unix: `HeldChild`, a child process forked from a test and held, keeping the test's descriptors open until dropped. The race between an application's fork and its exec then happens every time, with no sleep and no retry.

The child only reads a pipe and exits with `_exit`: nothing of the parent runs in it. This is the workspace's one crate with `unsafe` code (fork, pipe, `_exit`), each block with its `SAFETY:` comment.

It depends on `libc` only and is a dev-dependency of `eventfull_store`.
