# total-recall

Total recall for your agents. Rollouts passed by reference. Session history
mined as long-term memory on every harness you run.

Fast log mining of agent session rollouts, as an MCP server or a CLI. Reads
the session store a coding agent already writes on your machine and turns it
into a queryable long-term memory.

## Why

The NOOA paper ([arXiv:2607.20709](https://arxiv.org/abs/2607.20709))
advocates for pass-by-reference over the historic rollouts. We do not
serialize program state into the prompt. The model sees a bounded preview of
each event of the past, be it user text, agent thinking or tool calls. Large
events such as tool call results are linked to. Aggressive caching is used
to speed up queries. Every coding agent already writes the full rollout to
disk. Those harness-specific files are the long-term memory. total-recall
has pluggable backends that read those storage files to provide agents with
tooling to query into months or years of history. The window is for working.
The long-term harness store is for remembering.

Log mining needs no LLM at all. Every profile, extract and search tool works
in a vendor-free build with no API key: see
[Configuration](docs/src/configuration.md#build-features). Compaction
summaries are opt-in through the fast
[Inception Mercury 3](https://www.inceptionlabs.ai), a diffusion LLM at
1,068 tok/s. Feel free to send a PR to expand the model set or feature set,
to give us agents that have total recall and bring self-sovereign continuous
LLM improvements to the masses!

## What it does

### `list_sessions` — rollout index

The rollouts of the listing's window with id, title, times, directory,
message and tool counts, byte size, parent/children. Optional bounds:
`hours_back` (a window in hours, 1 or more; 0 or omitted = the 240-hour
default) and `directory` substring filter; `all: true` lists the whole
store. `max_bytes` (default 16,384) is the response budget: the listing
renders as many of the most recent rows of the window as the budget holds
and states how many rows the window holds but did not
print. The bound lives where the data lives: the OpenCode SQLite
implementation pushes the window, the directory substring and the row cap
into SQL — aggregates are computed only for the listed rows, through the
store's `message(session_id, …)` and `part(session_id)` indexes, and the
window count is a bare `COUNT(*)` — and the file-based harnesses test mtime
and directory before reading a payload. A scoped listing costs what it asks
for, not what the store holds.

Each entry also carries `aliases`: other session directory names that resolve
to the same underlying rollout payload. The vibe store can hold two directories
for one rollout (for example a resumed session that kept its content under a
new directory name); `list_sessions` emits one canonical entry per payload —
the id whose directory-name date prefix agrees with the session's start time —
and lists the rest under `aliases`, so a caller paging the index never
processes the same rollout twice. `aliases` is empty for a unique session.
The two id arrays a row carries are bounded: the 10 most recent child ids and
the 10 first alias names travel with the row, `child_session_count` and
`alias_count` state the true totals beside them and the row's `notice` says
what it held back, so no session's subagent fan-out can spend the response
budget on its own — raise `max_bytes` for a wider slice.
When a rollout payload cannot be read (permissions, I/O error), the entry is
still listed — with counts from whatever could be read — and carries a
`read_error` message so damage is visible in the index instead of the
payload silently appearing empty.

Every read path carries the same contract: a payload that cannot be resolved
or read returns a descriptive error naming the path, and the tool surfaces it
as a tool error (or exits 2 on the CLI). "Unreadable" is never reported as
"found nothing". A payload that exists and is genuinely empty is not damage
and still reads as an empty session. `index_sessions` propagates the same
error rather than building an empty index. A JSONL line that fails to parse
is skipped with a `WARN` carrying its line number, so a short read is
diagnosable.

### Bounded extraction — `extract_messages` / `extract_user_messages`

Both MCP tools return a bare compact JSON array. Element 0 is a `type=meta`
record; later elements are `type=message` records. Defaults are `limit` 100
(maximum 1000) and `max_bytes` 8 MiB. Omit `offset` for the most recent page;
set a 0-based `offset` to page forward.

The meta record carries `total_records`, `offset`, `limit`, `max_bytes`, and
`clamped_record_indices`. There is no `next_offset`: advance by the number of
returned data records, or by the EOF marker's `records_returned` after an
overflow. `max_record_bytes: 0` disables per-record clamping; otherwise it
accepts `1..=8388608` bytes.

When the array would exceed `max_bytes`, the never-torn fitting prefix is
followed by an `--- [EOF-TRUNCATED] ---` marker naming a mode-600 pure-JSONL
overflow file containing every selected record. The CLI has its own stream
rules: extraction is unbounded unless `--limit` or `--max-bytes` is supplied;
`--max-record-bytes` independently clamps each record.

### `extract_by_type` — recovery records

Select `user`, `assistant`, `tool`, `thinking`, `todo`, `compaction`,
`questions`, individually, in combination, or `"all"`.

MCP `extract_by_type` returns a meta record followed by `type=entry` records
(`entry_type`, timestamp, and source record). The CLI `extract-by-type`
instead emits only raw `type,timestamp,json` lines, with no `#` header and no
`# TRUNCATED` trailer; notices go to stderr. Both surfaces use the same
selection and bounding parameters. Injected user records are skipped by
default; pass `include_injected: true` (MCP) or `--include-injected` (CLI) to
include them.

Legacy Vibe sessions re-parse native `messages.jsonl` records. Unified Vibe
sessions use the normalized replay projection; other harnesses derive entries
from the normalized message stream. Public message and entry records omit the
internal `tool_calls_summary` field. Non-empty assistant call summaries move to
the public `tool_calls` field; `extract_by_type` tool entries also carry
`tool_call_name` and `tool_call_input`.

For current OpenCode v2 tool states, text items in `state.content[]` are
preserved verbatim and file items are preserved as compact JSON objects, joined
in source order with newlines. Legacy `state.output` remains the fallback.
OpenCode tool records carry native `state.input` as `tool_call_input`; adapters
without native input retain the summary-derived string fallback.

Exact tool input and result fidelity requires `max_record_bytes: 0`. A positive
per-record clamp can truncate extracted content; `extract_by_type` emits valid
JSON, using an `_truncated: true` object preview when the cap can hold the marker
and a smaller valid JSON preview otherwise. Byte-cap overflow alone does not
clamp records: the JSONL overflow file carries every selected record after any
explicit per-record clamp.

### Question/answer pairs — `extract_by_type` with `questions`

`extract_qa_pairs` is retired. Use MCP `extract_by_type` with
`types: ["questions"]`, or CLI `extract-by-type --type questions`. The result
contains the question text, header and options where available, paired with
the answers the user selected or typed. Unanswered or cancelled questions
produce no pair; harnesses without question tools simply produce no entries.

This is a session-scoped extraction: `session_id` selects one session and
`full` controls whether the whole session or only the post-compaction slice is
read. There is no multi-session window mode.

### `index_sessions` / `index` — tantivy shadow indexes

Builds or refreshes a full-text index per session using
[tantivy](https://github.com/quickwit-oss/tantivy), from the normalized
message stream of any harness. One document per message that carries text:
`content` and `thinking` are both indexed; `session_id`, `role`,
`timestamp`, and the message sequence number are stored for display. For
OpenCode `reasoning`, unified Vibe reasoning, and Pi `thinking` are indexed.
Codex encrypted reasoning is skipped.

The index lives in a shadow folder next to the session store, never inside
it:

| Harness | Shadow root |
|---------|-------------|
| opencode | `~/.local/share/opencode/.tantivy/` |
| vibe | `~/.vibe/logs/.tantivy/` |
| codex | `~/.codex/.tantivy/` |
| pi | `~/.pi/agent/.tantivy/` |

Each session gets `<shadow root>/<session_id>/`, plus a
`total-recall-meta.json` marker (`session_id`, `doc_count`, `built_at`).
Re-indexing a session replaces its index from scratch — the folder is
disposable, can be deleted at any time, and MUST NOT be committed.

MCP: `hours_back` defaults to 24 — the natural call indexes the last day,
not the whole store; `all: true` is the explicit whole-store opt-in.

CLI:

```bash
# Index specific sessions (partial ids) or everything newer than --hours
$B --harness opencode index --sessions ses_f5a4ea5e
$B --harness opencode index --hours 24

# Print the index presence flag alongside the usual session/profile output
$B --harness opencode list
$B --harness opencode --session ses_f5a4ea5e profile
```

### `do_android_dream_of_electric_sheep` — full-text search

Searches the per-session tantivy indexes with tantivy query syntax
(`QueryParser` over the `content` and `thinking` fields), merging the top 10
hits per session into one ranking ordered by score. Session selection is
the `session_id` parameter takes one
partial id, resolving to the most recent match (an unmatched id is reported
in the header, not fatal); empty means the window — all sessions updated
within `hours_back` (default 48), or `all: true` for the whole store,
optionally filtered by `directory` substring. Sessions without an
index are listed as not indexed (run index first) and skipped; a corrupt
index is reported in the header, not fatal.

Hit lines carry the matched text and are marked `thinking` when the term
matched only a message's thinking content:

```
ses_f5a4ea5e | 0.5395 | 2026-09-19T10:02:00Z | ASSISTANT (thinking) | contemplating the electric sheep dream
```

CLI:

```bash
$B --harness opencode do-android-dream-of-electric-sheep --query 'tantivy' --hours 48
$B --harness opencode do-android-dream-of-electric-sheep --query 'shadow AND index' --sessions ses_f5a4ea5e
```

MCP tools over the same adapters; the generated surfaces are the authority
for parameters — `tools/list` for the MCP tools, `total-recall --help` for
the CLI. `list_sessions` and `profile_session` carry a `has_tantivy_index`
flag, set by the server, not by the adapters.

### `profile_session` cache — on by default, staleness-checked

`profile --no-cache` (CLI global flag) and the MCP `profile_session` tool
(`cache: false`) turn the cache off for a call; by default the profile is
served from an on-disk cache inside
the adapter's shadow root: `<shadow root>/tr_<session-id>_meta.json`. One
flat JSON file per session, sibling of the per-session index folders, same
disposable rules as the shadow indexes: never inside the session store,
MUST NOT be committed, safe to delete at any time.

Staleness is checked against one cheap time-updated source — for opencode a
single `SELECT time_updated` row (never the full `list_sessions` aggregates);
for the file-based harnesses the source file's mtime. The cache is fresh when
`time_updated_ms <= cache_mtime_ms + 15_000` (15 s tolerance). Fresh → served
from the cache; stale, missing, or corrupt → recomputed as today and the
cache is rewritten. With `--no-cache` (or `cache: false` on MCP), behaviour is
byte-for-byte the recompute path and no cache file is created.

### The summary cache — blocks

The summary cache is the same shadow-root discipline with a different freshness
key: not wall-clock staleness but the session's **message-id coverage**. A
ledger per session, `<shadow root>/tr_<session-id>_summary.csv`, records one
row per summarised **block** — 11 columns,
`from_id,from_ts,to_id,to_ts,user,assistant,tool,thinking,chars,tokens_est,part_file`
— where the ids are 1-based message sequence numbers in the session stream and
the part texts live beside it in `tr_<session-id>_summary_parts/`. There is no
backward compatibility with the v0.15.0 3-column ledger (alpha): a malformed or
short row invalidates the ledger — it is treated as empty and the file is
dropped; orphaned part files may be clobbered later.

The cache is an explicit, inspectable data structure with three tools around
it (each also a CLI subcommand: `summary-cache`, `summarise-from`,
`cache-delete-latest`):

- **`summary_cache`** — read-only introspection: the cached blocks with their
  id ranges, type counts, chars and token estimates, plus the **tail** (the
  first unsummarised id and what a summarise from there would cost), or
  `tail: null` when everything is covered. Never calls the LLM. A malformed
  disposable ledger is dropped as empty.
- **`summarise_from`** (`session_id` + `from_id`) — summarise from an explicit
  id. The guard: `from_id` must be the first unsummarised id (one past the
  last block's `to_id`, or `1` with no blocks) — anything else is an error
  naming the expected id. On success: the composed parts
  (`### part N: from_ts → to_ts (ids from_id..to_id)`) plus the
  `summary cache:` footer, and the new block stored.
- **`cache_delete_latest`** — roll the cache back one block: the newest ledger
  row and its part file are deleted and the new cache status is returned. No
  blocks → an error, not a no-op.

`list_sessions` rows carry a `summary_cache` marker
(`{through_id, through_ts}`, absent when nothing is cached), so a listing
alone shows what each session's cache covers through.

The cached JSON is validated on read through a
[RFC 8927 JSON Type Definition](https://www.rfc-editor.org/rfc/rfc8927)
schema, `schemas/profile-cache.jtd`: `jtd-codegen` compiles it into the
standalone validator in `src/profile_cache_types.rs`, and any cached payload
that fails that gate (or whose `event_type` strings are not known
`EventType` variant names) is treated as corrupt and recomputed. Regenerate
the validator after changing the schema:

```bash
cargo install --locked --git https://github.com/prompt-cult/json-type-definition-RFC-8927 --rev 7a3cbe9d5fb28288fc3b0fc59a5bbef6d37e88bf jtd-codegen
jtd-codegen --target rust schemas/profile-cache.jtd > src/profile_cache_types.rs
```

(The generated file also carries the typed envelope and the
`TryFrom` conversion into `SessionProfile`; re-apply that adaptation after
regenerating.)

## The scope contract

The natural call is the cheap call. Every tool defaults to the smallest
useful scope, work is bounded where the data lives (a window or a directory
is pushed into the store query, so a call costs what it asks for, not what
the store holds), and breadth is an explicit opt-in — never a default, never
a silent clamp.

- **Session tools** (`profile_session`, `extract_messages`,
  `extract_user_messages`, `extract_by_type`, `summary_cache`,
  `summarise_from`, `cache_delete_latest`, `prior_period_summary`,
  `he_said_she_said_they_did`): one `session_id` partial match; empty = the
  most recent session.
- **Listing/window tools** (`list_sessions`): `hours_back` and optional
  `directory`; `all: true` is the whole store. `index_sessions` and search
  additionally accept one `session_id`; when empty they use their window.
  `0` means the tool's default window, never the whole store. `all: true`
  combined with a real `hours_back` is rejected. Every rejection names the
  cheap forms. The same rule governs numeric input: `limit` above 1000, a
  `max_bytes` above the 8 MiB ceiling, a `line`/`start` below 1, and an empty
  search query.
- Unknown parameters are rejected by name — a typo is a silently unscoped
  call otherwise — and every served schema states the bounds the handlers
  enforce (`minimum`, `maximum`).
- Listings render as many of the most recent rows as the response budget
  holds (at most the 200 the store query bounds) and state how many rows the
  window holds but did not print.
- The CLI keeps its own doctrine: stdout is a stream, `0` means unbounded,
  and the command typed is the scope asked for. The MCP tools — the ones an
  agent calls on the caller's behalf — reject the unscoped call instead.

## Ingestion guardrails

Mercury calls are guarded by measured, documented limits (probed against a
Pay-As-You-Go key on 2026-09-15 with real rollout payloads, 5k/10k/20k
tokens, concurrency ramped 1→64). The free tier carries the same caps —
1,000 requests/min, 1M input tokens/min, 100k output tokens/min — and
exceeding any of them returns HTTP 429:

- **The binding limit is ~1M input tokens/minute** (the documented input
  cap). Requests/min (1,000) and output tokens/min (100,000) never bind for
  compaction workloads.
- **Per-call input cap: 450,000 tokens — 90% of Mercury 3's 500K context
  window** (half of the model's 1M window, deliberately, so summarisation
  keeps headroom and sends more of the session intact rather than pruning
  harder; ~4 chars/token), leaving the rest for the completion. A 100MiB
  rollout is never slung in one call; an over-cap prompt is rejected with an
  error, never truncated. Practical calls stay far below the cap — tool
  results are snipped to 500 chars in prompt assembly, and a prompt built
  from a whole session is held to a byte budget, so an over-cap prompt is
  never assembled in the first place.
- **Concurrency: 4 in-flight requests** with ~10k-token prompts. Measured
  sweet spot: ~22k input tok/s with zero rejections, p50 latency 1.9s
  (latency is flat across payload sizes and concurrency). Beyond
  concurrency 8 the 429 wall arrives with no throughput gain.
- **429 handling**: at most 5 retries, then a descriptive error naming the
  status and the exhausted budget — never a silent drop. `Retry-After`
  (seconds form) is honoured in full and capped at 10s per attempt, so
  `Retry-After: 0` comes back immediately; with no parseable header the wait
  doubles from 1s (1s, 2s, 4s, 8s, capped at 10s). Every 429 is logged via
  `tracing`.
- **5xx handling**: 3 retries at ~1s spacing, then an error naming the
  status. The two budgets are independent: 429s never consume 5xx retries
  or vice versa.

These contracts are asserted against a local mock server in
`tests/mercury_guardrails.rs`; no test ever calls the real API.

### `prior-period-summary` — a summary of a prior period

An orientation summary of a prior period of work. The period is the work
since the session's last compaction boundary — the work after that boundary.
A session with no compaction points has no earlier period, so the
summary covers the whole session up to now. On opencode the compaction
boundary is the typed compaction part, which prose quoting the marker text
cannot forge.

1. Makes two parallel Mercury 3 calls: current state summary + user goals/tasks/steers
2. Lists recent rollouts (24h filter, configurable) with the current session marked SUMMARISED
3. Lists plan/todo files from `.tmp/delegation/` and `~/.vibe/plans/`
4. Folds in the period's todo log (opencode) — items opened and closed with
   timings, the state-change history, and a churn note when items open
   faster than they close, with the human's recent steers read into it —
   and the commits made in the period
5. Appends a compaction-points FYI footer (the last few compaction points
   with message/line counts since each) and a fixed orientation warning:
   the summary does not attempt to show what was in-flight or the next
   steps — those are known from the todo list, the user's most recent
   inputs, and the commit history — so take stock and get your bearings
   before picking up the work
6. Assembles output in deliberate ordering for autoregressive LLMs: metadata first, ground truth next, substance middle, action last

CLI: `total-recall --harness <h> --session <id> prior-period-summary [--provider mistral]`.

## Supported tools

| Tool | Storage | Chat history repos / gists | Rust CLI |
|------|---------|---------------------------|----------|
| Mistral Vibe | JSONL (`~/.vibe/logs/session/`) | [gist: mistral-vibe-chat-history](https://gist.github.com/simbo1905/b79ba81f637e9e235d55e4853e3dc299) | Yes |
| OpenCode | SQLite (`~/.local/share/opencode/`) | [simbo1905/opencode-chat-history](https://github.com/simbo1905/opencode-chat-history) | Yes (`--harness opencode`) |
| Codex | JSONL (`~/.codex/sessions/`) | native rollout store | Yes (`--harness codex`) |
| Pi | JSONL (`~/.pi/agent/sessions/`) | native rollout store | Yes (`--harness pi`) |

## Compaction prompt research

The compaction prompts and strategies in this tool are informed by [badlogic's context compaction research](https://gist.github.com/badlogic/cd2ef65b0697c4dbe2d13fbecb0a0a5f).

Key findings from that research:
- OpenCode has a separate "prune" mechanism for tool outputs beyond 40k tokens
- Amp uses manual "handoff" instead of auto-compaction

This tool takes the best of each: it preserves recent messages, prunes large tool outputs, and uses Mercury 3 for fast summarization.

## Build features

The LLM vendor is a **compile-time cargo feature**. A vendor is a third-party
service that can be acquired, renamed or disappear entirely, so no build of
this tool requires one: the default build has both vendors, and a vendor-free
build is a first-class artifact.

```toml
[features]
default = ["mercury", "mistral"]
mercury = ["dep:dotenvy"]   # Inception Mercury 3 (the default provider)
mistral = ["dep:dotenvy"]   # Mistral, selected with --provider mistral
```

```bash
cargo build --release                        # both vendors (default)
cargo build --release --no-default-features   # vendor-free
```

A **vendor-free build makes no LLM calls and needs no API key** — it never
reads `INCEPTION_API_KEY` or `MISTRAL_API_KEY`, and does not even load a `.env`
file.

| Tool | Vendor-free build | Default build |
|------|-------------------|---------------|
| `list_sessions`, `profile_session`, `extract_messages`, `extract_user_messages`, `extract_by_type`, `index_sessions`, `do_android_dream_of_electric_sheep`, `summary_cache`, `cache_delete_latest`, `he_said_she_said_they_did`, `harness`, `help`, `skill`, `line_histogram` | works | works |
| `chat_with_mercury` (MCP), `chat` (CLI) | registered; returns an error naming the missing feature | calls Mercury |
| `summarise_from` (MCP), `summarise-from` (CLI) | registered; the guard and a covered tail serve the cache with no LLM call, a real summarise returns an error naming the missing feature | calls Mercury only when there is something new to summarise, or `--provider mistral` |
| `prior_period_summary` (MCP), `prior-period-summary` (CLI) | registered; returns an error naming the missing feature | calls Mercury, or `--provider mistral` |

The LLM-backed **MCP tool names stay in `tools/list` in every build** — clients
bind by name — and the call itself returns the error:

```
LLM provider `mercury` is not compiled into this build: it was built without the
`mercury` cargo feature. Rebuild with `cargo build --release --features mercury`,
or use the vendor-free build (`--no-default-features`) — it makes no LLM calls and
needs no API key, and every log-mining tool still works. Vendors compiled into
this build: none.
```

`--provider` selects between the vendors compiled into the build
(`mercury`, `mistral`); a vendor that is not compiled in fails the same way, and
an unrecognised name is refused rather than silently falling back to Mercury.
Vendor identity (endpoint, model, key variable) is the gated part; the
OpenAI-compatible chat transport itself compiles in every build but is
unreachable without a vendor constructor.

## Usage

CLI output is command-specific: `list` and `profile` default to human-readable
text; `list --markdown` and `user-messages --markdown` select Markdown;
`--json` selects JSON where supported. `extract-by-type` always emits raw
`type,timestamp,json` lines and ignores the presentation flags.

`--version` prints the compiled build version. `-h`, `--help`, and `help` print
that same version line first, followed by the generated help page; the MCP
`help` tool returns the same combined text. Release builds receive the version
from the release tag, while source builds use Git metadata. The product version
is not maintained in `Cargo.toml`; see
[the build-version design](docs/rust-build-version.md).

```bash
cargo build --release
B=./target/release/total-recall

# Built version (release automation supplies the tag; source builds use Git)
$B --version

# Help and version details: the same version line first, then the help page
$B --help

# List rollouts for a harness (--harness is required; vibe | opencode | codex | pi;
# mistral-vibe is an alias for vibe)
$B --harness vibe list

# Profile: counts, compaction markers, interesting events (cache is on by default)
$B --harness vibe --session 4836855e profile
$B --harness vibe --session 4836855e --no-cache profile

# Extract what the user said verbatim
$B --harness vibe --session 4836855e user-messages --markdown

# Raw recovery dump by type (one `type,timestamp,json` record per line)
$B --harness vibe --session 4836855e extract-by-type --type user --type thinking
# CLI extraction is unbounded by default; bound it explicitly when paging large
# sessions (--limit/--offset/--max-bytes/--max-record-bytes, notice on stderr)
$B --harness vibe --session 4836855e extract-by-type --type all --limit 100 --offset 0

# Todo-list edits, question/answer pairs, compaction points — the folded
# derived types of extract-by-type (todo-history and extract-qa-pairs are
# retired into it)
$B --harness opencode --session ses_ee8e8f72 extract-by-type --type todo
$B --harness opencode --session ses_ee8e8f72 extract-by-type --type questions

# The summary cache as an explicit data structure: inspect it, summarise an
# explicit range, roll it back one block
$B --harness vibe --session 4836855e summary-cache
$B --harness vibe --session 4836855e summarise-from --from-id 5
$B --harness vibe --session 4836855e cache-delete-latest

# Total recall: state summary + user goals/steers + rollouts table + plan files
$B --harness vibe --session 4836855e recall

# Build/refresh per-session tantivy shadow indexes, then full-text search them
$B --harness opencode index --sessions ses_f5a4ea5e
$B --harness opencode do-android-dream-of-electric-sheep --query 'compaction' --sessions ses_f5a4ea5e

# Total recall with Mistral instead of Mercury (for A/B comparison)
$B --harness vibe --session 4836855e --provider mistral recall
```

Mercury-backed commands (`chat`, uncached `summarise-from`, and
`prior-period-summary` / `recall` / `compact`) require `INCEPTION_API_KEY` in the
environment or a `.env` at or above the working directory. For
`--provider mistral`, set `MISTRAL_API_KEY` instead. A vendor-free build
(`--no-default-features`) needs neither — see [Build features](#build-features).

## Environment: storage-root overrides and the sandbox guard

Each adapter resolves its storage root from `$HOME` by default (the live
store). To point the CLI and MCP server at fixtures or a scratch copy instead
— without ever touching live sessions — set the harness's root override.
Precedence: an explicit `with_root` (tests) > the env override (non-empty) >
the `$HOME`-derived default. An empty value counts as unset; an override that
resolves to nothing usable is an error, never a silent fall-back to `$HOME`.

| Harness | Env var | Default root |
|---------|---------|--------------|
| vibe | `TOTAL_RECALL_VIBE_ROOT` (or `TOTAL_RECALL_MISTRAL_VIBE_ROOT`) | `~/.vibe/logs/session/` |
| opencode | `TOTAL_RECALL_OPENCODE_ROOT` | `~/.local/share/opencode/opencode.db` (a directory also works; `opencode.db` inside it is used) |
| codex | `TOTAL_RECALL_CODEX_ROOT` | `~/.codex/sessions/` |
| pi | `TOTAL_RECALL_PI_ROOT` | `~/.pi/agent/sessions/` |

Three vibe store layouts are read, side by side:

- **pre-3.x** — flat `session_*/messages.jsonl` directories.
- **3.0** — a unified store per session under `unified/<uuid>/`, whose
  hash-chained `journal/*.jsonl` was the session's whole record.
- **3.1.2 and later** — the same unified store, with the session's records in
  content-addressed `chunks/<sha256>.json` files. The journal is now the
  store's *recovery* log and holds only the tail of a session, so the chunk
  files are what answer "what did the user say" — a session with 129 user
  turns reads as one turn when only the journal is walked.

The adapter detects the layout per session, reads the chunk store where it
exists and the journal where it does not, and reads the legacy
`messages.jsonl` directories unchanged. A layout it does not know is an
error, never an empty session: an unreadable store must never read as
"nothing found". Both stores are opened read-only.

Both opencode store layouts are read: pre-2.2 releases keep the log in
`session`/`message`/`part`; 2.2 and later write it to
`session_v2`/`session_message` (parts inlined in each row's data JSON,
`seq`-ordered) and migrate every old session over. total-recall detects the
layout per store, reads v2 where the pair exists — the frozen legacy copy would
hide the sessions 2.2 wrote after the bump — and falls back to the legacy
tables otherwise. The store is always opened read-only.

Set `TOTAL_RECALL_SANDBOX=1` to refuse to build any adapter whose root did not
come from its override. With the sandbox armed and no override set,
`make_adapter` fails closed with a descriptive error instead of reading the
live store — a mechanical guarantee that sandboxed dev/test runs never read
live sessions.

## MCP server

The binary runs as an MCP JSON-RPC 2.0 stdio server exposing `harness`,
`skill`, `help`, `list_sessions`, `profile_session`, `extract_messages`,
`extract_user_messages`, `extract_by_type`, `summary_cache`,
`summarise_from`, `chat_with_mercury`, `cache_delete_latest`,
`index_sessions`, `do_android_dream_of_electric_sheep`,
`prior_period_summary`, `line_histogram`, and
`he_said_she_said_they_did`.

`help` returns help and version details: the built release version followed by
the generated CLI help page. `skill` and `line_histogram` also return text.
Record-shaped tools return a bare compact JSON array whose first element is a
`type=meta` record.
Session tools take one `session_id`; listing/index/search tools take a window
when it is empty; `harness`, `help`, `skill`, `line_histogram`, and
`chat_with_mercury` need no session. The generated schemas are the parameter
authority: `tools/list` for MCP and `--help` for the CLI.

**Flood control.** Record-shaped tools default to `max_bytes` 16,384; bounded
extraction defaults to 8 MiB. An overflowing record response is written whole
to a mode-600 pure-JSONL file under `$TMPDIR/total-recall/`. The returned text
keeps the never-torn array prefix and appends an EOF marker naming the tool,
counts, full path, and 24-hour prune policy. Text-path tools (`help`, `skill`,
`line_histogram`) overflow to a text file. The marker carries the file's line
histogram, and MCP `line_histogram` can inspect any file by path.

**Bounded prompts.** The two LLM prompts the recall path sends are byte-bounded
on the way in, on the same principle: the newest context is kept, the oldest
dropped, and the drop reported — in a marker line inside the prompt and as the
prompt byte sizes and dropped counts in the timing comment the response already
carries. A session too large to summarize in one call therefore costs a bounded
prompt instead of a request that cannot be ingested.

```bash
$B mcp
```

Each server instance is bound to exactly ONE harness, set by the installing
config via the `HARNESS` environment variable (or `--harness <name>` on the
`mcp` subcommand — the flag wins if both are given). Tools take no harness
parameter; the `harness` tool reports the bound value. If the harness is
unset or unknown the server refuses to start: it prints the reason to stdout
and stderr and exits 2.

MCP publishes bare names such as `prior_period_summary`. A client may display a
`total-recall_` prefix derived from the registration key; keep the server key
`total-recall` for consistent display.

Register it in Mistral Vibe (`~/.vibe/config.toml`):

```toml
[[mcp_servers]]
name = "total-recall"
transport = "stdio"
command = "/path/to/total-recall"
args = ["mcp"]

[mcp_servers.env]
HARNESS = "vibe"
INCEPTION_API_KEY = "sk_..."
```

Register it in OpenCode (`~/.config/opencode/opencode.jsonc`):

```json
"mcp": {
  "total-recall": {
    "type": "local",
    "command": ["/path/to/total-recall", "mcp"],
    "environment": {"HARNESS": "opencode", "INCEPTION_API_KEY": "sk_..."}
  }
}
```

The snippets carry `INCEPTION_API_KEY` because a spawned server's working
directory is client-controlled. A `.env` is searched in that directory and its
ancestors, but the environment block is the reliable route. Alternatively
export `INCEPTION_API_KEY` in the shell that launches the client; the server
inherits it.

## Operations

- [opencode store vacuum](docs/opencode-store-vacuum.md) — measured breakdown
  of the opencode SQLite session store and the safe prune/vacuum/swap
  procedure.
- [`scripts/opencode-db-vacuum.sh`](scripts/opencode-db-vacuum.sh) — the
  helper script implementing that procedure (`check`, `counts`, `backup`,
  `vacuum-into`, `prune-events`, `swap`, `verify`). The store path comes from
  the `OPENCODE_DB` env var.

## Troubleshooting

- **"LLM provider `mercury` is not compiled into this build"** — the binary
  was built with `--no-default-features` (or without that vendor's feature).
  Rebuild with `cargo build --release --features mercury`, or keep the
  vendor-free build and use the log-mining tools, which need no key.

- **401 "Incorrect API key" from an LLM-backed tool** — the MCP server's
  environment block is missing `INCEPTION_API_KEY`. `chat_with_mercury`,
  `summarise_from`, and `prior_period_summary` need it; list/profile/extract,
  index/search, `skill`, `help`, and `line_histogram` do not.

## Setup

1. Get an Inception API key from [https://platform.inceptionlabs.ai](https://platform.inceptionlabs.ai)
2. Copy `.env.template` to `.env` and fill in your key (build-from-source CLI path; MCP servers get the key from their registration snippet's environment instead)
3. `cargo build --release` and use the CLI above

Steps 1–2 are only needed for Mercury-backed `chat`, uncached
`summarise-from`, and `prior-period-summary` / `recall` / `compact`. Every
log-mining tool and `skill` work from a vendor-free build with no key.

<!-- BEGIN: distribution (ticket 452) -->
## Install a release binary

Prebuilt archives ship on every tagged release. Asset names are
`total-recall_<version>_<target-triple>.tar.gz` — for example
`total-recall_0.7.0_x86_64-unknown-linux-gnu.tar.gz` — and each archive holds
the `total-recall` executable and the release's `SKILL.md` at its root. The
binary goes on your `PATH`; the skill goes into the skills directory
(`~/.config/opencode/skills/total-recall/SKILL.md`). The `skill` CLI command or
MCP `skill` tool serves it; `help` returns help and version details, with the
built release version first.

### mise

```bash
mise use github:prompt-cult/total-recall
```

mise selects the archive for your OS and CPU by reading the triple out of the
asset name, so the same line installs the right binary on macOS arm64, macOS
x86_64, Linux x86_64 and Linux arm64. It also fetches the release's
`SHA256SUMS` and verifies the download against it.

> The older `mise use ubi:prompt-cult/total-recall` spelling still resolves,
> but mise has deprecated the ubi backend in favour of the `github:` backend.

### aqua

aqua resolves assets through a registry entry rather than by inspecting release
names, so it needs a `registry.yaml` mapping this project's assets. The asset
layout above is what such an entry targets:

```yaml
packages:
  - type: github_release
    repo_owner: prompt-cult
    repo_name: total-recall
    asset: 'total-recall_{{trimV .Version}}_{{.Arch}}-{{.OS}}.tar.gz'
    format: tar.gz
    replacements:
      amd64: x86_64
      arm64: aarch64
      darwin: apple-darwin
      linux: unknown-linux-gnu
```

`aqua g -i prompt-cult/total-recall` works once that entry is in a registry
aqua is configured to read.

### Plain download

```bash
VERSION=0.7.0
curl -fsSLO "https://github.com/prompt-cult/total-recall/releases/download/v${VERSION}/total-recall_${VERSION}_x86_64-unknown-linux-gnu.tar.gz"
curl -fsSLO "https://github.com/prompt-cult/total-recall/releases/download/v${VERSION}/SHA256SUMS"
sha256sum --check --ignore-missing SHA256SUMS
tar -xzf "total-recall_${VERSION}_x86_64-unknown-linux-gnu.tar.gz"
install -m 0755 total-recall /usr/local/bin/
mkdir -p "${HOME}/.config/opencode/skills/total-recall"
install -m 0644 SKILL.md "${HOME}/.config/opencode/skills/total-recall/SKILL.md"
```

Substitute the triple for your platform: `aarch64-apple-darwin`,
`x86_64-apple-darwin`, `x86_64-pc-windows-msvc`, `x86_64-unknown-linux-gnu`, or
`aarch64-unknown-linux-gnu`.

### Verifying a download

Every release carries a `SHA256SUMS` over all five archives, one line each,
`<64 hex digits>` then two spaces then the bare asset filename. `sha256sum
--check SHA256SUMS` verifies them all; `--ignore-missing` verifies only the
archives you downloaded. mise reads the same file automatically. The archives
are built reproducibly, so a given source tree always yields the same digest.

Building from source instead: `cargo build --release`.
<!-- END: distribution (ticket 452) -->

## Requirements

- Rust toolchain (stable)
- `INCEPTION_API_KEY` in environment or `.env` (default build only)
- Optional: `MISTRAL_API_KEY` for `--provider mistral`

## Mercury 3 pricing

Prices as-at the Mercury 3 launch, October 2026.

| | Launch (50% off) | Normal |
|---|---|---|
| Input | $0.10/M tokens | $0.20/M tokens |
| Cached input | $0.01/M tokens | $0.02/M tokens |
| Output | $0.35/M tokens | $0.70/M tokens |
| Speed | 1,068 tokens/sec | same |
| Context | 1M tokens | same |

100M free tokens for new accounts.

## Documentation

The documentation site is at <https://prompt-cult.github.io/total-recall/>,
built from [`book.toml`](book.toml) and [`docs/src/`](docs/src) by
[`.github/workflows/pages.yml`](.github/workflows/pages.yml).

| Document | What it covers |
|----------|----------------|
| [docs site](https://prompt-cult.github.io/total-recall/) | installation, MCP registration, per-tool parameters, configuration, troubleshooting |
| [README](README.md) | this file — tools, build features, usage |
| [SECURITY.md](SECURITY.md) | key handling, what leaves your machine, read-only store access, reporting a vulnerability |
| [CONTRIBUTING.md](CONTRIBUTING.md) | the working contract is [`AGENTS.md`](AGENTS.md); the test suite is the review |
| [CHANGELOG.md](CHANGELOG.md) | every release, derived from the tag history |
| [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) | Contributor Covenant 3.0 |
| [LICENSE-MIT](LICENSE-MIT) · [LICENSE-APACHE](LICENSE-APACHE) | dual licensed `MIT OR Apache-2.0` |
| [docs/opencode-store-vacuum.md](docs/opencode-store-vacuum.md) | store-vacuum runbook (see [Operations](#operations)) |

## Install as a Codex plugin (local marketplace)

This repo is a multi-harness tool; the Codex plugin packaging lives only
under [`codex/`](codex/README.md). Everything needed to install it as a
Codex plugin from a local checkout:

- `codex/plugin.json` — the portable Agent Plugins manifest
- `codex/marketplace.json` — the marketplace catalog
- `skills/total-recall/SKILL.md` — the bundled skill

The `total-recall` binary must be installed and on `PATH`
(`cargo install --path .` or the release binary).

From a local checkout:

```bash
codex plugin marketplace add /path/to/total-recall/codex
codex plugin list --marketplace total-recall
codex plugin add total-recall@total-recall
```

Uninstall with `codex plugin remove total-recall@total-recall`.

For a repo-scoped install (when a project already has a `total-recall`
checkout), add `[plugins."total-recall@total-recall"] enabled = true` to the
project's `.codex/config.toml`.

Generic MCP / CLI install instructions for every harness live in
[`docs/src/mcp-setup.md`](docs/src/mcp-setup.md) — the Codex plugin is only
one deployment modality.
