# eventfull_marks_api

The contract between a window and whoever answers it about a project, in one program or on another PC.

- `Ask`: the project, its clocks, tracks, runs, user items, the items of lanes, the definitions of types.
- `Page`: a part of an answer. Each names the version of the project it is of; the pages of one answer are of one version.
- `Stamp`: what an answer held. An ask that names it is answered `Same` while nothing of the answer changed.
- `Up` and `Down`: the messages of a link, numbered both ways, with what the other side has taken.
- `News`: which tracks and runs moved. It carries no data; the window asks again with its stamps.
- `limits`: the most of everything. `Up::read` and `Down::read` check a message against them before anyone uses it.

A lane that may not be seen and one that does not exist are answered alike.

The wire line is `w0.0`: the design is still open. Two programs talk when the hash of the contract in their `Hello` is the
same.

The crate does no I/O, is `no_std` and builds for `wasm32-unknown-unknown`. Feature `std` adds the owned types and the
checks.
