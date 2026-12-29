# Development

[ARCHITECTURE.md](../ARCHITECTURE.md) has the pipeline, the rules every change
follows, and when the design should change. Read it before changing the core or
adding a source. Coding agents start at [AGENTS.md](../AGENTS.md).

## Set up

You need Rust 1.88 or newer and a C compiler (SQLite is built in).

```sh
git clone https://github.com/0xrsydn/loker && cd loker
export LOKER_HOME="$PWD/.loker-dev"   # keep development away from your real ~/.loker
cargo run -- config init --country ID
cargo run -- ingest --all
cargo run -- search engineer --country ID --tz 7
```

With Nix, `nix develop` gives the pinned toolchain, sqlite, litestream and
secretspec, and `nix build` builds the binary reproducibly
(`./result/bin/loker`). With nix-direnv, `direnv allow` loads that shell on
`cd` and sets `LOKER_HOME` to `./.loker-dev` for you.

## Check a change

```sh
cargo test                                  # all tests, offline, a few seconds
cargo clippy --all-targets -- -D warnings
cargo fmt                                   # CI fails on unformatted code
python3 lint/comment_ratchet.py --check     # no new comments
nix flake check                             # what CI runs: release build, tests, clippy, rustfmt, comments
```

`lint/comment_ratchet.py --check` runs in `nix flake check` too: no file may
gain a comment line (see AGENTS.md).

## Layout

Every operation is defined once and every interface calls it the same way:

```
CLI flags ──┐                                     ┌── loker_core::api (search_jobs, stats)
MCP args  ──┼─► params (api::*Params) ─► App ─────┤   (+ sources_eval)
REST body ──┘   (later)                           └── loker_sources::ingest
```

Params and results are plain serde + schemars types in `loker_core::api` (contract
version 1). Adapters only parse input and render output, so `loker search --json`
prints exactly what the MCP tool returns as structured content.

| Crate | Role |
|---|---|
| `loker-core` | Domain model, eligibility verdicts, `normalize` (match keys, URLs, pay, locations), `dedup` (which listings are one job and what that job says, with no IO), the SQLite store that loads rows for those rules and writes their answers, and `api`: the typed v1 contract plus the store-only operations. No transport code. |
| `loker-sources` | Adapters (`fetch` + `transform` each): Himalayas, Jobicy, Remote OK, We Work Remotely, Loker.id, Dealls, Glints, Y Combinator, Workable (search and boards), Greenhouse, Ashby, Breezy, Lever, Recruitee, SmartRecruiters, Schema.org JSON-LD (`jsonld:<url>`); `Source` dispatch and `ingest`, the one fetch → transform → store path |
| `loker` | `App`, the handle every adapter holds; the CLI (`main.rs`) and MCP adapter (`mcp.rs`) |

`App::open_read_only(db, readers)` opens a copy of the database that something
else keeps up to date (a `sqlite3_rsync` replica) for reading only: a pool of
`readers` connections, no migrations, nothing written, and no `config.toml` or
home needed. It refuses a database written by another version of loker, and
adds `data_version` (when the last ingest finished), `job_status` (live,
closed, merged into another job, or unknown), `job_description` (the stored
Markdown) and `live_source_count` to the read methods.
[ARCHITECTURE.md](../ARCHITECTURE.md) has the details.

The v1 contract is committed as JSON Schemas in `schema/v1/` (`loker schema
--out schema/v1` regenerates them); a test fails if the code and the committed
files disagree, so contract changes are always deliberate.

## Tests

- `crates/loker-core/tests/`: dedup rules (order independence, blocked merges,
  a table of `dedup::cluster` cases),
  lifecycle (closing, reopening, truncated fetches, expiry with a moved clock),
  search (eligible jobs behind many ineligible ones, offset paging, every SQL
  filter against the rules it stands for) and storage (every JSON path the SQL
  reads still resolves).
- `eval/scale/` (manual): an older and a newer binary on copies of a real or
  synthetic database, the same results case by case, and their latency; and
  an offline replay of a real ingest, the same database from both.
- `crates/loker/tests/e2e.rs`: the real binary against a local stub serving one
  hand-written payload per adapter: ingest, idempotent re-runs, order
  independence, CLI = MCP parity, closing through a real fetch, `verify`,
  config-driven `ingest --all` (a failing source, a disabled one, a display
  name), and schema drift. `LOKER_FETCH_BASE` points every adapter at the stub (or at a
  caching proxy).

## CI

`nix flake check` builds the release binary, runs every test, runs clippy
with warnings denied and checks formatting with rustfmt; CI runs it on every
push and pull request. CI reads build dependencies from a public, signed Nix
cache on Cloudflare R2 (alongside cache.nixos.org), and pushes to `main` refill
it (`.github/push-nix-cache.sh`). Reads are public, through the
cache.rasyidanaf.com gateway (a Cloudflare Worker), every path is signed by
`loker-ci-1`, and if the cache is unreachable Nix builds instead. The push
uploads only what cache.nixos.org doesn't serve: crane's compiled
dependencies and the vendored crate sources; per-commit outputs (the binary,
clippy, fmt, the filtered source) would never be reused. It needs an R2 token
with write access (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`),
`R2_ENDPOINT` and the `loker-ci-1` signing key (`NIX_SIGNING_KEY`); without
them it does nothing, so forks still pass. `NIX_CACHE_TO=file:///tmp/cache`
tries it without touching R2.

## Installers

Three ways to install without a toolchain, all serving the same four release
archives, one per Rust target: `loker-x86_64-unknown-linux-musl.tar.gz`,
`loker-aarch64-unknown-linux-musl.tar.gz`, `loker-aarch64-apple-darwin.tar.gz`
and `loker-x86_64-apple-darwin.tar.gz`. The Linux ones are static musl
builds. Each archive unpacks to one directory, `loker-<target>/`, holding
`loker`, `LICENSE-MIT`, `LICENSE-APACHE`, `NOTICE` and `README.md`. Names carry
no version, so `releases/latest/download/<name>` always works; the tag carries
the version. `scripts/package-archive.sh` builds one, from the `dist` Cargo
profile (stripped, thin LTO), which only the release workflow uses.

- `install.sh` downloads the archive for the machine from a GitHub release,
  checks it against the release's `SHA256SUMS`, unpacks it, runs the binary
  once, and moves it into `~/.local/bin`. It needs `tar` and `gzip`, and
  names any missing tool before it downloads anything. It never prompts,
  because a script read from a pipe has no terminal to ask on: it detects the
  machine, and `--version`, `--dir` and `--target` (or their environment
  variables) override each choice. `sh install.sh --help` lists them. Help and
  an explicit install directory (`--dir`, `LOKER_INSTALL_DIR` or
  `XDG_BIN_HOME`, unless using `~`) work without `HOME` set, and an existing
  directory at the destination `loker` path is rejected. The binary is run
  from the install directory, not from the temporary one, so a `/tmp` mounted
  `noexec` does not fail the install. Its PATH hint resolves relative
  directories to absolute paths, shell-quotes them, and points zsh users to
  `$ZDOTDIR/.zshrc` when `ZDOTDIR` is set and non-empty. Fetch it from the
  release (`releases/latest/download/install.sh`), not from `main`, so it
  always matches the archives it installs. `LOKER_GITHUB_URL` points it at a
  mirror, or at a local server to try it, which is how the release workflow's
  `installer` job runs it on Ubuntu (x64 and arm64), macOS, Alpine (x64 and
  arm64) and Amazon Linux 2 before anything is published.
- The npm package (`package.json`, `scripts/`) holds no binary. Its
  `postinstall` (`scripts/install.js`) downloads the archive for the
  package's own version, checks it the same way, and reads the binary out of
  it with Node's built-in `zlib` and a small tar reader, so the package has
  no dependencies. Package managers that skip install scripts are covered by
  the launcher (`scripts/loker.js`), which installs on first run and logs to
  stderr, because stdout belongs to `loker mcp`. A package directory that
  cannot be written or run (a root-owned global install, a `noexec` mount)
  falls back to a per-user cache directory. `LOKER_BINARY_URL` installs a
  local file or another URL, an archive or a bare binary, with
  `LOKER_BINARY_SHA256` to check it. In a clone, `npm install` downloads
  nothing unless that is set. The `installer` job packs the package and
  installs it both ways, and checks that a wrong checksum is refused.
- `cargo install` and the Nix flake build from source.

## Releasing

1. Rename `## [Unreleased]` in `CHANGELOG.md` to the new version and date, add
   a fresh empty `## [Unreleased]` above it, and fix the two links at the
   bottom.
2. Set the same version in `Cargo.toml` (`[workspace.package]`), `Cargo.lock`,
   `package.json` and `README.md` (`## Status`), and commit. The release
   workflow fails when `Cargo.toml` and `package.json` differ, when the tag
   names another version, or when `CHANGELOG.md` has no entry for it. A tag
   with a hyphen, such as `v0.1.0-rc.1`, is published as a pre-release and does
   not become "latest".
3. Tag that commit and push the tag: `git tag -a v0.1.0 -m 'loker 0.1.0' && git push origin v0.1.0`.
   `.github/workflows/release.yml` builds the four archives, tries the
   installers on them, writes `SHA256SUMS`, and creates the GitHub release
   with them and `install.sh`.
   The release notes are that version's section of `CHANGELOG.md`. The
   release is created as a draft, gets every file, and is published last, so
   the install script's "latest" never points at a release that is half
   uploaded. The archives, `SHA256SUMS`, `install.sh` and unpacked binaries
   carry build provenance attestations.
   It also builds, without publishing, on a pull request that touches a
   manifest, the installers or the workflow.
4. Once `publish` succeeds, `publish-npm` runs on the `npm` GitHub Actions
   environment and publishes the npm package through npm Trusted Publishing
   (GitHub OIDC, no `NPM_TOKEN`), with npm provenance generated automatically.
   Approve the `npm` environment deployment when prompted. Hyphenated
   pre-release tags publish under `--tag next` so they never move `latest`.

### One-time npm Trusted Publishing setup

npm Trusted Publishing only attaches to a package that already exists on npm,
so the first release is bootstrapped once with `npm publish` from a maintainer
machine. After that:

1. In GitHub repository settings, create an environment named `npm` with
   required reviewers (and optionally restrict deployment branches/tags to
   `v*`).
2. On npmjs.com under the `getloker` package settings -> **Trusted Publisher**,
   add GitHub Actions with owner `0xrsydn`, repository `loker`, workflow
   filename `release.yml`, and environment `npm`.
3. Under **Publishing access**, select **Require two-factor authentication and
   disallow tokens** so only OIDC Trusted Publishing can publish new versions.
   (The workflow omits `registry-url` on `actions/setup-node` so no placeholder
   `_authToken` is written to `.npmrc`.)

### Checking a download

```sh
sha256sum --check --ignore-missing SHA256SUMS
gh attestation verify loker-x86_64-unknown-linux-musl.tar.gz --repo 0xrsydn/loker
gh attestation verify "$(command -v loker)" --repo 0xrsydn/loker
```

The install script and the npm package check `SHA256SUMS` themselves. The
attestation, for an archive or the unpacked binary, shows it was built by this repository's release
workflow from the tagged commit. The workflow's actions are pinned to commit
SHAs, and Dependabot proposes updates to them weekly.

## The README art

`docs/assets/banner.svg` and `docs/assets/social-preview.png` are drawn from
Koper's rig, which lives with the site's design system and not in this repo.
They are committed as files, so nothing here depends on it. The banner's words
are outlines, because an SVG shown on GitHub may not load a font.
