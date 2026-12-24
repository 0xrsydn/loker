# Configuration

## config.toml

List your sources once in `$LOKER_HOME/config.toml` (`loker config init` writes
a starting one; `loker config check` validates it):

```toml
version = 1

[[sources]]
id = "himalayas"
country = "ID"         # only jobs open to Indonesia
pages = 5

[[sources]]
id = "ashby:clera"
company = "Clera"      # display name; Ashby and Lever only give the slug

[[sources]]
id = "greenhouse:binance"
remote = true          # remote-first: listed countries are where you can work from

[[sources]]
id = "ycombinator"
pages = 50             # one request per company page; 50 covers the whole board

[[sources]]
id = "remoteok"
enabled = false        # listed but skipped

[[sources]]
id = "lokerid"         # Loker.id, Indonesian on-site, hybrid and remote jobs
pages = 3              # 21 jobs per page; at most 20 pages without a login

[[sources]]
id = "dealls"          # Dealls, Indonesian on-site, hybrid and remote jobs
pages = 3              # 55 jobs per page; each job adds one detail request

[[sources]]
id = "glints"          # Glints, Indonesian jobs: sitemap files plus recent search; reuses unchanged details
pages = 1              # 100 jobs per sitemap file; first run also checks ~750 recent jobs
```

To also keep each job's company logo URL (`companyLogo` in `--json`, MCP and
the library's `Job`), add `company_logos = true` at the top of `config.toml`,
above the first table. It is off by default, loker never downloads the image,
and only sources that link a logo have one (Himalayas, Jobicy, Remote OK,
We Work Remotely, Workable's search, Y Combinator, Breezy). Stored jobs gain
or lose it at their source's next ingest.

config.toml holds intent (which sources, with what parameters); what
happened lives in the database. The file is versioned, and an unknown key is
an error, so a typo never silently disables a source.

## Running it unattended

`loker ingest --all` fetches every enabled source, several at once: at most
4 fetches in flight to one API host (all Greenhouse boards share one), started
at least 250 ms apart, so hundreds of company boards take minutes, not hours.
A host that answers 429 or 503 is paused for its `Retry-After` (at most two
minutes) before anything else is sent to it.
The report lists sources in config order. One failing source doesn't stop the
others, and the exit status is non-zero if any failed.
`loker verify` checks the same sources with the same parameters, the same way.

`contrib/systemd/` has a oneshot service (ingest, then verify) and a timer
that runs it every 6 hours, with up to 20 minutes of random delay so many
installs don't hit the sources at the same moment; a run missed while the
machine was off happens at the next boot. The service file says how to
install it as a user unit.

## Secrets and providers

None is required: without them loker runs fully offline.
Optional providers read their key from the environment, never from
config.toml, and `secretspec.toml` declares them, so any secretspec
provider (keyring, 1Password, a file, ...) can supply them:

```toml
[providers.local] # in config.toml: a role classifier built into loker; no key, offline
[providers.decisions]   # in config.toml: an OpenRouter Decisions model classifies job roles; needs OPENROUTER_API_KEY
model = "typesafe/jev-1.14-20261014"   # or "cloudflare/clef", "cloudflare/clef-flash", "google/gemini-decision-1"
escalate_below = 0.70   # with [providers.local]: ask the remote model only below this local confidence
# [providers.jev] is the old name of [providers.decisions] and still works (not both at once)
```

```sh
secretspec run -- loker ingest --all   # in the repo; elsewhere add --file /path/to/secretspec.toml
```

Board discovery by web search reads `EXA_API_KEY` or `PARALLEL_API_KEY`; see
[Finding company boards](discovery.md).
