---
name: loker
description: Search a self-hosted store of job listings with the loker CLI and keep it filled (ingest sources, discover company boards, check the setup). Use when asked to find jobs someone can apply to from where they live, or to run or maintain a loker install.
---

# loker

loker is a self-hosted job aggregator. It fetches listings from job sites and
company boards into a local SQLite database, merges the same job seen on
several sources, works out who may apply from where, and searches the result.
Everything goes through the `loker` command; `loker mcp` serves the same
search to agents over MCP.

## First run

1. `loker config init --country <ISO>` writes a starting config.
2. `loker ingest --all` fetches every source in it.
3. `loker doctor` checks the setup; run it whenever something looks wrong.
4. `loker search` reads the store; `loker stats` shows what is in it.

## Searching

- Pass the person's `--country` and `--tz` so each job carries a verdict
  (`yes`, `maybe`, `unknown`) with a reason. `unknown` means the posting
  doesn't say, not that they are excluded. If they would take on-site or
  hybrid work, add `--accept-onsite <city>` (JSON/MCP: `acceptOnsiteIn`).
- Browse short, then read the picks: `loker search --titles` or
  `loker search --compact`, then `loker get <id>`.
- To check whether anything fits, list everything they can apply to instead
  of trying many queries:
  `loker search --country ID --tz 7 --min-verdict yes --titles --limit 100`.
- Filter by what a job is with `loker search --role` (`loker roles` lists the
  values), not by title words.
- Add `--json` for the contract JSON, the same as the MCP tools return;
  `loker schema` prints its schemas.

## Keeping the store filled

- Sources are someone else's servers: ingest on a schedule, not in a loop.
  `loker verify` fetches one page per source and stores nothing.
- `loker discover` finds company boards in Common Crawl, for free.
  `loker discover --from exa --query "..."` asks a paid web search instead and
  needs a key. A query is sent once, so word it well: describe the companies
  wanted ("careers pages of robotics hardware startups"), not keywords.
- `loker roles enrich` is optional and needs a model configured.

## More

`loker help` lists every command and `loker help <command>` its options.
