# Architecture

How loker is put together, the rules every change follows, and when the design
should change. Read this before changing anything in `loker-core` or adding a
source. The README covers what loker does and how to run it, and `docs/` has the
reference for each part.

## The pipeline

loker is an ETL pipeline with a read side. Ingest runs on a schedule; search
only ever reads the local database, never the sources.

```
Extract    adapter fetch            loker-sources/<source>.rs   network
Transform  adapter transform        loker-sources/<source>.rs   no IO: raw item -> NewJob
           normalize, country       loker-core                  no IO: shared rules
Decide     dedup::cluster/resolve   loker-core/dedup.rs         no IO: which listings are one job
Load       Store::ingest            loker-core/store.rs         database: load rows, ask, write
Read       api::search_jobs, ...    loker-core/api.rs           typed v1 contract
Interfaces CLI, MCP                 loker/src                   translate only
```

## Where code goes

- **Specific to one source?** It goes in that source's adapter (field names,
  date formats, a `workplaceType` that hints at remote).
- **Decides something?** It's a function with no IO, in `loker-core`, taking
  data in and returning an answer.
- **Touches the database?** It goes in `store.rs`, which loads what a rule needs
  and writes back what it decided.
- **Shows something to a user or agent?** The type lives in `loker_core::api`;
  the CLI and MCP only translate it.

## Rules

Each rule says why it exists and what enforces it.

**1. Listings are the record; jobs are derived.**
Each source's listing is stored in `source_jobs` with its raw payload and its
normalized `NewJob`. A canonical job is always rebuilt from its live listings.
*Why:* dedup doesn't depend on ingest order, and a better normalizer can be
applied to old data by rebuilding, without fetching again.
*Enforced by:* `tests/dedup.rs` (every ingest order gives the same jobs).

**2. Rules decide, the store carries out.**
Decisions are functions with no IO; the store loads rows, calls the rule, and
carries out the answer. *Why:* a rule can be read and tested without a
database. *Enforced by:* review. `dedup` follows it; liveness is the known
exception (see below).

**3. Adapters map fields; the core normalizes.**
An adapter turns its source's format into `NewJob` and passes source-specific
hints (Ashby's `workplaceType`, Himalayas' country list) to the shared rules in
`normalize`. Cleanups every job needs (HTML entities and whitespace in titles,
`clean_url` on every URL, empty text to `None`) run once, in `normalize::tidy`,
which `fetch_batch` applies after every `transform`; adapters don't repeat
them. *Why:* fixing a rule once fixes every source, and a new source is
mostly field mapping. *Enforced by:* `loker verify` and the e2e stub.

**4. One typed contract, checked three ways.**
CLI `--json` and MCP return the same `loker_core::api` types (contract v1).
`loker verify` checks adapters against live sources, the e2e stub checks them
against fixed sample data, and `contract_schemas_match_committed_v1` catches
contract drift. *Why:* every interface agrees, and an upstream change shows up
as a failing check instead of bad data.

**5. The stored job is a format, not just a struct.**
`NewJob` is saved as JSON, hashed, and read back on every rebuild, and SQL reads
some of its fields by name. New fields are optional and omitted when empty
(`#[serde(default, skip_serializing_if = "Option::is_none")]`, as `expires_at`
is), and nothing is renamed without a migration. *Why:* otherwise every stored
listing reads as changed at once, or old rows stop parsing and fail the whole
ingest. A renamed field doesn't fail in SQL either: its JSON path just reads
NULL. *Enforced by:* `tests/storage.rs` (pins every JSON path the SQL reads
through a number it feeds).

**6. Derived values carry their source and confidence.**
Eligibility records its method, confidence and evidence. *Why:* when sources
disagree, the merge has a principled winner, and anyone can see why a job got
its answer.

Eligibility is three answers, so gray information has a value instead of
a guess: `workplace` (remote, hybrid, onsite, unknown), the places
(countries, regions; an office job's office) and `elsewhere` (excluded,
not_stated, open: what the posting says about everyone outside its
places). The verdict is a small table over them: inside the places, remote
is yes and unknown workplace is maybe; outside, excluded is no, not stated
is unknown and open is maybe; office jobs are no unless the viewer accepts
that office. The verdict is computed per request from the stored
eligibility and the viewer, never stored. `scope` is derived from the three
and still served, for earlier clients. *Why:* a list of places is not always a limit ("USA Only"
is; an employer's office on a remote Workable job isn't), and both
labellers found the no it implied wrong there.

Eligibility comes from the board's fields first. The description
(`eligibility_text`) only fills in what they leave open: places when the
board names none ("based in the US" under "Anywhere in the World"), hours
when it gives none, never for on-site or hybrid jobs. It runs at ingest, in
`job_from_raw`, since search filters on the verdict. A job whose workplace is
unknown counts as remote only on a board that lists nothing but remote jobs
(`Source::remote_only`; not Y Combinator, which lists on-site jobs too) or
an employer board configured `remote = true`.

A location is read in groups split by `;`, `/` and `|`. Inside a group, a
two-letter code after a place ("Westminster, CO") is read in this order (`country::code_after_place`):

1. If the code is a state or province of the nearest named city or country
   in the group, or that country's own code, the job is in that country.
   So "Mumbai, MH" is India and "Berlin, DE" is Germany.
2. Otherwise a US state code means the US.
3. Otherwise a country code means that country.
4. Otherwise a code that only one table (Canadian provinces, or Indian,
   Brazilian or Australian states) has means that country.

A city, subdivision or town whose country the enclosing state, province or
country directly after it in the same address group contradicts is a namesake
and is dropped: "London, ON", "London, Ontario", "Dublin, Ohio", "Lagos, Faro
District, Portugal", "Guadalajara, Guadalajara, Spain", "Buenos Aires, United
States", "Wyoming, NSW", "New Brunswick, New Jersey", "Lebanon, Ohio, United
States", "Lebanon, NH" and "Holland, MI" each keep only the enclosing country.
Lists of places keep every listed country: a group made only of countries,
country codes or regions ("US, UK, Canada", "Remote (US, UK, Canada)",
"SG, MY, Indonesia", "Singapore, ID", "US, DE, France", "US, UK, Georgia")
keeps every country except an explicit state/country pair ("VA, US",
"Remote, CA, US", "US, CA", "Georgia, United States") or repeated state/country
pairs ("CA, US, DE, US"), another known city between a city and a country owns
that country ("New York, London, United Kingdom", "Jakarta, Kuala Lumpur,
Malaysia", "Kuala Lumpur, Jakarta, Indonesia", "Paris, Berlin, Germany"), a
city-state (`SG`, `HK`, `MO`, `MC`, `SM`, `VA`) after a city is a second place
rather than an enclosing country ("Jakarta, Singapore", "Jakarta, SG"), a
subdivision followed directly by another country stays a list ("California,
United Kingdom", "Texas, Canada"), and a leading country name (never a
two-letter country code) before a subdivision of another country is dropped
only when it sits at the start of an address with no other country in the group
and either a state code or the enclosing country confirms the address
("Lebanon, Ohio, United States" and "Holland, MI" drop the town; "Turkey,
Texas", "China, Maine" and "US, Canada, Georgia" keep every country). A state
name that is also a country ("Georgia") resolves to that state when its
neighbours in the group place it in that country with no other country present
— ignoring a preceding city namesake when the country itself follows ("Athens,
Georgia, United States", "Rome, Georgia, United States", "Dublin, Georgia,
United States") — or across semicolon groups in a state list with no foreign
countries; bare "Georgia", "Tbilisi, Georgia", "US, Canada, Georgia" and "US,
UK, Georgia" stay `GE`. A code that agrees with the city ("New York, NY") counts as that city and not as the whole
country, so a remote job there still only names a city. A code standing alone
("Remote, CA") is still a country. A leading code that is also a state or province code before another
place ("ID - Boise", "CA - San Francisco", "DE - Berlin") is resolved by the
place after it: same country keeps the code, a city in a country that has
that subdivision counts as that city when the group has only those two parts,
a place in another country keeps its own country, and an unlisted place leaves
the code unmapped rather than claiming the country. A two-letter code sitting
directly between an unlisted place or same-country city and a named country
("Fermo, FM, Italy", "Munich, BY, Germany", "Madrid, MD, Spain"), or between a
namesake city and a country when the code is a known subdivision of that
country ("Dublin, OH, United States", "London, ON, Canada"), is treated as that
country's subdivision; a country code or first-city state code between places
of different countries ("Jakarta, SG, Malaysia", "Paris, UK, Germany", "Austin,
TX, Canada") keeps every listed place.

*Why:* most boards write US offices as "City, ST". Reading the state as a
country gave 2,888 of the 19,066 jobs in the 2026-11-24 crawl a wrong
country: California read as Canada, Colorado as Colombia, Idaho as
Indonesia. That told viewers in those countries they might apply. Step 2 can
still misread an unlisted city abroad, such as "Casablanca, MA" or "Córdoba,
AR", so `country.rs` lists the cities of the markets loker serves first.
Y Combinator writes "City, ST, CC", and its adapter reads the last part as
the country.

## Trade-offs

The design chooses one kind of error over another. Each choice is deliberate.

| Prefer | Over | What you see instead |
|---|---|---|
| A missed merge | A wrong merge | When a source lists the same company and title twice (one per city), every listing under that key stays separate. A duplicate may show; two different jobs never become one. |
| A job wrongly left open | A job wrongly closed | A fetch that would close more than half of a source's live listings, or returns nothing, closes nothing (`held`). The 30-day staleness rule cleans up later. |
| Lenient parsing plus monitoring | Strict source schemas | Adapters tolerate messy upstream data; `loker verify` fails when a source's parse rate or required fields degrade. |

## How it works

**Dedup.** A listing's match key is (`company_key`, `title_key`), computed by
the store. Under one key, live listings merge when each source has at most one;
if any source has two, all stay separate. A merge keeps the oldest canonical
job's id. The merged job takes identity and text from employer boards first,
then by source id; eligibility from a source that names places if any does
(the narrower statement), then the most confident; pay from the first source
that states base pay; visa, experience and the company logo from the first
that states them; and `posted_at` as the earliest posting date across all
linked listings, including gone ones, so losing an earlier source never moves
a job's posting date later. Categories are the union of every listing's, since each is evidence of what
the job is. An ingest rebuilds a job only when one of its listings changes,
so each row also carries `merge_stamp`, a hash of `dedup.rs`
(`dedup::STAMP`); when the store opens, rows merged under another stamp are
merged again from their stored listings (about 0.5 ms a job). Without it a
fix to the merge never reached jobs whose listings stayed the same: a job on
Jobicy ("USA") and We Work Remotely ("Anywhere in the World") kept telling
everyone yes after the merge learned to prefer the narrower statement.

**Storage.** A canonical job is a row holding its merged job as JSON
(`canonical_jobs.job`, a `NewJob`), hashed as a whole together with its
status, so an unchanged rebuild writes nothing. SQL reads only generated
columns (`canonical_url`, `remote_scope`, `posted_at`, `title`, `company`),
JSON paths (`tests/storage.rs` pins each one) and the derived columns below.

**Derived columns.** What search filters on is written next to the JSON
whenever a canonical job is written (`derived.rs`): eligibility, scope,
posting date, seniority, visa, experience and its minimum years. Seniority,
visa and experience are rules over the title and description, so each row
carries `derived_stamp`, a hash of the rule sources (`derived::STAMP`); when
the store opens, rows with another stamp are derived again from the stored
JSON, in parallel, with no re-fetch. A rule change costs one pass over the
jobs on the next open (about 0.3 ms a job), instead of a regex pass
over every match on every search. Two covering indexes hold every filtered
column, `canonical_jobs_search` (by id, for a full-text match) and
`canonical_jobs_listing` (by status and date), so counting and filtering
never read a row's JSON; `scope` and `posted` copy the generated columns
because SQLite can't cover a query with an index on a generated column.

**Search.** Any word of the query matches. Jobs with every word rank first,
then by bm25 with a title match weighted five times: `eval/search` found
all-words-first as good as score alone, and it never comes back empty when
some word matches; a title weight of 5 beats 1, and 10 is no better. The
level, years, role and date filters and `total` run in SQL over the derived
columns, and only the page's jobs are read in full. The verdict stays in
Rust (regions resolve through `country.rs`): with a `country`, SQL drops
on-site and hybrid jobs unless the viewer accepts an on-site city
(`acceptOnsiteIn`, which must name a country), drops jobs restricted to other
countries, and Rust takes the verdict of the rest from their eligibility
column alone; the accepted-city match itself stays in Rust. That SQL must
never be stricter than the verdict; `sql_filters_keep_exactly_the_jobs_the_rules_keep` in
`tests/search.rs` checks every filter against the rules, and `eval/scale`
compares results and latency with an older binary on a real database.
Search work grows with the matches, at one to three microseconds each plus
the bm25 sort of a full-text match, and the page costs the same at any size.
A `postedWithinDays` window whose cutoff would fall before year `0001` (or
overflow `chrono`) is rejected as invalid input rather than panicking or
letting SQLite's `julianday` return NULL; an offset beyond the results returns
an empty page with `nextOffset: None`.

**Fetching.** `ingest --all` and `verify` fetch concurrently, limited per API
host (`Source::host`): `FETCHES_PER_HOST` in flight, starts `HOST_START_GAP`
apart, and globally capped (`INGEST_MAX_IN_FLIGHT`) by a pull-driven scheduler
(`Paced`) that dispatches round-robin across hosts while keeping each host's
queue in input order. A new task is spawned only after the previous completed
batch has been written and dropped, so memory stays bounded when SQLite writes
lag behind HTTP fetches. Large ATS board responses (Greenhouse, Ashby, Lever,
Recruitee, Workable) are split into raw JSON slices (`RawValue`) and
transformed item by item into compact `raw_json` strings rather than holding
whole-board `serde_json::Value` trees. Every Greenhouse board is one host,
every Ashby board another. A 429 or 503 pauses the whole host (`COOLDOWNS`,
keyed by URL host, for `Retry-After` or an exponential backoff, capped at
`MAX_COOLDOWN`), since the limit is on us, not on the one request; the request
is asked again, up to four times. Writes stay on one task, in the order fetches
finish; that is safe because dedup depends only on what is stored, never on
ingest order. Pauses between pages of one source (Himalayas, Workable, YC) stay
in the adapter.

**Ingest cost.** Writing a listing reads and writes only rows found by a key:
the listing by (source, id), its dedup key by (company, title), its job by id,
its full-text row by `fts_rowid`. Nothing a batch runs reads every listing.
`Store::open` runs every backfill pass (`rebuild`, `merge`, `classify`,
`role_bits`, `derive`) and role enrichment in bounded chunks rather than
loading every job at once, and keeps a small WAL read-only pool so adapters
that reuse stored details (`breezy`, `smartrecruiters`, `glints`) can fetch
only their listed IDs (`live_raw_ids`) without contending with the single
writer connection. The check for expired and stale listings walks two
expression indexes on `julianday(...)`, partial to live rows, named with
`INDEXED BY`. SQLite has no statistics here (no `ANALYZE`), and `status` alone
is not selective, so a statement that also filters on it writes `+status` to
keep the planner on the selective index.
`ingest_lookups_use_their_index_at_any_size` (in `store.rs`) checks the plans
of the hot statements, which are named constants there. Reading descriptions
(pay, eligibility, visa, experience) costs more than the writes; each reader
skips text that can't hold a match before any exact regex runs. `eval/scale`
replays a real ingest offline and compares the databases.

**Boards.** `loker discover` collects candidate boards from a finder (Common
Crawl, Exa or Parallel search, or a file of URLs or ids), turns each into a `Board` (`board.rs`, no IO), and keeps one
row per `Board::key` in `boards`, with every finder that named it in
`board_finds`. A link to a Greenhouse job on a company's own site
(`?gh_jid=`, a `GreenhouseJob`) names no board, so discover resolves those in
a file: slugs guessed from the host are tried against Greenhouse's API for
that job (two jobs per site at most), and only a guess Greenhouse confirms
becomes a board; the rest count as unreadable. A candidate becomes `live`, `empty` or `missing` only by asking
its ATS's API (`discover::check_board`, paced like ingest), so a finder can be
noisy without being wrong: it decides coverage, never correctness. A check
that gets no answer leaves the board `unchecked` with its error, to be asked
again. A board is checked again once its last check is `RECHECK_AFTER` (7
days) old, so an `empty` board that starts hiring turns `live` and a
`missing` one that comes back is found; `Store::boards_due` puts unchecked
boards first, then the oldest checks, and `--check` caps the run. Fetching a
board in ingest is a check too (`Store::record_board_fetch`): jobs keep it
`live`, none make it `empty`, a 404 makes it `missing`, other errors change
nothing. So a board ingested daily is never asked twice, and one that dies
fails one ingest, then is no longer fetched. The check also stores the ATS's own spelling of the slug (Ashby's
`jobUrl`; Greenhouse lower case) and, for a live board, the company as the
ATS names it (`board::Company`): Greenhouse's `company_name` from the same
answer; for Ashby and Lever, whose APIs carry no company, one more request to
the board's own page (the organization in Ashby's `window.__appData`, with its
website; Lever's `<title>`). A failed page leaves the name empty, not the
check failed. `ingest --all` passes the name as the board's `company`, as a
configured `company` would. A board with jobs whose name says it isn't for
the public (`Company::names_a_private_board`: internal, referral-only,
alumni, talent-community, LinkedIn or third-party mirror) is `private`, and
never ingested: its jobs are closed to the reader, or copies of a main
board's under another name. The phrases are whole words, so "HiddenLayer"
and "SandboxAQ" stay live; on the 2026-11-23 check they marked 28 boards,
all correctly (eval/discovery). The name is cleaned before both uses
(`Company::new`): entities decoded, careers-page wording dropped ("Kaseya
Careers", "Careers at Tide", "LP Careers Page"), stray edge punctuation
trimmed; a name that would become empty is kept as it was.
With `[discovery] ingest = true`, `ingest --all` adds every `live` board whose
key config.toml doesn't list, after the configured sources, ordered never-checked
first and then oldest `checked_at` so a cut-short run resumes from the boards
waiting longest rather than starving later boards.

**Liveness.** A listing goes `gone` when a complete fetch of its source no
longer has it (`absent`), its source's expiry passes (`expired`), or nobody has
seen it for 30 days (`stale`), and goes `live` again when seen. A job is active
exactly while one of its listings is live. A complete fetch's ids come from
its raw items, so an item that fails to transform still counts as present;
if any item has no id, the fetch closes nothing. On re-ingest, every listing
keeps the earliest `posted_at` ever seen for it (`min(stored, incoming)`, or
the stored date unchanged for `dated_by_age` sources), so an upstream date bump
alone never advances `posted_at`, changes `content_hash`, or rebuilds the job.

**Seniority.** A derived column, so every stored job has it without a
re-fetch: level words in the title first, else the level
the source states (`normalize::seniority`). About 40% of jobs name a level.
Jobicy's `jobLevel` "Director" is ignored: it is set on account executives
and BDRs as often as on directors.

**Pay.** Optional, and only what the posting states, in its own currency:
`base` ranges (salary or wage, one per level or location when there are
several), `extras` (equity, bonus, commission, OTE, sign-on; figures when
stated), and `usdMonthMin/Max` for comparing, from USD amounts only.
`normalize::money` drops a figure rather than keep it wrong: no currency
code, no period for base pay, `min > max`, a top over 10× the bottom, or a
dollar-like currency (USD, EUR, GBP, ...) outside 100..=100k a month.
A zero end counts as not stated, since sources write 0 for none. A `$` is
another dollar when a place or code names it ("Ontario based" is CAD); when
two are named, the figure is dropped.
"Competitive" is no pay; "competitive salary + equity" is pay with only an
extra. A source with no pay fields gets pay from its description in `tidy`
(`pay_text.rs`, `method: text`): a figure counts only with a currency, pay
words around it and a period, and never next to benefit, funding or sales
words. A salary with no period is a year only at 15,000 or more and only in
currencies whose salaries are yearly at that size (USD, EUR, GBP, CAD, AUD,
NZD, CHF, SGD); 25,000 ZAR may be a month. Extras count only within three
lines of base pay or where the posting offers pay ("eligible for a bonus"),
never alone. `eval/pay` measures it.

**Visa.** `visa.sponsorship` is `offered`, `limited` (case by case,
transfers only, some locations) or `not_offered`, with the sentence it was
read from; absent when the posting says nothing about sponsorship. "Must be
authorized to work in the US" alone, a citizenship or clearance requirement
and equal opportunity text say nothing about it, nor does text that only
mentions sponsorship (an interview question, an HR duty): a wrong
`not_offered` turns someone away from a job they could take. A source that states it in a
field of its own (`NewJob::visa`, Y Combinator's three fixed values) fills it
at ingest and wins (YC's "US citizenship/visa not required" says nothing
about sponsorship); otherwise `visa_text.rs` reads it from the description
into a derived column (like seniority), so a rule change needs no re-fetch.
`eval/visa` measures the reading.

**Experience.** `experience.minYears` is the years a job requires (0 when
it says none is needed), with `maxYears` for a range and the phrase it was
read from; absent when no number is stated ("several years" is none). It is
separate from seniority: a title's level and the years asked don't line up
across companies. Y Combinator's own field (`minExperience`) fills it at
ingest and wins; otherwise `experience_text.rs` reads the description into
a derived column. Only required years count: a preferred heading or "5+ years
preferred" doesn't; of several required numbers the largest is the bar, of
alternatives ("5 years with a bachelor's or 3 with a master's") or levels
("For Senior: 6+") the smallest. A number too high would hide a job from
someone who meets the real bar, so unclear phrasing and a company's own age
("drawing on 30 years of experience") are left out, and the
`experienceYears` filter keeps every job that states no years. `eval/experience`
measures it.

**Roles.** `role.rs` is the vocabulary for what a job does: families
(`engineering`, `ai`, `data`, `product`, `design`, `go_to_market`, `support`,
`operations`, ...) with roles in them (`backend`, `ai_engineering`,
`product_management`, ...), and modifiers that cut across them
(`forward_deployed`, `founding`). Each role has one home family and may also
sit in others (`data_engineering` is in data and engineering); `ai` sits
inside engineering. Filters name any id or modifier and `Role::within`
resolves them, like regions. Role is function only: seniority, domain (game,
web3), company stage and employment type are other fields, and specialisms
(computer vision, NLP) are left to search. A job stores its
most specific id, a family alone when the evidence says no more, or nothing:
there is no "other" role. Adapters keep the source's category, department
or team as written (`NewJob::category`); only `classify` decides which
phrases name a role. A job has at most three roles, a primary and two
secondary, as LinkedIn caps job functions. `JobRole` records method,
confidence, evidence and the vocabulary version (rule 6).

`classify.rs` decides a job's role from the merged job: phrases in the title
first (multi-word role nouns before single keywords, a matched phrase used
up), then the source's category when the title names no specific role, then
a role named early in the description. The team a manager runs is a second
role ("Engineering Manager, Applied AI"); a domain word is not ("Data
Engineer, Marketing Analytics" is data engineering only). A category never
makes a role broader than the title says, and an engineer title takes only
an engineering category. `product_engineer` is not inside `fullstack` in the
vocabulary; the classifier gives product engineers `fullstack` as a
secondary role, which is how a fullstack filter finds them. It is stored with the job
(`canonical_jobs.role`) along with `classify::STAMP`; when the rules or the
vocabulary change, `Store::open` classifies stored jobs again, without a
re-fetch. `eval/role` measures it against labelled jobs.

`role_model.rs` is a second classifier that runs offline: TF-IDF over three
blocks (word 1-2 grams of title, category and the first 1,200 characters of
the description; word 1-3 grams of title and category; 2-5 character grams
of each title word), one-vs-rest linear weights quantised to sparse int8, and
a softmax temperature fit on company-grouped out-of-fold scores, so its
confidence reads like Jev's. `eval/role/train_local.py` trains it on the Opus
labels and the Jev answers in the eval snapshots (never on a `local/` answer,
never on `fresh.json`) and writes an LKRM file, which `include_bytes!` builds
into the binary (`crates/loker-core/data/role-model-v1.lkrm`, 316 kB). Load
checks the format, the vocabulary version, every class and every feature
index, and refuses the file otherwise; scores match the trainer's within
1e-5 (a test pins five jobs). The weights are kept per feature, so a job
costs only its own features: microseconds. Its answers are `RoleAnswer`s
with a `local/` model id, so they share the cache and `classify_with` with
Jev's, plus one guard: under 0.35 a local answer is ignored and the rules
decide, as a job unlike its training data (a truck driver, a barista) still
gets a top class. In the benchmark it scored 76% exact on `fresh.json`, the
rules 71% and rules plus Jev 83%.

**Providers.** Third-party services are optional and never on the search
path. `[providers.local]` turns on the built-in model (or `path`, relative
to `$LOKER_HOME`, for another LKRM file): free, no key, no network.
`[providers.decisions]` in config.toml (key from `OPENROUTER_API_KEY`) adds
the choice of a model on OpenRouter's Decisions API over the vocabulary:
Jev (`typesafe/jev-*`, the default), Cloudflare's `cloudflare/clef` and
`cloudflare/clef-flash`, Google's `google/gemini-decision-1`, or any other
model the endpoint serves; `path` (default `/api/alpha/decisions`) follows
the endpoint if it moves out of alpha. `[providers.jev]` is its old name and
reads the same; config refuses both on at once, a `local/` model id, and a
`path` that isn't a URL path. `loker roles enrich --model <id>` uses another
model for one run, with the configured `path` and `escalate_below`, and
needs no section in config.toml. `loker roles enrich`, or the end of
`ingest --all` (after every source is stored; a provider failure lands in
the report's `roles.errors` and doesn't fail the run), asks about active jobs
with no cached answer and stores each
in `role_answers`, keyed by vocabulary, question and what the model saw, so
an unchanged job is never asked twice. With both on, the local model answers
first and the remote model is asked only about jobs whose local confidence
is under `escalate_below` (default 0.70) or that have no answer; its answer
replaces the local one, and the local model never overwrites an answer from
another model. `escalate_below = 1.0`, or `loker roles enrich --all-remote`
(`--all-jev` is an alias) for one run, asks about every job; without
`[providers.local]` the remote model is asked about every job, as before the
local model existed. With both, `--limit` caps the remote questions, the paid
ones; the local model answers every job. The report counts what the local
model answered (`localAnswered`) and the local answers kept instead of asking
(`localKept`). Jev's model is a dated id
(`typesafe/jev-1.14-20261014`), since an alias moves between releases. The key leaves out the model id, so
one answer is kept per job: a job whose answer came from another model is
asked again, and the old answer serves until the new one replaces it; bump
`classify::QUESTION` to ask every job again. Storing answers classifies every
active job again rather than tracking which changed: a few thousand take
milliseconds. `classify::classify_with` prefers the
model unless a title names the role and the model is under 0.6; modifiers
stay with the rules. Without the provider, roles come from the rules alone.
The Decisions endpoint is alpha, so only `decisions.rs` calls it, and
`decisions::parse_answer` reads every model's answer the same way: the
`choice`, or the likeliest role when a model gives only `probabilities`; the
confidence is the probability of that role, the number `eval/role` set the
0.6 threshold on (for Jev; another model's probabilities may be calibrated
differently, so check it with `eval/role` before trusting the threshold). The
cache keys on the model config names, not the one the response reports, so
a job asked of one model is asked again of another.

**Sources.** What each source's data means, as found when writing its
adapter. All of them share one HTTP client: User-Agent `loker/<version>` and
nothing personal, a 30 s timeout, and the platform's TLS roots plus Mozilla's
bundled ones, so the binary works without system CA certificates (minimal
containers, the Nix sandbox). A network failure (timeout, refused or dropped
connection, a cut-off body) is retried twice, after 2 s and 4 s; an HTTP
status never is (a 404 for a missing board is an answer), except Y
Combinator's 429.

- *Ashby:* unlisted postings (`isListed: false`) are reachable by link only,
  so they are skipped. When a primary or secondary `location` string doesn't
  resolve to a place, the adapter reads its `address.postalAddress`
  (`addressCountry`, else region or locality). For a remote posting whose
  `location` names no place at all ("Remote"), the description runs first and
  `postalAddress` only fills in afterwards with `elsewhere: not_stated` (or
  `open` when the description hints so), since a remote location's postal
  address is sometimes the employer's own country rather than a limit.
- *Greenhouse:* the canonical URL is built from board and id, because
  `absolute_url` varies (an EU host, a careers page with `?gh_jid=`). The
  description arrives as escaped HTML. `location.name` comes first (including
  workplace words such as "Hybrid", "In-Office", "Home based" and
  "Distributed"); if it omits workplace, work-mode metadata (`Workplace Type`,
  `Location Type`, `Remote?`, …) fills it in; if it omits places ("Hybrid",
  "Distributed", "N/A", "Remote", or an unlisted city), job-location metadata
  (`Job Posting Location`, `Job Location`, `Country`, …) runs next, then
  `offices`. For a bare `"Remote"` job, only offices explicitly labelled
  remote (such as `"Remote (US)"`) apply; plain offices are left unused so an
  employer's HQ or province code isn't turned into a claim.
- *Breezy:* `<slug>.breezy.hr/json` lists every published position without
  descriptions, so each posting's detail HTML (`/p/<friendly_id>`) is fetched
  for `<div class="description">` (reusing stored raw items when the list
  entry is unchanged, at most 4 in flight, and capped at 20 during `verify`).
  `complete_id` is `id`, so missing positions close. `remote_details.value`
  distinguishes `"remote"` (worldwide unless the description narrows it),
  `"remote-location"` (through `remote_listed`), `"hybrid"`, and on-site;
  structured `country.id` fields (validated as ISO alpha-2) fill in countries
  when localized names don't parse, except on `"remote"` any-location postings
  where `location.country` is often the employer's HQ. `company.logo_url`
  supplies the opt-in logo.
- *Himalayas:* remote only. With a country, the page-numbered search (which
  returns worldwide jobs plus those listing it); otherwise the cursor feed.
  An empty country list is worldwide, a list is the limit;
  `timezoneRestrictions` covering every zone is no restriction.
- *Jobicy:* remote only, so `jobGeo` is where the job is open.
- *Glints:* the Indonesian job board. Its public discovery paths are XML sitemaps and the site's GraphQL search. `sitemap_index.xml` lists `sitemap_job_id_N.xml` files ordered by update recency (100 unique job IDs each, plus `/id/en` alternates) and `sitemap_sourced_job_id_N.xml` for sourced jobs. The adapter reads the first `pages` native job sitemaps (default 3, at most 50) for backfill and makes one aliased `searchJobsV3` request spanning 15 `type` x `workArrangementOptions` buckets of 50 latest native jobs for recent updates; the search needs a `deviceid` cookie. `GET /api/v2/job/<uuid>` returns the detail: `descriptionJsonString` is DraftJS JSON, converted to Markdown; `workArrangementOption` is `ONSITE`, `HYBRID` or `REMOTE`; `salaries` is used only when `shouldShowSalary` is true, taking the `BASIC` entry (or the first for a sourced job); the location hierarchy gives eligibility, with country `ID`, `elsewhere: open` only for remote jobs with `acceptsForeignApplications`, and city-level (falling back to province-level) `onsite_city`; `minYearsOfExperience` / `maxYearsOfExperience` become the source experience. Details are trimmed before storing. A first run with an empty store can fetch up to `pages` x 100 + 750 details (`verify` has no store and caps detail fetches at 20); afterwards, stored `updatedAt` reuses unchanged recent jobs and live sitemap IDs from `Store::live_raw` so `fetched_at` stays fresh without re-fetching details. Updates to known jobs outside the 750-job recent window are not detected. The adapter is partial (`complete_id` is `None`): anonymous page 2 of search is login-gated, sitemap absence never closes jobs, and sourced-job sitemaps are not read because sourced details omit `status`, country and workplace. The job page is `https://glints.com/id/opportunities/jobs/<uuid>`. This is the site's own API, not a published integration API.
- *Lever:* pages of 25 until a short page, so the fetch is the complete
  board. One unpaged request also returns everything, but Lever sends each
  posting's HTML (about 20 KB) uncompressed at as little as 15–60 KB/s, so a
  large board outlasts the timeout; each page gets two minutes. Lever's ISO
  `country` fills in an on-site or hybrid job's country. For a remote job it
  is the posting location's country, used (`Source::posting_country`, after
  the description is read) only when the location names a place no rule
  reads, like Veeva's "Massachusetts - Boston": on the 2026-11-23 sample it
  filled 685 of 6,742 jobs, and the eligibility holdout gained 5 right
  verdicts and no wrong ones. When the location is just "Remote" and the
  description names no place, `country` still fills in after the description
  is read, but with `elsewhere: not_stated` (or `open` when the description
  hints so), since there it may be the employer's own country rather than a
  limit; a lone city stays unknown (the normalizer's rule).
- *Loker.id:* the Indonesian job board, first-party employer postings (on-site, hybrid and remote). The public page is a Remix app whose server calls a private API; the same loader data is served as JSON at `www.loker.id/...?_data=routes/<route-id>` (and embedded as `window.__remixContext`), which is what the adapter reads, without authentication. Listing pages hold 21 jobs; anonymous pagination stops after page 20 (page 21 is a login redirect), so the adapter clamps `pages` to 20 and treats the feed as partial: `complete_id` is `None`, and staleness closes listings. Each job's detail comes from the job URL plus its `_data` route, merged over the listing (the listing alone has `job_location_type`; the detail has the description, salary, skills and schema.org `ld_json`). A 404 or failed detail request is skipped (with a warning on error), failing the batch only if every detail fails; `verify` caps detail fetches to 20. Workplace comes from `job_location_type` and `is_remote`: `hybrid` is hybrid, else `is_remote` true or `remote` is remote, `dikantor` is on-site; a missing type is on-site only when `is_remote` says false, else unknown (with lower confidence `0.5`). Every listing is in Indonesia, so its country is `ID` with `elsewhere` excluded; on-site and hybrid jobs record the first city as `onsite_city`. The category joins the parent and child names so the classifier sees both. Loker.id's `Staff / Officer` level is the ordinary staff grade, not a staff-engineer level, so it states no seniority; Indonesian `staf <role>` and bare `staff <role>` titles are not read as Lead by `normalize::seniority`. Salary is IDR per month from `salary_min`/`salary_max`, omitted when `is_hide_salary` is true (some hidden listings still carry amounts). Dates come from `ld_json.datePosted`, else `published_at` in `+07:00`. The site allows all of `robots.txt`, but rate-limits bursts; details are fetched a few at a time with a small gap.
- *Dealls:* the Indonesian job board, employer postings (on-site, hybrid and remote). Its Next.js frontend calls a public API at `api.sejutacita.id`, without authentication: `/v1/explore-job/job` returns up to 55 active listings per page without descriptions (46 pages, 2,506 jobs on 2026-12-17), and `/v1/job-portal/job/public/slug/<slug>` returns the detail with the description sections, exact location and apply URL. The adapter sorts by newest, clamps `pages` to 50, treats the feed as partial (`complete_id` is `None`), and fetches details a few at a time with the shared host gap (`verify` caps details at 20). A listing's page is `https://dealls.com/loker/<slug>~<company slug>`; the bare slug is redirected to a 403, so the company suffix is required. Pay is IDR per month when `salaryRange` is present; `workplaceType` is `onSite`, `hybrid` or `remote`. Every job is in Indonesia, so its country is `ID`; on-site and hybrid jobs record the city, while remote jobs list `ID` with `elsewhere` excluded. Details are trimmed to the fields the adapter reads before storing, because the API also returns volatile counters and full company profiles. This is the site's own API, not a published integration API.
- *Recruitee:* one request per board (`<slug>.recruitee.com/api/offers/`)
  returns every published offer with its description, so the fetch is the
  complete board. Flags say remote, hybrid or on-site, and an offer can set
  several: remote with hybrid or on-site is read as unsettled (a maybe in
  its countries). A remote offer goes through `remote_listed`, shared with
  Workable: places the title or description names win and "worldwide" opens
  it. Otherwise, unlike Workable's, its listed place is the limit (`open`
  when the posting hints so): labellers called 198 of 200 verdicts for
  viewers outside it no (`eval/eligibility`, sets `ats` to `ats3`).
  Structured `country_code` fields on `locations[]` (or the offer) fill in
  countries when localized names (`Nederland`, `Deutschland`) don't parse as
  English text. Pay is a
  min, max,
  currency and period when given; `close_at` is the expiry. The canonical
  URL is the offer's careers page, often on the company's own domain;
  `posted_at` prefers `created_at` over `published_at`.
- *SmartRecruiters:* the postings list (pages of 100) has no descriptions;
  each posting's own request does. A daily ingest asks only for postings
  that are new or whose list entry changed (id, title, release date, job ad,
  reference, location): the rest reuse the stored raw item
  (`Store::live_raw`), so a re-ingest of a 223-posting board is three list
  requests, 1.7 s instead of 16 s. At most four are in flight per board.
  `verify` has no store and asks for the first 20 only. Internal postings
  are skipped. A company it doesn't know answers with an empty list. The
  experience level is used only where it names one level (`internship`,
  `entry_level`, `director`, `executive`): "Mid-Senior" and "Associate"
  span several. A company's own work-mode field ("Job Location", "Work
  Model", "Home based?", "Remote Eligible") wins over the location's
  `remote` and `hybrid` flags, which it often contradicts. A remote posting
  takes the same rule as a remote Recruitee offer, and `location.country`
  fills in the ISO country code when the text doesn't resolve.
- *Remote OK:* the first array element is a legal notice. Salaries are USD a
  year, 0 means not given, and the pay bounds drop junk values. Most of its
  text is UTF-8 read as Latin-1 ("Weâ\u{80}\u{99}re", "dafÃ¼r"; 163 of 196
  listings on 2026-12-10), so every field is repaired first
  (`markup::utf8_read_as_latin1`: a Latin-1 lead character and its
  continuation characters that decode as one UTF-8 character). It appends
  "Please mention the word \*\*WORD\*\*" to every description, and a few
  descriptions arrive as escaped HTML or with a literal `\n` between tags.
- *We Work Remotely:* RSS. The all-jobs feed holds only about ten of each
  category's newest, so each category feed is read too and merged by guid;
  a failing category feed is skipped (its slug may have changed), the
  all-jobs feed must load. Not a complete list: expiry and staleness close
  its jobs. `region` is who may apply; `country`, when present, is narrower
  and wins. "Anywhere in the World" alone is the board's default, not
  evidence (2 of 11 such postings in `eval/eligibility` were open to all five
  viewers), so it is remote with `elsewhere` not stated.
- *Workable:* the search jobs.workable.com uses, not a published API, so it
  may change without notice (`loker verify` notices). Remote jobs only, 20 a
  page, a second apart. A remote job's location is the employer's, not a
  limit (17 of 60 in `eval/eligibility` said "work from anywhere" or named
  other places), so places the description names win; otherwise Workable's
  place is a yes for the people in it, and everyone else gets `open` when the
  posting hints so, else `not_stated`. The stored description adds the
  requirements section, which often says where the hire must be. Only
  staleness closes its jobs.
- *Workable boards* (`workable:<account>`, not the search above): one
  request per board (`apply.workable.com/api/v1/widget/accounts/<account>`,
  `details=true` for descriptions) returns every published job, so the fetch
  is the complete board, keyed by shortcode. Workable answers only the
  lower-case account and 404 for an unknown one. The answer names the
  company once, not per job, so the fetch copies it onto each job as
  `company_name` (the check reads it too, with no page request), else the
  account names it. A job is listed once per city under one shortcode (52
  jobs listed 196 times on one board), so the fetch keeps the first and adds
  the others' locations to it, or the copies would overwrite each other on
  every ingest. `locations[].countryCode` fills in ISO country codes when a
  country name doesn't parse as English text. `telecommuting` jobs take the
  remote Recruitee rule. That
  flag is all the widget says, so a board with any other job also asks
  Workable's job list for its hybrid jobs alone (`/api/v3/accounts/<account>/jobs`
  with `workplace: ["hybrid"]`, 10 a page, paged by `token`): 33 of 730 on
  one board, 4 requests. The fetch marks them `workplace: hybrid`; the rest
  are on-site. A failed list fails the fetch, or the labels would flip
  between ingests. `experience` is a
  level only where it names one (as SmartRecruiters'): "Mid-Senior level" and
  "Associate" span several. No pay fields; `posted_at` prefers `created_at`
  over `published_on`.
- *JSON-LD careers pages* (`jsonld:<url>`, canonicalized to `jsonld:<host><path>`):
  fetches the careers page over HTTPS (`http://`, credentials, ports, queries and
  non-domain hosts are rejected). If the page embeds Schema.org `JobPosting` JSON-LD
  directly (object, array or `@graph`), those postings are used; otherwise same-origin
  sub-links under the careers path are fetched (falling back to `/sitemap.xml` when
  the page has none, capped at 500 pages and 20 during `verify`, at most 4 in flight
  per host). Every open role on the page is listed, so `complete_id` is the detail
  path and removed roles close automatically; if a detail page fails with a transient
  non-404/410 error, a previously stored raw listing is reused when available and
  otherwise the fetch is marked incomplete so missing roles are not closed.
  `hiringOrganization`, `datePosted`, `validThrough`, `employmentType`, `baseSalary`,
  `jobLocationType` (`TELECOMMUTE`), `applicantLocationRequirements` and
  `jobLocation` map through the shared normalizers; a `TELECOMMUTE` posting with no
  structured locations also checks a short leading `"Remote · <place>"` line in the
  description before falling back to `eligibility_text`.
- *Y Combinator:* no JSON API; each page is Rails + Inertia with its data in
  one `data-page` attribute. Listing routes are capped (20 on the landing
  page, 36–50 per role or location) and ignore pagination, but the sitemap
  is complete and each company page lists all its jobs: one sitemap request,
  then one per company. Company pages carry no descriptions, so pay, visa
  and experience come from the board's fields. The apply link is a login
  redirect, so the posting is the apply URL. Only an age is given ("23
  days", "over 1 year"), so `posted_at` is that age back from the first
  fetch that saw the listing; the store keeps that date afterwards
  (`SourceMeta::dated_by_age`), or every fetch would move it and rewrite
  every listing. The site
  rate-limits per path with minutes-long 429s and no `Retry-After`: pages
  are a second apart and a 429 is retried after 20 s and 40 s. About 10% of
  the sitemap's job URLs already 404. A job refreshes only when its company
  page is fetched and staleness closes it after 30 days, so `--pages 50` (40
  companies a page) covers the board; smaller runs take the next window each
  day of the shuffled, undated sitemap. A location is options separated by
  " / ": in "City, ST, CC" only the last part is a country (CA there is
  California); "Remote (US; CA)" is open to those countries only; "Remote
  (San Francisco, CA, US)" means living nearby, a maybe in that country; a
  bare "Remote" keeps the office countries and says nothing about anyone
  else; with no remote option the job is on-site at its first office.
- **Common Crawl** (a board finder, not a job source; `commoncrawl.rs`):
  `cluster.idx` (about 100 MB) is streamed and only the blocks whose key
  range can hold one of the ATS hosts are range-read from
  `data.commoncrawl.org`; `index.commoncrawl.org`'s query server returned
  504s throughout when measured. A 5xx on a block is retried like a network
  failure. A block's sort key (SURT) is lower-cased, so the board comes from
  each record's `url`, which keeps Lever's case. A crawl is read once
  (`discovery_runs`).
- **Exa and Parallel** (board finders; `websearch.rs`): one POST per
  ATS for each query, sharing 100 results (16 for Ashby, 14 for each other
  ATS), each limited to that
  ATS's hosts (Exa takes the board hostnames; Parallel takes the apex
  domain, which matches its subdomains, and
  answered 402 when measured, so only its stubbed shape is tested). Each
  result's URL goes through `Board::from_url` like a file's lines; titles
  and excerpts are ignored, since the check names the company. A failed
  query is reported and the rest still run; only all failing fails the run.
  A board's finder is `exa` or `parallel`; each query sent is a
  `discovery_runs` row (`exa:<query>`, lower case, spaces collapsed), so it
  isn't paid for twice. The engine is the only one that knows what else it
  has, so loker sends what it knows instead: each request's exclude list
  (`Store::search_exclusions`) holds that ATS's boards any search returned,
  newest first, then its live boards by job count, cut to the engine's cap
  per request, as one path per board on its main host
  (`websearch::board_path`). One search per ATS is what makes the cap go
  far: with three ATSs, three lists held about 2,700 boards (all of Lever's) for the same
  cost, since both engines charge by result. It also stops Exa's lean
  to Ashby from crowding out the others. A board on another
  host (`boards.greenhouse.io`) can still come back; it's only counted
  again. Excluding helps more than it seems: the boards searches find are
  the ones they find again, while most crawl-only boards never come up.

**Descriptions.** `html_to_md` turns a source's HTML into Markdown with
`htmd`, which escapes Markdown characters in text. Employers type Markdown
into HTML fields too, so three rules in `markup.rs` run around it: HTML that
starts escaped (`&lt;p&gt;`) is unescaped up to its first real tag; a
literal `\n` after a closing tag and before the next tag is dropped; and in
the Markdown, a line's `\-` list marker is unescaped, as is a pair of `\*\*`
or `\*\*\*` runs on one line that opens before a word and closes after one.
A lone or spaced `\*` (footnotes, "m/w/\*"), a line-leading `\*` (footnote or
bullet), `\#` (hashtags) and `\_` stay escaped, and so does a Markdown link,
which a source's autolinking has usually broken already. On the 2026-12-10
database 256 of 3,903 live descriptions changed and the rest stayed byte for
byte. Descriptions are read only at ingest, so stored listings take a change
here when their source is ingested again (the listing's hash changes);
listings no longer in a feed keep their text until they close.

**Company logos.** Opt-in: `company_logos = true` at the top of
config.toml. A logo is the URL a source links, kept as `companyLogo` on
the stored job and on `Job` (search's full view and `get_jobs`, so CLI
`--json` and MCP too), never fetched by loker. Adapters read it where the
source keeps it (Himalayas' and Jobicy's `companyLogo`, Remote OK's
`company_logo` or `logo`, the `<img>` We Work Remotely's description starts
with, Workable search's `company.image`, Y Combinator's
`company.small_logo_url`, Breezy's `company.logo_url`); the other ATS boards'
APIs carry none. `tidy` keeps
only an absolute `https://` URL with a host and no credentials, at most
2,048 bytes (`normalize::logo_url`). The switch is applied in one place:
`Store::ingest` drops the logo unless `Batch::company_logos`, so with it off
every stored job, hash and output is byte for byte what it was before logos
existed. Turning it on changes the hash of each listing that has a logo, so
the next ingest of its source updates it and its job; turning it off does
the same the other way. Like descriptions, a listing no longer in its feed
keeps what it had until it closes, and a merged job keeps a logo while any
of its live listings stored one. The description is untouched: We Work
Remotely's logo stays in its Markdown as an image. Y Combinator's
`logo_url` is a signed link that changes on every fetch and would rewrite
every listing, so the small logo is used.

**Ids.** A canonical id is `j_` plus a hash of the first listing's source and
id, assigned once and never recomputed.
A merge keeps the oldest job's id and deletes the others; `merged_jobs`
(migration 0015) records where each deleted id went, written by
`Store::ingest` once the merged job's row is gone. Its target is always the
surviving job: a later merge of the survivor repoints the rows that named it,
so a lookup is two keyed reads however long the chain. A deleted id that is
assigned again drops its row. `Store::job_status` answers `Live` (active),
`Closed` (with `closed_at`), `Merged { into }` (the survivor, which may itself
be closed) or `Unknown`. Ids merged away before 0015 have no row and read
`Unknown`, as do jobs deleted with no listing left (`merge_pending`,
`rebuild_pending`), which name no survivor.

**Read-only replicas.** `Store::open_read_only(path, readers)` serves a copy
of the database that another machine writes and `sqlite3_rsync` refreshes. It
opens with `SQLITE_OPEN_READONLY`, never creates the file, sets no
`journal_mode`, runs no migrations and no passes, and holds up to `readers`
connections (`Store::open` holds one). The file's bytes never change, or the
next sync would find it changed. It refuses a database this binary would
rewrite (`ReadOnlyError`), since search reads derived columns: `Schema` when
the applied migrations aren't exactly the embedded ones (missing, unknown, or
a changed checksum), `Pending(Pass)` when a row would be rebuilt, merged,
classified, given role bits or derived again under this binary's stamps (the
`*_pending` queries, stopped at the first row). Open the database once with a
writable loker of the same version, then sync. The copy keeps the writer's
WAL mode, so a reader needs `-wal` and `-shm` beside it: SQLite creates them
when the directory is writable, and reads a read-only directory only when both
already exist (`tests/read_only.rs`). A writing connection that closes last,
such as the sync's, deletes them, so give the server a directory it can write. A read-only connection never checkpoints, so the
`-wal` it leaves stays empty. `Store::data_version` is the `completed_at` of
the newest completed ingest run, read from the newest row back: a cache key
and the data's age. `Store::job_description` returns a job's stored
description (`NewJob::description_md`), which no `Job` view carries:
Markdown that `htmd` (pure mode) made from the source's HTML, with GFM
tables; text `<` is escaped as `\<`, but link and image URLs pass through
as written (`javascript:` included), so render and sanitize it as untrusted.
`Store::live_source_count` counts the sources (a company board or an
aggregator feed) with a live listing, by one index seek per source; the
`boards` table counts only discovered boards, ingested or not. A failed run doesn't move it; nor does `loker roles
enrich` on its own, whose changes show with the next ingest.

## Changing things

**A new source**
1. A module in `loker-sources` with `fetch` and `transform`, and an explicit
   arm for the new variant in each `Source` method (`impl Source` denies
   `clippy::wildcard_enum_match_arm`, so the compiler lists every one).
2. Use the shared normalizers; keep source quirks in the adapter.
3. A route with one sample payload in the e2e stub.
4. `loker verify <source>` passes against the live source.

A company board on an existing platform (`greenhouse:<board>`) is a config line,
not code.

**A new field on a job**
1. Optional on `NewJob`, omitted when empty (rule 5). A field only some
   installs want (`company_logo`) is dropped in `Store::ingest` behind a
   config switch, so others' stored jobs don't change.
2. Each adapter fills it or sets `None`; the compiler lists every one.
3. A precedence rule in `dedup::merge`.
4. Storage: nothing. The merged job is stored and hashed as JSON; add a
   generated column (a migration) only if SQL must filter or sort on it.
5. The `Job` output type, then regenerate `schema/v1` (an optional field is an
   additive change within v1).

**A change to the role vocabulary**
Ids are stable: once data uses one it is never renamed, reused or given a new
meaning; labels and definitions may change, and clients must accept ids they
don't know. Bump `role::VERSION` and note the change here.
- Add: a `Role` variant, its `info()`, and append it to the end of `Role::ALL`
  (bit positions in `canonical_jobs.role_bits` follow `Role::ALL` and
  `Modifier::ALL` order; never reorder without bumping `classify::RULES`, and
  63 bits total are available).
- Split: new narrower roles with the old id in their `also_in`, so filters on
  the old id still find them.
- Move: change `home` and `also_in`; the id stays.
- Retire: set `replaced_by`; stop emitting it.
`tests/role.rs` checks the invariants (every id listed, homes are families,
no cycles, no name shared with a modifier).

**A change to the role rules**
Phrases in the `classify.rs` tables are lowercase whole words with
punctuation as spaces ("Full-Stack" is "full stack", "ML/AI" is "ml ai"),
most specific role first; the first match is the primary role. Bump
`classify::RULES`; `Store::open` then classifies stored jobs again.

**A new rule**
A function with no IO next to the rules it belongs with, called from the store.
Shared normalizers stay simple: add a rule when `loker sources eval` or an
eval under `eval/` shows what the current ones miss.
If it needs a test, test the function directly with a table of cases (see
`cluster_rules` in `tests/dedup.rs`).

## Known exceptions

- **Liveness decisions live inside `Store::ingest`:** the truncation guard,
  expired-or-stale, reopening. They should move into a pure module like `dedup`.
- **Matching is an exact key.** Near-miss titles ("Sr. Backend Eng" vs
  "Senior Backend Engineer") don't merge.

## When to change the design

Nothing here is needed now; each change waits for its trigger.

| Change | Trigger |
|---|---|
| An `Adapter` trait and shared fetch methods (JSON-LD, RSS) | About 10 adapters, or the first HTML source |
| A read pool beside the one writer connection `Store::open` opens (a server that only reads uses `Store::open_read_only`) | A long-running server that also writes, with concurrent clients |
| More signals inside `dedup::cluster` (location, apply-URL domain) to tell apart listings that share a key | `sources eval` shows blocked keys hiding real separate jobs |
| Fuzzy matching across keys (a new candidate query, e.g. by company) | `sources eval` or real use shows missed merges. A real design change, not a tweak. |
| One query for a search's count and page (a window function), role ids as a plain column, or an estimated `total` past some size | Searches that match most of the jobs take over a second in `eval/scale` on a database people actually have |
| Hybrid semantic search beside BM25: `mdbr-leaf-mt` embeddings stored as int8 at 1,024 dimensions (1,028 bytes a job, about 100 MB per 100k jobs), fused with BM25 by reciprocal rank (k = 60, top 100), and vector-only hits gated by cosine in two tiers: at least 0.30 when BM25 found something, 0.70 (or suppress vector-only results) when it found nothing, so a query with no real match ("cobol mainframe", "veterinarian") stays empty. Benchmarked by hand, not shipped: tuning nDCG@10 0.705 / 0.743 (BM25 0.681 / 0.711) and holdout 0.755 / 0.728 (judged 0.796 / 0.776; BM25 0.709 / 0.731) on Opus / DeepSeek judges | Searches people run miss jobs that use other words for the same work, and an embedding model fits in the binary and the ingest time |

New kinds of data (company profiles, salary data, application tracking) get
their own types and follow the same pipeline; they don't go into `NewJob`.
