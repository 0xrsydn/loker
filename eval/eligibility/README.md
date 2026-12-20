# Eligibility eval

Measures the verdict loker gives a viewer (yes / maybe / unknown / no)
against verdicts labelled by Opus and DeepSeek from the whole posting. Run
it by hand when changing location parsing, an adapter's location mapping,
the merge or the verdict; it isn't part of CI. A wrong yes sends someone to
a job they can't take, so yes precision comes first; a wrong no turns away
someone who could apply.

```sh
cargo build --release -p loker-sources --example eligibility
cd eval/eligibility
python3 eligibility_eval.py parity [--db PATH]   # rebuilt vs stored; equal unless the rules changed
python3 eligibility_eval.py sample               # once: sample.json (tuning), holdout.json
JUDGE=opus python3 eligibility_eval.py label [--set holdout]   # cached
JUDGE=deepseek41 python3 eligibility_eval.py label [--set holdout]   # DeepSeek v4.1 via Pi (opencode-go), high reasoning
python3 eligibility_eval.py agree [--set holdout]
python3 eligibility_eval.py score [--set holdout] [--bin PATH] [-v]
python3 eligibility_eval.py codes [--db PATH] [--top 60]   # codes after a place, and what they became
```

## How it works

- **Current code, stored data.** `crates/loker-sources/examples/eligibility.rs`
  re-reads every listing's stored raw item through the adapter
  (`job_from_raw`, the function ingest uses), merges the listings as the
  store does (`dedup::resolve`) and gives the verdict per viewer. A rule
  change is measured without fetching again. `parity` checks the pipeline:
  on rules unchanged since a snapshot, every rebuilt eligibility equals the
  stored one (it did, for all 10,691 jobs in 5 snapshots, before the
  changes below). An employer board's `remote` flag isn't stored; it is
  recovered when the stored scope was known and re-reading without the
  flag gives none (226 Binance jobs).
- **Viewers.** US (UTC-5), DE (+1), BR (-3), IN (+5.5), ID (+7): each wants
  to work remotely from home and won't relocate or commute. The offsets are
  standard time, as in November when the sets were labelled.
- **Labels.** Prompt v1 in the script. The labeler sees the board's own
  fields (long text dropped), a line on what each board's fields mean as
  the board documents them, and the description; never loker's reading.
  When a board field and the description disagree, the more specific one
  wins. Each labeller runs with no tools, no session and an empty working
  directory, so nothing but the prompt reaches it; Pi holds the OpenCode Go
  key for DeepSeek.

## Sets

| set | from | jobs |
|---|---|---|
| `sample.json` (tuning) | `eval/pay/snapshot.db` (2026-11-19), 28 per source | 196 |
| `holdout2.json` | `snapshot-h2.db` (aggregators and 21 new employer boards, fetched 2026-11-20 14:30, after the description reader), `snapshot-h2-himalayas.db` (Himalayas pages 1-50) and the jobs of `snapshot-agg.db` no set drew; jobs in other snapshots were excluded by id or URL, except that old-layout snapshots were skipped when drawn | 105 |
| `holdout.json` | `snapshot-agg.db` (aggregators fetched 2026-11-20, URLs not in the tuning snapshot) and the 36 employer boards of `eval/visa` (`snapshot-boards*.db`), up to 20 per source, 3 per company | 123 |

The tuning snapshot's employer boards are 4 companies (Binance, Palantir,
Clera, Mercor); the holdout's are 25. Remote OK had only 8 jobs not
already in the tuning snapshot. A first holdout draw from
`eval/role/snapshot-fresh.db` had no Jobicy, Remote OK or We Work Remotely
jobs; it was discarded before any label or text was read.

Labelers agree on 926/980 tuning verdicts and 585/615 holdout verdicts;
most differences are maybe against yes or no.

## Results (2026-11-20)

Each row is jobs x 5 viewers. "Wrong yes" is a yes the label calls no
(a yes the label calls maybe is counted in precision, not here).

| rules | set | yes right | wrong yes | no right | wrong no |
|---|---|---|---|---|---|
| before (5f4f0b6), Opus / DeepSeek | tuning | 169/256 / 186/256 | 71 / 67 | 586/594 / 594/594 | 0 / 0 |
| now, Opus / DeepSeek | tuning | 159/175 / 161/175 | 9 / 13 | 612/620 / 620/620 | 0 / 0 |
| before (5f4f0b6), Opus / DeepSeek | holdout | 54/148 / 62/148 | 78 / 82 | 371/382 / 382/382 | 3 / 0 |
| WWR and merge fixes (e66140d), scored once | holdout | 37/46 / 37/46 | 3 / 5 | 388/399 / 399/399 | 3 / 0 |
| + places and description, tuning | tuning | 174/183 / 176/183 | 0 / 4 | 701/709 / 709/709 | 0 / 0 |
| **+ places and description, scored once** | holdout | **44/53 / 44/53** | **3 / 5** | **469/480 / 480/480** | 3 / 0 |
| before places and description (74b2364), Opus / DeepSeek | holdout2 | 40/43 / 36/43 | 2 / 3 | 334/346 / 340/346 | 2 / 6 |
| **now (bde0ee2), scored once**, Opus / DeepSeek | holdout2 | **43/48 / 39/48** | **2 / 4** | **367/379 / 373/379** | **2 / 6** |

What changed, on the tuning set:
- **We Work Remotely's `country` field is read.** 76 snapshot items say
  "Anywhere in the World" as region and list countries in `country`
  ("🇨🇦 Canada and 🇺🇸 United States of America"); the adapter ignored it.
- **"Anywhere in the World" alone is unknown, not worldwide.** It is the
  board's default (246 of 530 snapshot items carry it without `country`),
  and in the sample it held for 2 (Opus) or 4 (DeepSeek) of 11 such jobs;
  the rest restrict in their text ("U.S.-based", "legally eligible to work
  in Bulgaria"). This costs true yeses: 54 → 37 on the holdout (Opus), so
  17 verdicts that were right now say unknown, for 75 fewer wrong yeses.
- **The merge prefers a listing that names places.** A job on Jobicy
  ("Canada") and We Work Remotely ("Anywhere") took the more confident
  "worldwide".

Also found by the property tests (`crates/loker-core/tests/verdict_props.rs`),
not by this eval: viewers at UTC+13 and +14 were told no for hours listed as
UTC-11 and -10.

Then, on the tuning set:
- **States, provinces and cities map to their country**
  (`country::place_country`): Remote OK writes "Dallas, Texas", "Warsaw",
  "Colorado". A state or province counts as the country; a city alone may
  be an office, so it is maybe inside the country and no outside it.
- **The description fills in what the board leaves open**
  (`eligibility_text`): "based in Colombia, Mexico, or Argentina", "remote
  within the U.S.", "eligible to work in X", "CET (+/- 3 hours)". It never
  overrides a place or hours the board stated, and skips conditions ("if you
  live in"), exclusions ("outside the US") and the company ("our team is
  based in"). A spot check of 40 changed jobs outside the sample found two
  misreadings ("is" as Iceland, an "if you live in" clause), both fixed.

On the holdout, scored once after both: unknown fell from 165 verdicts to
75 and settled verdicts found rose from 425/591 to 513/591 (Opus), with
no new wrong claims. The holdout has now seen this reader; a change to it
needs a fresh holdout.

Then, from unknowns across the whole tuning snapshot (not the labelled
sample, which they don't change): "located in and authorized to work in
the US", "residing in the following US states: ...", "any city within
Italy or Spain", "either the NYC or Boston metro areas", "hiring for this
role in Canada or the United States", "CET plus or minus three hours". All
23 jobs this changed in the tuning snapshot and in
`eval/role/snapshot-fresh.db` were read; that found and fixed "AZ, CA, CO"
read as Azerbaijan, Canada and Colombia (a list of states is the US),
"Europe, Singapore, or wherever you are" read as a restriction, and a later
city ("Based in New York, you will...") undoing a country. Reading them
means `snapshot-fresh.db` is no longer unseen for these phrasings. The
holdout, scored again as a check (its second use), is unchanged: 44/53 and
513/591.

What is left, in the tuning snapshot's 263 jobs still unknown with no place:
- 223 state nothing: no place, hours or requirement. Unknown is the answer.
- 10 state hours only; viewers outside them already get no.
- 11 have only pay by location ("for most US-based locations").
- 19 state a requirement loker can't map: sales territories ("Great Lakes
  region (IL, MI, OH)", "live local to the territory"), overlap percentages
  ("70-80% overlap with San Francisco"), "an EU-compatible time zone".
  Preferences ("US or Europe preferred") are left out on purpose.

`holdout2` (105 jobs, fetched after the reader was written, nothing in it
read) confirms the reader on unseen jobs: unknown verdicts 135 -> 85,
settled verdicts right 374/495 -> 410/495 (Opus) and 376/518 -> 412/518
(DeepSeek), with wrong claims flat (wrong yes 2 -> 2 by Opus, 3 -> 4 by
DeepSeek; wrong no unchanged). Labelers agree less here (474/525), mostly
maybe against yes; DeepSeek's 6 wrong noes are jobs it reads as open where
Opus doesn't. No Lever board was new, so Lever has no unseen test since
`holdout`. `holdout2` is now used; the next change needs a new one.

### Workable (a new source, 2026-11-20)

Each Workable snapshot was fetched after the previous round of rules, and
each set leaves out every job of the earlier ones: `workable` (2026-11-20
15:10) is 10 pages plus 5 each for PH, ID, IN and DE, `workable2` 30 pages
plus 10 each, `workable3` 50 pages plus 15 each, and `workable4` 10 pages
each for BR, GB and US.

`workable.json` (60 jobs, 46 companies) was Workable's first test, before
any rule looked at it: yes right 39/42, but 33 (Opus) or 66 (DeepSeek)
wrong noes. A remote job's Workable place is the employer's, not a limit:
17 of 60 said "work from anywhere", "we hire worldwide", "based outside the
US" or named other places. The adapter now lets places the description
names win, gives no claim when the description suggests it is open wider
(`eligibility_text::open_wider`, used only to hold back a no), and keeps
Workable's place otherwise. On `workable.json`, now tuning: wrong noes
33 -> 5 / 66 -> 13.

`workable2.json` (60 jobs fetched after, none in `workable`), scored once:

| judge | yes right | wrong yes | no right | wrong no |
|---|---|---|---|---|
| Opus | 29/38 | 4 | 233/247 | 11 |
| DeepSeek | 29/38 | 6 | 222/247 | 21 |

Weaker than the other sources (holdout2: 43/48 and 367/379). The misses:
jobs the employer marked remote that aren't ("field-based ... travel to
patients' homes"), a "Location:" line in the description ("Location:
Remote – LATAM", "Location: Bangladesh, India, ..."), "open to candidates
worldwide" read but not used by the Workable rule (a bug), and "live
wherever you like".

Second round, on those: "Location:" lines in the shared reader (a line
naming a city is the office, unless it says remote), "open to candidates
worldwide" now used by the Workable rule, "wherever you like". The tuning
sample and both holdouts are unchanged by it. `workable3.json` (60 jobs
fetched after, none in `workable` or `workable2`), scored once with Opus;
DeepSeek ran out of credit (HTTP 402) after 20 jobs:

| judge | yes right | wrong yes | no right | wrong no | no, labelled maybe |
|---|---|---|---|---|---|
| Opus, 60 jobs | 29/36 | 2 | 222/249 | 6 | 21 |
| DeepSeek, 20 jobs | 15/15 | 0 | 72/80 | 8 | 0 |

DeepSeek v4.1 Flash (OpenCode Go, high reasoning; `deepseek41`, a new
labeller kept apart from the old one) then labelled all 60: yes right
31/36, wrong yes 3, no right 210/249, wrong no 37. It agrees with Opus on
249/300 verdicts, mostly answering yes where Opus says no (19) or maybe
(21): it reads Workable's remote jobs as open more widely. It is Workable, not the
labeller: on holdout2 (all sources) DeepSeek v4.1 agrees with Opus on
496/525, more than DeepSeek v4 Pro did (474/525), and where it differs it
is stricter (no where Opus says maybe, 21), not looser. Scored with it,
holdout2 gives yes right 43/48 and no right 381/384 (2 wrong noes), against
37 wrong noes on workable3.

| holdout2 scored by | yes right | wrong yes | no right | wrong no | agrees with Opus |
|---|---|---|---|---|---|
| Opus | 43/48 | 2 | 372/384 | 2 | |
| DeepSeek v4 Pro | 39/48 | 4 | 378/384 | 6 | 474/525 |
| DeepSeek v4.1 (high) | 43/48 | 3 | 381/384 | 2 | 496/525 |

So both labellers say the same about Workable: a no for viewers outside a
remote job's listed country is not reliable there (Opus: 6 wrong and 21
maybe; v4.1: 37 wrong), while the listed country's yes holds.

Third round: eligibility became `workplace`, places and `elsewhere` (see
ARCHITECTURE.md), and a Workable remote job's place is now `not_stated`
for everyone outside it (unknown), or `open` (maybe) when the posting
hints so ("work from anywhere", "based outside the US"); places the
description names stay `excluded`. Every other set scores as before.
`workable4.json` (60 jobs from BR, GB and US, none in the earlier sets),
scored once:

| workable4 | yes right | wrong yes | no right | wrong no | settled found |
|---|---|---|---|---|---|
| Opus, previous rule | 37/37 | 0 | 239/248 | 8 | 276/299 |
| Opus, now | 39/39 | 0 | 55/55 | 0 | 94/299 |
| DeepSeek v4.1, previous rule | 36/37 | 0 | 188/248 | 48 | 224/287 |
| DeepSeek v4.1, now | 38/39 | 0 | 55/55 | 0 | 93/287 |

No wrong yes or no under either labeller. The cost is silence: 193 verdicts
are now unknown, which the labellers split on (Opus: 184 no, 8 yes;
DeepSeek: 133 no, 48 yes); they disagree most on exactly these. An agent
filtering with `minVerdict` sees no difference (unknown and no are both left
out); one reading verdicts is no longer told no where the posting doesn't
say. Workable can be enabled for a viewer's own country: its yes held 39/39
and 38/39 here.

Wrong noes fell from 11 to 6 (Opus), wrong yeses from 4 to 2, but a no is
still right 89% of the time against 97% for the other sources, and
DeepSeek's 20 jobs alone give 8 wrong noes. Workable stays opt-in.

### Recruitee and SmartRecruiters (2026-11-24)

Three snapshots, each of random boards Common Crawl named (CC-MAIN-2026-47)
and none shared: `snapshot-ats.db` (116 boards, 5,219 jobs),
`snapshot-ats2.db` (111, 2,703) and `snapshot-ats3.db` (4,643), with
SmartRecruiters companies over 400 postings left out. Remote jobs are rare
on these boards (18% of Recruitee offers, 4% of SmartRecruiters postings),
so each set (`sample-ats`, `sample-ats2`, `sample-ats3`) is 60 jobs per ATS,
up to 30 flagged remote and the rest of any kind, 3 per company at most.
Labellers agree on 580/600, 538/600 and 574/600 verdicts.

`ats` was the first test, read for the rules; `ats2` was scored once, then
read; `ats3` was scored once with the Workable rule below, and the final rule
was picked after seeing its totals, not its jobs.

| rules | set | Opus: yes right / wrong yes / wrong no | DeepSeek v4.1: same | unknown |
|---|---|---|---|---|
| as first shipped (c488bb0) | ats | 16/23 / 3 / 13 | 17/23 / 4 / 20 | 0 |
| | ats2 | 26/35 / 2 / 7 | 27/35 / 7 / 50 | 0 |
| | ats3 | 17/23 / 0 / 2 | 19/23 / 4 / 16 | 0 |
| Workable's rule (others `not_stated`) | ats2 | 29/42 / 6 / 0 | 30/42 / 11 / 9 | 158 |
| | ats3 | 17/23 / 0 / 0 | 19/23 / 4 / 6 | 200 |
| **now** | ats | 18/22 / 1 / 11 | 19/22 / 1 / 18 | 0 |
| | ats2 | 29/42 / 6 / 1 | 30/42 / 11 / 42 | 0 |
| | ats3 | 17/23 / 0 / 1 | 19/23 / 4 / 7 | 10 |

What changed:
- **A remote job's places come from the title and description first**
  (`remote_listed`, Workable's rule): "100% Remote, Worldwide", "Remote in
  Germany or France", "Remote (LATAM Based)", "REMOTE IN BRAZIL ... must be
  based in Brazil" were read as the board's one office.
- **Otherwise the board's place is the limit.** Workable's choice, `not_stated`
  for everyone else, made 200 of ats3's verdicts unknown, and the labellers
  call 198 (Opus) and 199 (DeepSeek) of them no: on these boards the listed
  place usually is the limit. `open` when the posting hints it is open more
  widely.
- **SmartRecruiters work-mode fields win** over the location's flags ("Home
  based?: Hybrid", "Job Location: On-Site Waltham", "Remote Eligible: Yes").
- **A Recruitee offer flagged remote and on-site or hybrid** is unsettled, a
  maybe in its countries.

Left: a remote posting whose board place is the employer's and whose text
names no place ("Fully remote ... In which country are you based?") is a
wrong no; "Location: Asia Pacific, Japan" with "must reside in Japan" reads
as all of APAC (4 of ats2's 6 wrong yeses). Dropping a region when a country
inside it is also named fixed that and broke Workable's "Location: Europe,
United Kingdom" (open to Europe), so it was dropped. The rest of the wrong
yeses are remote flags the posting contradicts in German ("Hybrider
Arbeitsplatz") or by travel ("reside in the territory"). Every other set
scores as before.

### Y Combinator (2026-11-21)

The board's location has a grammar ("City, ST, CC" offices, "Remote (US;
CA)", "Remote (San Francisco, CA, US)", a bare "Remote"), so the adapter
reads it itself instead of through the generic text parser, which took
"CA" in "San Francisco, CA, US" for Canada and "BY" (Bavaria) for Belarus.
The parser was written from `snapshot-yc.db` (121 jobs, 40 companies).
`yc.json`: 60 jobs from a later fetch of 80 other companies, none read,
scored once. The board gives no description, so labellers saw its fields
only.

| yc | yes right | wrong yes | no right | wrong no |
|---|---|---|---|---|
| Opus, generic parsing | 14/18 | 0 | 232/277 | 9 |
| Opus, the board's parser | 14/14 | 0 | 232/267 | 0 |
| DeepSeek v4.1, generic parsing | 15/18 | 3 | 232/277 | 13 |
| DeepSeek v4.1, the board's parser | 14/14 | 0 | 235/267 | 0 |

The labellers agree on 292/300. Left: 18 unknown verdicts for a bare
"Remote" (both labellers lean yes; the board doesn't say where), and 35
office-only jobs ("San Francisco, CA, US") that loker calls no and Opus
maybe, by the labelling rule that a city alone may be remote; on this board
a remote option is always written out.

Citizenship and clearance are deferred, on purpose. Of the tuning
snapshot's 1,749 jobs, 178 state citizenship, permanent residency or a
clearance outside equal-opportunity text, and the location verdict already
tells all four non-US viewers no for 175 of them (and the US viewer no for
168: most are on-site). A citizenship field would change about 10 answers,
for people living in the US without citizenship. Worth building when
loker's users include them, or sources heavy in government or defense work
are added.
- Binance is ingested as an all-remote board; its postings say
  "remote-first ... may vary", which the labels read as maybe (3 tuning
  yeses).
- The 3 Opus wrong noes on the holdout are all Himalayas jobs, where the
  board states the countries; DeepSeek labels all three no.
- Small sets: a holdout yes precision of 44/53 has a Wilson 95% interval
  of 71-91%.

Jobs read while changing rules: every tuning-set miss listed by `score -v`.
The holdout's text and labels were not read before it was scored.

### Cities with state codes (2026-11-25)

Each two-letter part of a location used to be read as a country, so in a
"City, ST" office the state became a second country: California read as
Canada, Colorado as Colombia, Idaho as Indonesia. A replay of the 2026-11-24
crawl gave 2,888 of its 19,066 jobs a wrong country (fixed in 6bbbde5). No set above caught it.
Their viewers' countries share almost no codes with US states (Delaware,
Indiana, Idaho), and their jobs come mostly from remote boards, which rarely
write "City, ST".

`cities.json` covers that gap. It holds 60 Greenhouse, Ashby and Lever jobs
from `snapshot-cities.db` (that crawl), each remote or of unknown workplace,
with a code after a place, 2 per company at most. Half have a state code
that is also a country code (CA, CO, IL, VA, ...). It adds three viewers
whose countries those codes name: Canada (UTC-5), Israel (+2) and Colombia
(-5). Its labels are cached under their own key (`v1+wide`), so the other
sets keep five viewers. The fix was written against this crawl, so the set is
a regression test, not a holdout. Labellers agree on 473/480 verdicts.

| rules | Opus: yes right / wrong yes / wrong no | DeepSeek v4.1: same |
|---|---|---|
| before the fix (597aed0) | 27/40 / 10 / 2 | 24/40 / 14 / 3 |
| **now (6bbbde5)** | **22/25 / 1 / 1** | **20/25 / 3 / 2** |

The wrong yeses before were Canada 8, Israel 1 and Colombia 1 (Opus). The
one left is a lone "Remote, CA". A code standing alone is read as a country,
and the description shows this one meant California. Both labellers also
call no what loker calls maybe for a US viewer when a job names only a city
("San Francisco, CA") and not how it's worked: 8 by Opus, the same as
before the fix. That is the city rule above (a city alone may be an office),
not the codes.

`codes` lists, for any database, each two-letter code that follows a place:
how many jobs have it, how often it also appears among the job's countries,
and its commonest places. `!` marks a US state code that does appear among
the countries. Run it after a crawl from a new source or region: a state code
read as a country shows up as a `!` row with a high "as country" count. On
the crawl before the fix it showed CA 1,945 of 1,945, VA 383 and CO 228 as
countries, and MH (Mumbai, as the Marshall Islands) 24. After the fix the
only `!` row is CA, with 29 jobs that really do list Canada ("Remote
(Canada)", "Toronto, ON").

