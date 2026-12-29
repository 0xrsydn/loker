# Command tour

Every command, by what you want to do. `loker help` lists them and
`loker help <command>` shows a command's options. In a clone, `cargo run --`
stands in for `loker`.

## Set up and fill the store

```sh
loker config init --country ID         # starter sources, with Himalayas, Workable, Loker.id, Dealls and Glints for Indonesia
loker ingest --all                     # fetch them all (without a config: the starter sources)
loker doctor                           # setup, database, each source's last fetch; --live fetches too
loker stats                            # what is stored
```

One source at a time:

```sh
loker ingest ashby:clera               # one company's board: ashby:<slug>, breezy:<slug>, greenhouse:<slug>,
                                       #   lever:<site>, recruitee:<slug>, smartrecruiters:<company>, workable:<account>, jsonld:<url>
loker ingest remoteok                  # also: jobicy, weworkremotely
loker ingest lokerid --pages 3         # Loker.id, the Indonesian job board: on-site, hybrid and remote
loker ingest dealls --pages 3          # Dealls, Indonesian jobs: 55 listings per page, one detail request each
loker ingest glints --pages 1          # Glints, Indonesian jobs: newest sitemap files (100 each) plus recent search; reuses unchanged details
loker ingest workable --country PH     # Workable's search, remote jobs; opt-in (not a published API)
loker ingest ycombinator --pages 50    # YC's whole board: a sitemap, then one request per company (~2 h)
```

Running `ingest` twice is safe: unchanged jobs are only marked as seen again.
[Configuration](configuration.md) covers listing sources once and running the
ingest on a timer.

## Search

```sh
loker search engineer --country ID --tz 7
loker search backend --country ID --tz 7 --min-verdict yes --compact   # only jobs you can take, short
loker search golang rust kotlin                 # every word first, then partial matches
loker search developer --seniority junior,intern   # levels from the title or source
loker search backend --years 3                  # drops jobs asking for more than 3 years; keeps jobs that state none
loker search engineer --posted-within 30        # only jobs posted in the last 30 days; boards keep some open for years
loker search engineer --sort newest             # newest first instead of best match; jobs with every word still lead
loker search --role ai,data --country ID --compact   # by role, any level; `loker roles` lists them
loker search --country ID --tz 7 --accept-onsite "Jakarta Selatan"   # also accept on-site/hybrid jobs in that city
loker search --country ID --tz 7 --min-verdict yes --titles --limit 100   # everything you can apply to, one line each
loker search --country ID --offset 20           # next page (each page reports its next offset)
loker get j_6b78581675                          # full details for ids from a search
loker get j_6b78581675 --country ID --accept-onsite "Jakarta Selatan"   # with the same viewer verdict
```

An offset beyond the results returns an empty page. Posting ages too large to
represent as a date are rejected.

A result names the job, the verdict for you with its reason, and the link:

```
j_06078af562  Backend Developer — Bjak · mid [backend]
    yes: ID in ID, inside UTC+7..+9 · pay n/a
    https://himalayas.app/companies/bjak/jobs/backend-developer
```

`--compact` and `--titles` shorten each job, and `--json` prints the contract
JSON, the same as the MCP tools return. [How loker decides](concepts.md) says
what the verdicts mean.

## Roles

```sh
loker roles                                     # the role vocabulary for --role
loker roles enrich                              # optional: the local model ([providers.local]) and a Decisions model
                                                #   ([providers.decisions], OPENROUTER_API_KEY) classify roles
loker roles enrich --all-remote                 # with both: ask the remote model about every job, not only those
                                                #   the local model is unsure of (--all-jev still works)
loker roles enrich --model cloudflare/clef --limit 50   # try another OpenRouter Decisions model for one run, no config needed
```

## Check and inspect

```sh
loker sources eval                     # coverage, overlap, blocked merges, conflicts, closed jobs
loker verify                           # live check of every configured source; non-zero exit on failure
loker discover                         # find company boards; see discovery.md
loker schema                           # the v1 contract's JSON Schemas
loker skill show                       # a SKILL.md for agents: what loker is and how its commands fit together
loker mcp                              # serve the tools over stdio; see mcp.md
```

## Where the data lives

Data lives in `~/.loker/loker.db` (override with `LOKER_HOME`; inside the repo,
`.envrc` points it at `./.loker-dev` so development never touches your real data).

Storing a job costs a few milliseconds and doesn't grow with the database:
replaying 19k jobs from 360 boards offline takes 84 s the first time and 22 s
again (`eval/scale ingest`); the rest of an `ingest --all` is waiting on the
boards' APIs.
