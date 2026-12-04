# Tools

`total-recall` exposes one tool surface through MCP and the CLI. The `mcp`
subcommand starts a JSON-RPC 2.0 stdio server bound to one harness. The CLI
requires `--harness` for store-backed commands.

## MCP tools

MCP publishes the bare names below. A client may display a `total-recall_`
prefix derived from the server registration name.

| Tool | Purpose | CLI equivalent |
|---|---|---|
| `harness` | Report the bound harness. | — |
| `help` | Return the version and generated CLI help. | `--help`, `help` |
| `skill` | Return the bundled usage guide. | `skill` |
| `list_sessions` | List session summaries, including the session-level model when recorded. | `list` |
| `profile_session` | Counts, timestamps, events, index status, and session-level model. | `profile` |
| `extract_messages` | Extract normalized messages. | — |
| `extract_user_messages` | Extract verbatim user messages. | `user-messages` |
| `extract_by_type` | Extract selected message and derived entry types. | `extract-by-type` |
| `index_sessions` | Build or refresh search indexes. | `index` |
| `do_android_dream_of_electric_sheep` | Search indexed content and thinking. | `do-android-dream-of-electric-sheep` |
| `summary_cache` | Inspect cached summary blocks and the unsummarised tail. | `summary-cache` |
| `summarise_from` | Summarise from the first unsummarised message ID. | `summarise-from` |
| `chat_with_mercury` | Send one message to Mercury 3. | `chat` |
| `cache_delete_latest` | Delete the newest summary-cache block. | `cache-delete-latest` |
| `he_said_she_said_they_did` | Read user text, assistant text, actions, and compaction boundaries. | `he-said-she-said-they-did` |
| `prior_period_summary` | Summarise a prior period and orient the next session. | `prior-period-summary` |
| `line_histogram` | Profile a file's line sizes or extract a line range. | — |

`extract_messages` and `line_histogram` are MCP-only. There are no CLI
`extract` or `line-histogram` commands.

## Selecting sessions and windows

A partial `session_id` selects the most recent matching session. An omitted or
empty ID selects the most recent session for session-scoped MCP tools. The CLI
accepts `--session <id>`; `index` and search accept repeatable `--sessions <id>`.

MCP listing always uses its window. Indexing and search use their window when
`session_id` is omitted or empty. `hours_back: 0` means that tool's default
window, not the whole store. Use `all: true` for the whole MCP store; it cannot
be combined with a non-zero `hours_back`. `directory` filters by a
case-insensitive literal substring of the session directory.

| Operation | MCP default | CLI default | Whole store |
|---|---|---|---|
| List | 240 hours | `--hours 0`: unbounded | MCP `all: true`; CLI `--hours 0` |
| Index | 24 hours | `--hours 0`: unbounded | MCP `all: true`; CLI `--hours 0` |
| Search | 48 hours | `--hours 48` | MCP `all: true`; CLI `--hours 0` |
| Prior-period rollouts table | 24 hours | 24 hours | Not configurable |

MCP listings select at most 200 rows before applying the response byte budget.
The meta record reports `window_count`, and overflow metadata reports
`records_returned` and `records_total`.

## Extraction

`extract_by_type` accepts any combination of `user`, `assistant`, `tool`,
`thinking`, `todo`, `compaction`, `questions`, and `model_change`; an empty
selection or `all` selects every type. Injected synthetic user records are
skipped unless `include_injected: true` or `--include-injected` is set.

`list_sessions` rows and `profile_session` metadata carry the session-level
`model: {id, providerID, variant}` when the harness records one. This is a
convenience/default, not a claim that every message used that model.
Assistant records from `extract_messages` and `extract_by_type` carry `model`
only when their own harness record contains identity; missing members such as
`variant` are `null`. Message identity is never inferred from the session
model.

Use `extract_by_type` with `types: ["model_change"]` (CLI:
`--type model_change`) for the compact stream of explicit model changes. The
record carries `model` and, when the harness records it, `previous`. OpenCode
reads `model-switched` rows, Pi reads `model_change` events, and Codex reports
changes between `turn_context` model records.

`extract_messages` and `extract_by_type` read from the last compaction point by
default. Pass `full: true` or `--full` for the whole session. User-message
extraction and `he_said_she_said_they_did` always read the full session.

MCP extraction defaults to the most recent 100 records, with `limit` capped at
1000 and `max_bytes` capped at 8 MiB. `offset` is 0-based; omit it for the most
recent page, or start at 0 and advance by the number of returned data records.
There is no `next_offset` field.

CLI extraction is unbounded unless `--limit` or `--max-bytes` is supplied.
`--max-record-bytes` independently clamps each record. Notices and truncation
information go to stderr so stdout remains a data stream.

For exact tool inputs and results, use `max_record_bytes: 0` or
`--max-record-bytes 0`. A positive message clamp truncates `content` and
`thinking`; `extract_by_type` instead emits a valid JSON preview marked
`_truncated: true` when its record exceeds the clamp.

## Output and overflow

MCP `help`, `skill`, and `line_histogram` return text. Other MCP tools return a
compact JSON array whose first element is a `type=meta` record.

When a record array exceeds `max_bytes`, the response keeps a never-torn array
prefix followed by an `--- [EOF-TRUNCATED] ---` marker. The marker names a
private JSONL overflow file (mode 0600 on Unix) containing the complete selected
stream, including the meta record. Files live under the system temporary
directory in `total-recall/` and are removed by later capped calls once older
than 24 hours. Use MCP `line_histogram` to inspect them.

CLI presentation is command-specific:

| Command | Default | Options |
|---|---|---|
| `list` | Text rows | `--markdown`, `--json` |
| `profile` | Text | `--json`, `--no-cache` |
| `user-messages` | JSON array | `--markdown`, `--json` |
| `extract-by-type` | Raw `type,timestamp,json` lines | Presentation flags are ignored |
| `he-said-she-said-they-did` | Bounded JSON record array | `--max-bytes` |

Profile caching is on by default. `--no-cache` or MCP `cache: false` forces a
recompute without updating the cache.

## Indexing and search

Indexes cover message content and readable thinking. Codex encrypts reasoning at
rest, so that content is unavailable. Search uses Tantivy query syntax over the
`content` and `thinking` fields and returns up to 10 hits per searched session,
merged by relevance.

Search freshness-checks each index against the adapter's payload stamp and
rebuilds it when the source changes. Missing or corrupt indexes are reported in
the search metadata rather than treated as empty history.

Indexes and caches are disposable. Their locations are listed in
[Configuration](configuration.md#generated-files).

## Optional summaries

`summarise_from`, `prior_period_summary`, and `chat_with_mercury` call an LLM.
The other tools need no API key.

Run `summary_cache` before `summarise_from`; `from_id` must equal the tail's
first unsummarised message ID. `cache_delete_latest` rolls back one cached block
and is not an LLM call.

`prior_period_summary` covers work since the last compaction boundary, or the
whole session when there is no boundary. It includes recent rollouts, available
plan/todo information, commits, and an orientation summary. It does not infer
in-flight work or next steps. Its prompts are byte-bounded; when older context
is dropped, the metadata reports the dropped bytes and message count.

Todo history is derived from recorded todo updates on every harness. Sessions
without recorded updates have no todo history to report.

## Parameters

Use MCP `tools/list` for the served schemas and `total-recall --help` or
`total-recall <command> --help` for CLI arguments. Global `--root PATH`
selects the store for either surface; see
[Configuration](configuration.md#storage-roots). Unknown MCP fields and
out-of-range numeric values are rejected by name. Report tools default to
`max_bytes: 16384`; extraction defaults to 8 MiB.
