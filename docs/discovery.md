# Finding company boards

The ATSs publish no list of their boards, so loker finds
them. `loker discover` reads board URLs or ids, stores each board once, then
asks each new board's API whether it exists: `live` (open jobs), `empty`,
`missing`, or `private` (jobs not for the public: an internal, referral-only
or talent-community board, or a LinkedIn mirror, told by its name).

```sh
loker discover                     # Common Crawl's newest crawl, then check every new board
loker discover --check 0           # store what the crawl names, ask later
loker discover --from boards.txt   # board URLs or ids, one per line
loker discover --from exa --query "robotics startup"   # web search, paid
```

## Board keys

Each board is stored under a key, so two spellings of one board
count once: Ashby, Greenhouse, Recruitee, SmartRecruiters and Workable slugs
ignore case, Lever's don't (`lever:Palantir` is not `lever:palantir`).
Workable answers only the lower-case account (`huggingface`, not
`HuggingFace`), so its boards are kept and asked in lower case.
SmartRecruiters answers a company it doesn't know with an empty list, so
such a board reads as `empty`, not `missing`. Slugs keep their spaces (`ashby:Hippocratic AI`),
and a check stores the spelling the ATS itself uses, with the company's name
(`agiholdings` is "American Growth Insurance", "Kaseya Careers" is "Kaseya")
and, from Ashby, its website.
Discovered boards' jobs carry that name. A board whose check gets no answer is
asked again on the next run.

## From Common Crawl

By default it reads [Common Crawl](https://commoncrawl.org)'s URL index, a
free monthly crawl of the web, for URLs on the ATS hosts (EU hosts and
every `*.recruitee.com` and `apply.workable.com` included), without its rate-limited query server.
Each crawl is read once; `--again` reads it anew. CC-MAIN-2026-43 named
5,582 boards in 31 s (1,079 Ashby, 4,173 Greenhouse, 330 Lever);
CC-MAIN-2026-47 named 7,505 in 40 s (1,119 Ashby, 4,591 Greenhouse, 63
Lever, 829 Recruitee, 903 SmartRecruiters), and of 20 random Recruitee and
20 SmartRecruiters boards from it, 13 and 14 were live, with 281 and 1,504
jobs. A crawl misses newer and smaller
companies: it had 288 of the 509 boards on forwarddeployed.fun, whose list
loads as a file. Checking those 509 took 113 s: 503 live, 6 empty.

## From a web search

`--from exa` and `--from parallel` ask a web search API for board pages
instead, which finds the newer, smaller companies a crawl misses. Each
`--query` asks for up to 100 board pages, a sixth from each ATS (one search
per ATS), about $0.15 on either when there were five ATSs, so likely a
fifth more with Workable's search (not measured yet); with no `--query` a dozen roles and
sectors are searched.
The key comes from `EXA_API_KEY` or `PARALLEL_API_KEY`, and the report
shows the cost when the engine states it (Exa does). On 2026-11-23 the
default dozen cost $1.16 on Exa and named 581 boards, 292 of them not in
CC-MAIN-2026-43 or forwarddeployed.fun's list: 275 live, mostly Ashby.

A query is sent once: running it again skips it, like a crawl, unless
`--again`. Every search also tells the engine which known boards to leave
out, so its results go to boards loker doesn't have: first the boards
earlier searches returned, then the live boards with the most jobs, up to
the engine's limit per search (Exa takes 1,200 and refuses more, Parallel
199). Searching each ATS on its own gives each its own list, so about
2,700 known boards are left out instead of 1,200, and Lever and Greenhouse
get results Exa would otherwise give to Ashby. Boards one query finds are
left out of the next. On six new queries this found 235 new live boards
for $0.48, where one search across the three found 143 for $0.49, and
with nothing left out about 117 new boards cost $0.58.

## Fetching what it finds

Turn it on in config.toml:

```toml
[discovery]
ingest = true          # `ingest --all` also fetches every live discovered board
```

Boards config.toml lists (enabled or not) are skipped there, compared by
key, so a board you configured or disabled is never fetched twice. Run
`loker discover` before `ingest --all`; on a day with no new crawl it only
checks boards found since the last run and boards last checked over a week
ago. An ingest counts as a check: a board whose fetch finds it gone (404) is
marked `missing` and not fetched again, and one with no jobs left becomes
`empty` until a later check finds jobs.
