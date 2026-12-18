# MCP server

`loker mcp` serves loker's tools over stdio, so any MCP client can search the
store. It reads the same database as the CLI and returns the same JSON as
`loker search --json`.

## Connect a client

The server is one command, `loker mcp`, with `loker` on the client's `PATH`.

**Claude Code**

```sh
claude mcp add --scope user loker -- loker mcp
```

**Codex**

```sh
codex mcp add loker -- loker mcp
```

which writes this to `~/.codex/config.toml`:

```toml
[mcp_servers.loker]
command = "loker"
args = ["mcp"]
```

**Any other client** takes a stdio server in its own config file, usually in
this shape:

```json
{
  "mcpServers": {
    "loker": { "command": "loker", "args": ["mcp"] }
  }
}
```

With Node and no install, `npx -y @0xrsydn/loker mcp` is the same server: put `npx` as
the command and `-y`, `@0xrsydn/loker`, `mcp` as its arguments. The first start
downloads the binary, and says so on stderr, never on stdout.

Add `"env": { "LOKER_HOME": "/path/to/home" }` to serve a store other than
`~/.loker`. config.toml is read each time it is needed, so edits apply without
restarting the server.

## Tools

| Tool | What it does |
|---|---|
| `search_jobs` | Search stored jobs. With `country` (and ideally `tz`) each job carries a verdict with a reason, and the result counts the matching jobs by verdict whatever `minVerdict` keeps |
| `get_jobs` | Full details for job `ids` from a search: eligibility evidence, pay, tags, every source |
| `list_roles` | The role vocabulary for `search_jobs`' `role` |
| `stats` | Active jobs, total and per eligibility scope |
| `sources_eval` | Per-source quality and overlap |
| `verify_sources` | Fetch sources live, store nothing, and check each adapter's invariants |

`search_jobs` takes `q`, `anyWord`, `country`, `tz`, `limit`, `offset`,
`minVerdict`, `seniority`, `experienceYears`, `postedWithinDays`, `role`,
`view` and `sort`. Bad input comes back as a tool error the model can read and
fix, such as "unknown country `Narnia`".

## The cheap flow

Search compact for jobs the viewer can apply to, then read the picks in full:

```json
{"q": "backend", "country": "ID", "tz": 7, "minVerdict": "yes", "view": "compact"}
```

then `get_jobs` with the chosen `ids`. A compact job is about a third of the
size of a full one. On a real question ("remote backend jobs I can take from
Indonesia"), a DeepSeek Flash agent in Pi used 10 tool calls and read 43K
characters this way, against 20 calls and 177K before these existed.

To see everything the viewer can apply to, search with an empty `q`,
`minVerdict: "maybe"` and `view: "titles"` (100 per page).

## Reading verdicts

- `yes`: the posting says the viewer can do it from where they are.
- `maybe`: probably possible, not settled. Worth offering, saying what is
  unsettled.
- `unknown`: the posting doesn't say. Not a recommendation; at most "check
  the posting".
- Jobs the viewer cannot take are dropped.

Keep `q` to the role and skills ("backend golang"). Where the viewer can work
from is `country`, not a query word.

## The agent skill

`loker skill show` prints a SKILL.md that tells an agent what loker is and how
its commands fit together. Save it where your agent reads skills to let it run
the CLI itself: first run, searching, keeping the store filled.
