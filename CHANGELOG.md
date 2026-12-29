# Changelog

All notable changes to loker are listed here, newest first. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

Until 1.0.0 anything may change in a minor release. The interfaces to watch are
the CLI commands and flags, the MCP tools, the JSON contract in `schema/v1/`
(which stays additive) and the config file. A change to one of them is marked
**Breaking**.

## [Unreleased]

### Added

- `jsonld:<url>` source for custom company careers pages publishing Schema.org
  `JobPosting` JSON-LD (`loker ingest jsonld:nousresearch.com/careers`),
  reading embedded postings or following same-origin job links (with a
  `/sitemap.xml` fallback) and closing roles when they disappear from the page.
- `breezy:<board>` source for Breezy HR company boards (`loker ingest
  breezy:<board>`), plus Breezy board URL recognition and discovery through
  Common Crawl and web search.
- Opt-in `company_logos = true` in `config.toml` to keep each job's company
  logo URL (`companyLogo` in `--json`, MCP and `Job`) where a source links one
  (Himalayas, Jobicy, Remote OK, We Work Remotely, Workable's search,
  Y Combinator, Breezy). Off by default; loker never fetches the image.
- `Store::open_read_only` / `App::open_read_only` for read-only database
  replicas (such as `sqlite3_rsync`), plus `data_version`, `job_status`
  (`Live`, `Closed`, `Merged { into }`, `Unknown`, backed by `merged_jobs` in
  migration `0015`), `job_description` and `live_source_count`.

### Changed

- Listings and merged jobs keep the earliest `posted_at` ever seen across
  re-ingests and dropped sources, and Recruitee and Workable boards prefer
  `created_at` over `published_at` / `published_on`.
- `ingest --all` now orders discovered `live` boards oldest-checked first
  (never-checked first, then oldest `checked_at`) so a cut-short run resumes
  from the boards waiting longest instead of starving later boards.

### Fixed

- Pay stated "per annum" is read as yearly pay. Before, the figure could be
  dropped, or read as monthly when the word "month" stood just above it.
- Network socket writes to a peer-closed connection no longer terminate `loker`
  with `SIGPIPE` (`status=141`); closed stdout pipes (such as `loker search |
  head`) still exit quietly without panicking.
- Database open passes (`classify_pending`, `role_bits_pending`,
  `rebuild_pending`) and role enrichment now process jobs in bounded chunks
  instead of loading every canonical job at once, and `breezy`,
  `smartrecruiters` and `glints` look up only listed posting IDs on a separate
  WAL read pool without blocking ingest writes.
- `ingest --all` now bounds in-flight and queued boards across hosts instead of
  spawning every board at once and buffering completed fetches in memory, and
  streams ATS board JSON item by item to keep peak memory well below 1 GB on
  large multi-thousand-board runs.
- Description conversion unwraps escaped HTML, drops literal `\n` between
  tags, unescapes employer-typed Markdown list items and bold runs, and
  repairs Remote OK's UTF-8-read-as-Latin-1 text.
- Y Combinator posting ages that exceed representable dates no longer panic
  (they leave `posted_at` unset).
- Breezy postings validate structured `country.id` codes against ISO 3166-1
  alpha-2 (mapping `UK` to `GB` and rejecting non-country codes) and fall back
  to them when localized country names do not parse as English text.
- Country name resolution no longer picks an arbitrary first ISO entry on
  ambiguous short names (`Korea` resolves to `KR`, bare `Virgin Islands` is
  not read as `VG`), matches every ISO 3166-1 qualified name in both
  parenthesized and comma-separated forms (`Korea (Republic of)`, `Korea,
  Republic of`, `Korea, Democratic People's Republic of`, `Congo, Democratic
  Republic of the (Remote)`, `Virgin Islands, U.S. (Remote)`, `Bolivia,
  Plurinational State of`, `Taiwan (Province of China)`, `Holy See (Vatican
  City State)`), and adds missing country aliases (`North Macedonia`, `Bosnia`,
  `Vatican City`, `Eswatini`, `Great Britain`, `U.K.`, `U.S.A.`, `KSA`, `DRC`,
  `Hong Kong SAR`, `Holland`, and common native European names).
- State/country collisions (`Atlanta, Georgia, United States`, `Athens,
  Georgia, United States`, `Georgia, USA`, and `Georgia` in semicolon-separated
  US state lists) and city/subdivision namesakes (`London, Ontario`, `Dublin,
  Ohio`, `Lagos, Faro District, Portugal`, `Wyoming, NSW`, `New Brunswick, New
  Jersey`, `Lebanon, Ohio, United States`, `Holland, MI`) no longer emit a
  second country, while comma-separated multi-place and country-code lists
  (`London, New York`, `London, UK, France`, `Jakarta, Singapore`, `Jakarta,
  Kuala Lumpur, Malaysia`, `New York, London, United Kingdom`, `US, Canada,
  Georgia`, `US, UK, Canada`, `SG, MY, Indonesia`, `Singapore, ID`) keep every
  listed country, `Asia-Pacific` maps to `APAC`, and `Portland, OR Office` /
  `Tigard, OR only` no longer drop Oregon.
- Description parsing no longer treats preferences (`Location: Malaysia
  preferred`), additive welcomes (`living in Malaysia are also welcome`),
  timezone-overlap alternatives (`based in Australia or a time zone that
  overlaps`), agency self-descriptions, or timezone/hours phrases (`Based in
  APAC timezones`, `US time zones`, `APAC business hours`) as place
  restrictions, and resolves `City, ST` state codes in descriptions (`Chicago,
  IL`, `Boston, MA`, `Denver, CO`, `Bay Area, CA`) without adding foreign
  countries.
- Location text parsing now handles wrapper prefixes (`Anywhere in France,
  Belgium, Spain`, `Remote in Germany`, `Based in France`), half-spaced hyphens
  (`Australia- Melbourne`, `Remote- Ireland`), safe hyphenated and space-joined
  compounds (`Romania-Bucharest Office`, `UAE Abu Dhabi`, `Toronto Canada`),
  and `&` / `and` place lists (`London & San Francisco`, `Canada and US Remote`)
  without splitting country names that contain `&` or `and`.
- Location text parsing handles `The <country>` articles (`The Netherlands`,
  `The Philippines`), `Country - City` / `Code - City` / `+` separators,
  `AMER` / `NAMER` / `UAE` / UK nation names, employment-type and office
  qualifiers (`US Full-time`, `New York Office`), and workplace words
  (`Hybrid`, `In-Office`, `Home based`, `Distributed`), while keeping leading
  state/province codes (`ID - Boise`, `CA - San Francisco`) and middle
  subdivision codes (`Fermo, FM, Italy`) from being read as foreign countries.
- Ashby postings now read `address.postalAddress` and per-secondary-location
  addresses when a location string does not resolve to a place, keeping
  `elsewhere` as `not_stated` when a remote posting states only `"Remote"`.
- Greenhouse postings now read workplace metadata (`Workplace Type`, `Location
  Type`, `Remote?`), job-location metadata (`Job Posting Location`, `Job
  Location`, `Country`), and `offices` when `location.name` omits a place or
  workplace (using only remote-labelled offices such as `"Remote (US)"` on
  bare `"Remote"` postings).
- Remote Lever postings whose location is just `"Remote"` now fall back to
  Lever's `country` field after reading the description, with
  `elsewhere: not_stated` (or `open` when the description hints so).
- Recruitee, SmartRecruiters, Workable and Y Combinator now fall back to
  structured country/state codes (`country_code`, `countryCode`,
  `location.country`, US state codes) when localized country names or office
  labels do not parse as English text, accepting only valid ISO 3166-1 alpha-2
  codes (mapping `UK` to `GB` and rejecting non-country codes such as `XX` or
  `EU`).

## [0.1.1] - 2026-12-20

### Fixed

- Search handles very large offsets and rejects out-of-range posting ages instead
  of crashing.
- The installer reports an error when the destination `loker` is a directory
  instead of reporting a successful install.
- Installer PATH instructions quote directories, use absolute paths for
  relative destinations and respect zsh's `ZDOTDIR`.
- The installer accepts `--help` and an explicit install directory when `HOME`
  is unset.

## [0.1.0] - 2026-12-18

### Added

- Release archives carry the licenses: each `loker-<target>.tar.gz` holds the
  binary, `LICENSE-MIT`, `LICENSE-APACHE`, `NOTICE` and the README. Binaries
  are stripped and smaller.
- Release archives, `SHA256SUMS`, `install.sh` and the binaries inside the
  archives come with build provenance attestations. Check one with
  `gh attestation verify loker-x86_64-unknown-linux-musl.tar.gz --repo 0xrsydn/loker`.
- `install.sh` and the npm package refuse an archive whose checksum does not
  match. `install.sh` names a missing `tar` or `gzip` before downloading. The
  npm package retries a failed download and runs the binary once before
  keeping it.
- A tag with a hyphen, such as `v0.1.0-rc.1`, is published as a pre-release
  and is never "latest".
- The npm package is published automatically after the GitHub release through
  npm Trusted Publishing (OIDC) with provenance; pre-release tags publish under
  the `next` dist-tag.

### Changed

- **Breaking:** release downloads are archives named by Rust target
  (`loker-x86_64-unknown-linux-musl.tar.gz`, `loker-aarch64-unknown-linux-musl.tar.gz`,
  `loker-aarch64-apple-darwin.tar.gz`, `loker-x86_64-apple-darwin.tar.gz`)
  instead of bare `loker-linux-x64` style binaries. Anything that downloads
  a release file directly has to change its URL. `install.sh --target` still
  accepts the old names.
- Install with `curl -fsSL https://github.com/0xrsydn/loker/releases/latest/download/install.sh | sh`.
  The script on `main` is no longer the one to run, so it can change without
  breaking installs of the latest release.
- The npm package is published as `getloker` (installing the `loker`
  binary), includes `LICENSE-MIT`, `LICENSE-APACHE` and `NOTICE`, and needs
  Node 18 or newer.

### Fixed

- `install.sh --target '*'` no longer matches every target, and `--version latest`
  works.
- The npm launcher exits with the installer's own code when the install
  fails, and no longer throws when interrupted while it starts.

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

[Unreleased]: https://github.com/0xrsydn/loker/compare/v0.1.1...HEAD
[0.1.1]: https://github.com/0xrsydn/loker/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/0xrsydn/loker/compare/v0.0.2...v0.1.0
[0.0.2]: https://github.com/0xrsydn/loker/compare/v0.0.1...v0.0.2
[0.0.1]: https://github.com/0xrsydn/loker/releases/tag/v0.0.1
