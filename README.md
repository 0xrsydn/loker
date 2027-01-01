<p align="center">
  <img src="docs/assets/banner.svg" width="880" alt="loker: jobs you can actually apply to. Koper, a suitcase, opens his lid to three job postings.">
</p>

<p align="center">
  <b>A self-hosted job aggregator that knows who can actually apply from where.</b>
</p>

<p align="center">
  <a href="https://github.com/0xrsydn/loker/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/0xrsydn/loker/ci.yml?branch=main&style=flat-square&label=CI&labelColor=0c2257&logo=github&logoColor=white"></a>
  <a href="#license"><img alt="License: MIT or Apache-2.0" src="https://img.shields.io/badge/license-MIT%20or%20Apache--2.0-1d3fe6?style=flat-square&labelColor=0c2257"></a>
  <img alt="Rust 1.88+" src="https://img.shields.io/badge/Rust-1.88%2B-1d3fe6?style=flat-square&labelColor=0c2257&logo=rust&logoColor=white">
  <img alt="SQLite, one file" src="https://img.shields.io/badge/SQLite-one%20file-1d3fe6?style=flat-square&labelColor=0c2257&logo=sqlite&logoColor=white">
  <img alt="MCP server" src="https://img.shields.io/badge/MCP-server-1d3fe6?style=flat-square&labelColor=0c2257&logo=modelcontextprotocol&logoColor=white">
  <img alt="Nix flake" src="https://img.shields.io/badge/Nix-flake-1d3fe6?style=flat-square&labelColor=0c2257&logo=nixos&logoColor=white">
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#use-it-from-an-agent">For agents</a> ·
  <a href="#documentation">Docs</a> ·
  <a href="https://tryloker.com">Hosted at tryloker.com</a>
</p>

loker pulls listings from job sites and company career boards into one SQLite
file, merges the same job seen on several sources, and records where each job
is open: worldwide, listed countries, a region, required or preferred time
zones. Then it answers searches from your point of view: "open to someone in
Indonesia at UTC+7", not just "remote".

```console
$ loker search backend --country ID --tz 7 --min-verdict yes --compact --limit 2
j_06078af562  Backend Developer — Bjak · mid [backend]
    yes: ID in ID, inside UTC+7..+9 · pay n/a
    https://himalayas.app/companies/bjak/jobs/backend-developer
j_0a0b748eed  Software Engineer I - Backend — Abnormal [backend]
    yes: ID in Asia · pay n/a · 1+ yrs
    https://weworkremotely.com/remote-jobs/abnormal-software-engineer-i-backend
2 of 22 result(s), 22 with every word (22 yes, 0 maybe, 77 unknown); more with --offset 2
```

*Loker* is Indonesian slang for job openings (*lowongan kerja*). The mascot is
Koper, a blue suitcase (*koper*) who opens when a job is open to you.

## Features

- **A verdict for you on every job.** Search with your country and UTC offset
  and each job says `yes`, `maybe` or `unknown`, with the reason. Jobs you
  can't take are dropped.
- **One job, not five listings.** The same role on an aggregator and on the
  company's own board becomes one job that keeps every source's link.
- **Many sources, one command.** Himalayas, Jobicy, Remote OK, We Work
  Remotely, Loker.id, Dealls and Glints (Indonesia) and Y Combinator's board,
  plus any company's Ashby, Breezy, Greenhouse, Lever, Recruitee,
  SmartRecruiters, Workable or Schema.org `JobPosting` JSON-LD careers page.
- **It finds the boards too.** `loker discover` reads Common Crawl for company
  boards and checks which are live.
- **Stale jobs close.** A listing its source no longer has is closed, and
  reopens if it comes back.
- **Built for agents.** An MCP server, compact results about a third of the
  size of full ones, and a skill file your agent can read.
- **Yours, and offline.** One SQLite file in `~/.loker`. No account and no API
  key needed.

## Quick start

Install the prebuilt binary (Linux and macOS, x86_64 and arm64):

```sh
curl -fsSL https://github.com/0xrsydn/loker/releases/latest/download/install.sh | sh
```

It asks nothing: it picks the binary for your machine, checks it against the
release's checksums, and installs to `~/.local/bin` without sudo. The Linux
binaries are static, so any distribution works. `--version`, `--dir` and
`--target` override its choices (`sh -s -- --help` after the pipe lists
them). Or pick another way:

```sh
npm install --global getloker     # or run it once: npx getloker --help
cargo install --locked --git https://github.com/0xrsydn/loker loker   # from source: Rust 1.88+ and a C compiler
nix profile install github:0xrsydn/loker
```

Then fill the store and search it. Use your own country code and UTC offset:

```sh
loker config init --country ID     # writes ~/.loker/config.toml with starter sources
loker ingest --all                 # fetches them into ~/.loker/loker.db
loker search backend --country ID --tz 7 --min-verdict yes
```

`loker doctor` checks the setup when something looks wrong.

## Usage

```sh
loker search golang rust kotlin                      # every word first, then partial matches
loker search --role ai,data --country ID --compact   # by role; `loker roles` lists them
loker search developer --seniority junior,intern     # by level
loker search backend --years 3                       # drops jobs that ask for more than 3 years
loker search engineer --posted-within 30 --sort newest
loker search --country ID --tz 7 --min-verdict yes --titles --limit 100   # everything you can apply to
loker get j_06078af562                               # full details for an id
loker ingest ashby:clera                             # one company's board
```

What the verdicts mean:

| Verdict | Meaning |
|---|---|
| `yes` | The posting says you can do it from where you are |
| `maybe` | Probably possible, not settled: it may be on-site, or your hours are outside the preferred ones |
| `unknown` | The posting doesn't say. Check it yourself |

The [command tour](docs/cli.md) has every command, and
[How loker decides](docs/concepts.md) explains the verdicts, merging and
closing.

## Use it from an agent

`loker mcp` serves the same search to any MCP client over stdio.

```sh
claude mcp add --scope user loker -- loker mcp   # Claude Code
codex mcp add loker -- loker mcp                 # Codex
```

Most other clients take a stdio server in their config file, in this shape:

```json
{ "mcpServers": { "loker": { "command": "loker", "args": ["mcp"] } } }
```

| Tool | What it does |
|---|---|
| `search_jobs` | Search, with a verdict and a reason per job when `country` is given |
| `get_jobs` | Full details for ids from a search |
| `list_roles` | The values `role` accepts |
| `stats` | How many jobs are stored |
| `sources_eval` | Coverage and overlap per source |
| `verify_sources` | A live check of the sources, storing nothing |

[MCP server](docs/mcp.md) covers the arguments and how to read the results.

### If you are an agent setting loker up

Run these in order.

1. `loker --version`. If it is missing, install it with the `curl` line
   under [Quick start](#quick-start), then put `~/.local/bin` on `PATH` if
   the installer says it is not.
2. `loker config init --country <ISO code>` with the person's country. It
   refuses to overwrite a config that exists; keep the one that is there.
3. `loker ingest --all`. It can take a few minutes. Run it once, not in a
   loop: the sources are other people's servers.
4. `loker doctor`. Each line is `pass`, `WARN` or `FAIL`, with the command
   that fixes it.
5. Add the MCP server with the line for your client above, or use the CLI
   directly.

Then search:

- Always pass the person's `country`, and `tz` (their UTC offset in hours) if
  you know it. Without `country` there are no verdicts.
- Browse short, then read the picks: `search_jobs` with `"view": "compact"`
  and `"minVerdict": "yes"`, then `get_jobs` with the ids you chose.
- Offer `maybe` jobs and say what is unsettled. Don't present `unknown` as a
  match.
- Keep `q` to the role and skills. Where the person lives goes in `country`,
  not in `q`.
- A short list is a good answer. If few jobs qualify, say so.

`loker skill show` prints a SKILL.md for the CLI that you can save where you
read skills.

## Configuration

Sources live in `~/.loker/config.toml`. An unknown key is an error, so a typo
never silently disables a source.

```toml
version = 1

[[sources]]
id = "himalayas"
country = "ID"         # only jobs open to Indonesia

[[sources]]
id = "greenhouse:binance"
remote = true          # remote-first: listed countries are where you can work from
```

`LOKER_HOME` moves the home directory. `contrib/systemd/` has a service and a
timer that ingest every 6 hours. See [Configuration](docs/configuration.md).

## Documentation

| Page | What is in it |
|---|---|
| [Command tour](docs/cli.md) | Every command, with examples |
| [Configuration](docs/configuration.md) | config.toml, running unattended, optional providers and their keys |
| [How loker decides](docs/concepts.md) | Merging listings, who can apply, when jobs close |
| [Finding company boards](docs/discovery.md) | `loker discover`: Common Crawl and web search |
| [MCP server](docs/mcp.md) | Clients, tools, the cheap flow for agents |
| [Development](docs/development.md) | Building, tests, CI, the crates |
| [ARCHITECTURE.md](ARCHITECTURE.md) | The pipeline and the rules every change follows |

## Status

Early: version 0.1.1. The CLI and the MCP server work today. The JSON contract
is versioned (`schema/v1/`) and changes to it stay additive. Until 1.0.0 a
minor release can break things; [CHANGELOG.md](CHANGELOG.md) says when it does.

## Contributing

Issues and pull requests are welcome at <https://github.com/0xrsydn/loker>.

```sh
git clone https://github.com/0xrsydn/loker && cd loker
cargo test                                  # all tests, offline, a few seconds
cargo clippy --all-targets -- -D warnings
cargo fmt
```

`nix flake check` runs everything CI runs, and `nix develop` gives the pinned
toolchain if you use Nix. Read [Development](docs/development.md) first, and
[ARCHITECTURE.md](ARCHITECTURE.md) before changing the core or adding a
source. Coding agents start at [AGENTS.md](AGENTS.md).

A read-only mirror is at <https://git.rasyidanaf.com/0xrsydn/loker>.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.

Copyright 2026 0xrsydn and the loker contributors. Copies and derived works
keep the copyright notice (MIT) or the [NOTICE](NOTICE) file (Apache-2.0).

If loker powers your site, service or agent, a link back to
<https://github.com/0xrsydn/loker> is appreciated, though not required.
