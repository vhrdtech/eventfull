# Changelog

All notable changes to eventfull are recorded here, newest first. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). [FEATURES.md](FEATURES.md) holds the current status of
every feature; this file only records what changed. IDs in parentheses (`CORE-1`, `TL-1`) refer to FEATURES.md.

All crates share one version (`[workspace.package]`). History before the split is in
[IOWeaver](https://github.com/vhrdtech/io_weaver)'s own history (`crates/eventfull_core`,
`crates/eventfull_timeline`), carried over here with `git filter-repo`.

## [Unreleased]

### Changed

- Split `eventfull_core` and `eventfull_timeline` out of IOWeaver into their own repo, with history, as a
  standalone two-crate workspace. IOWeaver and RockFace now take it as a git dependency.
