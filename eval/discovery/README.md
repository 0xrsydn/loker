# Discovery eval

Measures what `loker discover` finds: how many candidate boards are real,
whether the company name a check stores is the company, and how rich the
jobs on discovered boards are next to configured boards and aggregators.
Run it by hand after changing a finder, `Board::from_url`, `check_board` or
an employer-board adapter; it isn't part of CI. It sends thousands of
requests to the ATS APIs, so run it rarely.

```sh
export LOKER_HOME=$(mktemp -d)
loker discover                                   # newest Common Crawl, every board checked
loker discover --from forwarddeployed.txt        # optional second finder
cd eval/discovery
python3 discovery_eval.py boards $LOKER_HOME/loker.db [--fd companies.json] [--sample 30]
python3 discovery_eval.py sample $LOKER_HOME/loker.db --per-ats 40 > /tmp/rich/config.toml
LOKER_HOME=/tmp/rich loker ingest --all && LOKER_HOME=/tmp/rich loker sources eval --json > rich.json
python3 discovery_eval.py richness configured=base.json discovered=rich.json
```

`--fd` is forwarddeployed.fun's `data/companies.json`, whose names are kept
by hand: the ground truth for names. `base.json` is `sources eval --json`
over a snapshot of configured boards and aggregators
(`eval/eligibility/snapshot-h2.db`). Copy a database with `sqlite3 .backup`,
never `cp`, while loker may be writing it.

## Results, 2026-11-23

CC-MAIN-2026-43 plus forwarddeployed.fun's 509 boards. Every candidate was
checked: 17 minutes for the crawl's 5,582 at 4 requests in flight per host,
no 429, no failed check.

| ATS | found | live | empty | missing | jobs on live boards |
|---|---|---|---|---|---|
| Ashby | 1,237 | 1,155 | 43 | 39 | 36,161 |
| Greenhouse | 4,204 | 3,330 | 218 | 656 | 148,030 |
| Lever | 362 | 243 | 14 | 105 | not counted |
| all | 5,803 | 4,728 | 275 | 800 | 184,191 + Lever |

4,225 live boards came only from the crawl, 218 only from the list, 285 from
both. Missing boards are mostly renamed or deleted companies, and Lever slugs
the crawl spelled in another case.

### Company names

| ATS | named | website | slug already is the name |
|---|---|---|---|
| Ashby | 99% | 98% | 81% |
| Greenhouse | 100% | 0% | 68% |
| Lever | 98% | 0% | 67% |

A third of Greenhouse and Lever boards would show a wrong company if named
from the slug (`agiholdings` is American Growth Insurance, `hs` is
Headspace). On the 499 boards both finders share, the ATS's name equals the
hand-kept one on 95%; 5% differ by a suffix or tagline ("Palantir
Technologies", "Cognite - AI for Industry"); one differs outright
(Intercom's Greenhouse board says "Fin", its new product name). 14 live
boards have no name: their hosted page is turned off (Cursor, PostHog) or
didn't answer.

What the name can't fix:

- **Not a public board (about 27 Greenhouse boards, ~1,200 jobs):** internal
  mobility, referral-only, alumni, invitation-only and talent-community
  boards, and LinkedIn or third-party mirrors of a main board ("Referrals
  Only", "Stone - Linkedin", "Home Chef (Internal Employees)"). Their name
  is the board's purpose, not the company, and internal jobs aren't open to
  the reader. Since fixed: such a board is `private` and not ingested; the
  rule marks 28 of these boards (about 1,000 jobs) and no other.
- **Careers-page decoration (about 36):** "Kaseya Careers", "Careers at
  Eucalyptus", "Astera Labs Early Career". Since fixed: 42 names lose the
  wording or stray punctuation ("Seso Inc.," is "Seso Inc."); taglines after
  a dash ("Cognite - AI for Industry") stay, since a dash is also part of
  real names.
- **One name, several boards (40 names, 82 boards):** the same company on
  two ATSs after a move (Ramp: 187 jobs on Ashby, 1 left on Greenhouse;
  Kalshi, Miro, Etched) or two boards on one (BetterHelp), and different
  companies with one name (Paradigm, Radar, Zip and Zip Co, Electra).
  Ingested together they merged 99 listings, all within one company; no two
  different companies' jobs merged, because their titles differed.

### Richness

40 random live boards per ATS, ingested; shares weighted by jobs.

| group | boards | jobs | scope | pay | pay in USD | unmapped location |
|---|---|---|---|---|---|---|
| configured Ashby | 11 | 566 | 64% | 65% | 60% | 3% |
| discovered Ashby | 40 | 1,225 | 89% | 58% | 53% | 1% |
| configured Greenhouse | 28 | 2,580 | 15% | 56% | 41% | 1% |
| discovered Greenhouse | 40 | 962 | 8% | 34% | 23% | 2% |
| discovered Lever | 40 | 4,555 | 82% | 48% | 42% | 34% |
| Himalayas | 1 | 200 | 100% | 40% | 36% | 3% |
| We Work Remotely | 1 | 548 | 60% | 54% | 43% | 2% |

Every discovered job had a description and a posted date. Ashby is as rich
as the hand-picked boards. Greenhouse states no workplace, so 90% of its
jobs have an unknown scope wherever they come from; its discovered boards
are less often US tech companies, so they state pay less often. Lever's
unmapped share is two boards: Veeva writes "Massachusetts - Boston" (scope
unknown on 3 in 4 of its 860 jobs, though Lever's own `country` field says US), and
Bluelight lists Latin American cities the tables don't know. Since fixed
for the first kind: a remote Lever job whose location no rule reads takes
Lever's `country` (685 of the sample's jobs).

### Search finders

The default dozen queries on Exa (`loker discover --from exa`, 2026-11-23,
over the database above): 12 searches for $1.16, naming 581 boards; 292
were new. Checked: 275 live (196 Ashby, 50 Lever, 29 Greenhouse; 4,237
counted jobs), 6 empty, 11 missing. 94% of new boards were live, against
81% of the crawl's, since a search returns pages indexed recently. Exa's
results lean to Ashby. Parallel answered 402 (no credits), so it has no
numbers yet.

Leaving known boards out (six queries the database hadn't seen, same
starting database each time: "backend engineer", "biotech company",
"security engineer", "operations manager", "AI research lab", "logistics
startup"):

| left out | new boards | cost | per new board |
|---|---|---|---|
| nothing | 117 | $0.58 | $0.0049 |
| the 581 boards searches had returned | 150 | $0.53 | $0.0035 |
| those, then the biggest live boards, to 1,200 | 171 (166 live) | $0.50 | $0.0029 |

With only searched boards left out, 172 results were still known boards,
all found by the crawl or the list and never by a search; 60 of them were
among the 619 biggest live boards, which is why the rest of the cap goes to
boards by job count. Exa refuses more than 1,200 (HTTP 400, "must not
exceed 1200"); in two probes (10 and 25 results) none of the excluded
boards came back, and in the runs above about 3 did, likely under another
Greenhouse host. The cost falls
because Exa returns fewer than 100 results when it has fewer left.

One search per ATS (34 Ashby, 33 Greenhouse, 33 Lever results, each with
its own list of up to 1,200), against one search across the three, on six
more unseen queries ("frontend engineer", "developer tools company", "data
engineer", "recruiter startup", "insurance technology", "gaming company")
from the same database, every new board checked:

| searches per query | left out | new live boards | cost | per live board |
|---|---|---|---|---|
| one, all ATSs | 1,200 | 143 (97 Ashby, 21 Greenhouse, 25 Lever) | $0.49 | $0.0034 |
| one per ATS | 2,747 | 235 (87 Ashby, 32 Greenhouse, 116 Lever) | $0.48 | $0.0020 |

Lever gains most: in one search Exa ranks Ashby pages first, so Lever's
boards rarely made the 100. A second run of the split returned the same
boards, and loker's version matched the prototype's (251 new, 235 live).

### A job list's apply links

Jobspresso (a curated remote job board, 2026-11-27) links every job to the
employer's own page. Its 1,625 distinct apply links, as a file
(`loker discover --from <file>`), named 363 boards: 359 live (182
Greenhouse, 105 Ashby, 61 Lever, 9 SmartRecruiters, 2 Recruitee; about
30,100 counted jobs), against CC-MAIN-2026-47 alone, 235 of them also found
by the crawl. The 123 the crawl missed are small (about 1,040 counted jobs)
apart from Lever: this crawl named only 63 Lever boards, none of the 61.

208 links were Greenhouse jobs on the company's own site
(`stripe.com/jobs/search?gh_jid=8399913`), over 45 sites. Slugs guessed from
the host, each confirmed by asking Greenhouse for that job, found 37 sites'
boards (187 links) in 57 requests; the 8 left use a slug unlike their domain
(Toast on toasttab.com, Oscar on oscarhealth.com) or a third-party host. 27
of the 29 boards they added were in the crawl already, so the guesses matter
for a list, not next to a crawl.

The aggregators loker reads give nothing here: their `applyUrl` is their
own page (Himalayas, Jobicy, RemoteOK, We Work Remotely, Workable; 9 of
1,839 listings name an ATS link anywhere in their data).

### ATSs loker doesn't read, and more than one crawl (2026-11-28)

Candidate boards (distinct slugs from status-200 index records under each
ATS's hosts) in the four newest crawls, by a prototype outside loker, so
its Greenhouse and Ashby counts differ a little from the finder's:

| ATS | 2026-47 | 2026-43 | 2026-39 | 2026-34 | union |
|---|---|---|---|---|---|
| Workday | 5,405 | 5,180 | 5,183 | 4,560 | 9,735 |
| BambooHR | 2,732 | 2,677 | 3,101 | 2,545 | 7,039 |
| Workable | 3,727 | 2,935 | 3,157 | 2,794 | 6,131 |
| Greenhouse | 3,516 | 3,305 | 3,654 | 3,353 | 5,308 |
| Personio | 2,317 | 2,218 | 1,232 | 1,323 | 3,908 |
| iCIMS | 2,267 | 2,173 | 1,875 | 1,957 | 3,518 |
| Ashby | 613 | 400 | 2,530 | 2,398 | 3,341 |
| Breezy | 67 | 61 | 58 | 1,836 | 1,884 |
| SmartRecruiters | 792 | 752 | 705 | 497 | 1,350 |
| Rippling | 282 | 847 | 723 | 682 | 1,274 |
| Recruitee | 716 | 597 | 284 | 494 | 1,177 |
| Gem | 100 | 71 | 936 | 8 | 964 |
| Lever | 47 | 49 | 45 | 54 | 73 |

A host's share of a crawl swings: Ashby has 613 boards in the newest crawl
and 2,530 in 2026-39, so one crawl misses most of them. Lever is thin in
every crawl; the crawl is not its finder.

Random candidates asked the ATS's public per-company endpoint, live meaning
at least one job, extrapolated to the union:

| ATS | sampled | live | jobs sampled | est. live boards | est. jobs |
|---|---|---|---|---|---|
| Workable | 400 | 52% | 5,667 | 3,200 | 87,000 (74,000 without its largest board) |
| BambooHR | 100 | 74% | 637 | 5,200 | 45,000 |
| Personio | 100 | 57% | 585 | 2,200 | 23,000 |
| Breezy | 100 | 54% | 1,083 | 1,000 | 20,000 |
| Rippling | 100 | 75% | 1,548 | 960 | 20,000 |
| Gem | 100 | 54% | 411 | 520 | 4,000 |

Workable's board answer (`apply.workable.com/api/v1/widget/accounts/<slug>`,
one request, `details=true` for descriptions, 404 when missing) has 23% of
its jobs remote (`telecommuting`), mostly US, UK, Malaysia, Ireland and
Canada. A median live board has 6 jobs; one has 865 (15% of the sample's).
Candidates from the newest crawl were 61% live, those only in older crawls
38%. The `workable` source reaches 1,000 of the search's 48,875 remote jobs
(its 50-page cap; the search holds 172,070 jobs in all) and 20 of the
sampled boards' 5,667 jobs (0.4%), so boards are nearly all new jobs.
Sample sizes of 100 put about ±10 points on a live share, and job totals
follow a few large boards.
