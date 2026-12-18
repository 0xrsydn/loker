# Changelog

All notable changes to loker are listed here, newest first. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

Until 1.0.0 anything may change in a minor release. The interfaces to watch are
the CLI commands and flags, the MCP tools, the JSON contract in `schema/v1/`
(which stays additive) and the config file. A change to one of them is marked
**Breaking**.

## [Unreleased]

## [0.0.2] - 2026-12-18

### Added

- `lokerid` source for Indonesian job listings from Loker.id (`loker ingest lokerid`),
  included in `loker config init --country ID`.
- `dealls` source for Indonesian job listings from Dealls (`loker ingest dealls`),
  included in `loker config init --country ID`.
- `glints` source for Indonesian job listings from Glints (`loker ingest glints`),
  reusing unchanged stored details across runs and included in
  `loker config init --country ID`.
- `--accept-onsite` (`acceptOnsiteIn` in JSON/MCP) on `search` and `get`: on-site
  and hybrid jobs in cities you list now return `yes` instead of being dropped.
- Indonesian role titles, categories and `staf`/`staff` seniority rules in the
  role classifier and seniority parser.
- Release binaries come with build provenance attestations. Check one with
  `gh attestation verify loker-linux-x64 --repo 0xrsydn/loker`.

### Fixed

- `IngestParams.company` schema description no longer omits Recruitee,
  SmartRecruiters and Workable boards.

## [0.0.1] - 2026-12-17

The first release.

### Added

- `loker search` with a country and a UTC offset: every job gets a verdict of
  `yes`, `maybe` or `unknown` with the reason, and jobs you can't take are
  dropped. `--compact` returns results about a third of the size.
- Ingest from Himalayas, Jobicy, Remote OK, We Work Remotely and Y Combinator's
  board, and from company boards on Ashby, Greenhouse, Lever, Recruitee,
  SmartRecruiters and Workable. The same role from several sources becomes one
  job that keeps every link, and a listing its source drops is closed.
- `loker discover` finds company boards in Common Crawl and checks which are
  live.
- `loker mcp`, an MCP server over stdio, with the tools `search_jobs`,
  `get_jobs`, `list_roles`, `stats`, `sources_eval` and `verify_sources`.
- `loker skill show`, which prints a skill file for an agent, and `loker doctor`
  and `loker config init` for setup.
- Installs from a script (`install.sh`), npm, `cargo install` and Nix. Release
  binaries for Linux and macOS, on x64 and arm64, come with a `SHA256SUMS` file.

[Unreleased]: https://github.com/0xrsydn/loker/compare/v0.0.2...HEAD
[0.0.2]: https://github.com/0xrsydn/loker/compare/v0.0.1...v0.0.2
[0.0.1]: https://github.com/0xrsydn/loker/releases/tag/v0.0.1
