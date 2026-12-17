# How loker decides

What happens between a source and a search result: which listings are one job,
who may apply to it, and when it stops being open.
[ARCHITECTURE.md](../ARCHITECTURE.md) has the pipeline and the rules behind
each of these.

## One job, many listings

The same role often appears on an aggregator and on the company's own board.
Each listing is kept per source; listings with the same company and title
(normalized: "Lemon.io, Inc." = "lemon.io") become one job, unless one source
lists that title twice (e.g. one per city), in which case nothing is merged.
The outcome depends only on what is stored, never on ingest order. A merged job
takes its link and text from the employer board, its eligibility from the most
confident source, and lists every source it came from (`sources`) so
aggregators that require attribution (Remote OK, Jobicy) get their link.

Search reads level, years, visa and eligibility from columns written with
each job, not from the description, so a search costs a few microseconds per
matching job and the page itself costs the same at any size (`eval/scale`:
a median of 0.7 s over 305k jobs). When the rules that read them change, the
next command re-reads every stored job once before it answers, about
0.3 ms a job.

## Who can apply

Each job records where it is open (worldwide, countries, regions such as APAC
or EMEA, or on-site), and every search with `--country` turns that into a
verdict for you: `yes`, `maybe`, `unknown`, or `no` (dropped).

| Verdict | Meaning |
|---|---|
| `yes` | The posting says you can do it from where you are |
| `maybe` | Probably possible, not settled: it may be on-site, your hours are outside the preferred ones, or it hints it is open more widely |
| `unknown` | The posting doesn't say. Not a recommendation, and not the same as excluded |
| `no` | Not open to you. Dropped from the results |

Regions resolve to their countries when you search, so "APAC" is a yes from
Indonesia and a no from Brazil. Regions mean what job posts mean by them, not
geography: APAC is East, Southeast and South Asia plus Oceania; EMEA is
Europe, the Middle East and Africa; LATAM is Mexico, Central America, the
Latin Caribbean and South America. Türkiye and Egypt count in two blocks.

A posting that lists places but not whether it is remote (most Greenhouse
boards) is still tied to them: `no` from elsewhere, `maybe` from inside, since
it may be on-site. For a remote-first company whose locations are where you
can be based, `remote = true` on its board in config.toml makes those
countries a plain list: `yes` from inside. The flag only fills in what a
posting leaves unknown; a posting that says on-site, hybrid or remote keeps
it.

On-site and hybrid jobs are `no` unless the viewer accepts that city. Pass
`--accept-onsite <city>` (repeatable or comma-separated, e.g.
`--accept-onsite "Jakarta Selatan"`) with `--country`; the JSON and MCP
spelling is `acceptOnsiteIn`. It matches the city name the source gives,
case-insensitively.

## Jobs close

A listing closes when a complete fetch of its source no longer has it (a
company's own board), when the source's own expiry passes
(Himalayas, Recruitee), or after 30 days unseen (the backstop for feeds that only return
their newest jobs). It reopens when seen again. A job stays active while any
of its listings is live. A fetch that would close more than half of a source's
listings closes nothing and reports them as `held`.

## Checking sources

`loker verify` fetches each source live, stores nothing, and checks what
every adapter must keep true: items returned, parse rate, unique ids, title,
company and URL present, ids for closures, dates. It is how an upstream API
change shows up. With no names it checks the sources in config.toml, each with
its configured parameters.
