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
| `profile_session` | Counts, timestamps, events, and session-level model. | `profile` |
| `extract_messages` | Extract normalized messages. | — |
| `extract_user_messages` | Extract verbatim user messages. | `user-messages` |
| `extract_by_type` | Extract selected message and derived entry types. | `extract-by-type` |
| `search` | Lossless retrospective retrieval: search session content and thinking through the columnar read pipeline, then extract source records. | `search` |
| `summary_cache` | Inspect cached summary blocks and the unsummarised tail without calling an LLM. | `summary-cache` |
| `summarise_from` | Lossy context booting: summarise from the first unsummarised message ID. Opt-in LLM tool. | `summarise-from` |
| `chat_with_summary_llm` | Lossy context booting: one-call summary-LLM key check and chat completion. Opt-in LLM tool. | `chat-with-summary-llm` |
| `cache_delete_latest` | Delete the newest summary-cache block without calling an LLM. | `cache-delete-latest` |
| `he_said_she_said_they_did` | Lossless current reading: user text, assistant text, actions, and compaction boundaries. | `he-said-she-said-they-did` |
| `prior_period_summary` | Lossy context booting: summarise a prior period and orient the next session. Opt-in LLM tool. | `prior-period-summary` |
| `line_histogram` | Profile a file's line sizes or extract a line range. | — |

`extract_messages` and `line_histogram` are MCP-only. There are no CLI
`extract` or `line-histogram` commands.

## Three read modes

Choose the mode by fidelity:

| Mode | Tools | Fidelity and use |
|---|---|---|
| **In the now** | `he_said_she_said_they_did`; `extract_messages` or `extract_by_type` for verbatim records | **Lossless.** Read the current conversation: user text, assistant text, actions, and compaction boundaries. No LLM. |
| **Retrospective** | `search`, then extraction | **Lossless.** Locate where something was said across session history, then read the source record. Search ranking selects records; it does not rewrite them. No LLM. |
| **Context booting** | `summarise_from`, `prior_period_summary`, `chat_with_summary_llm` | **Lossy.** Optional LLM summaries compress history for orientation and can omit detail. Use a lossless tool when exact wording, evidence, or completeness matters. |

CLI equivalents are `he-said-she-said-they-did`, `search`,
`summarise-from`, `prior-period-summary`, and `chat-with-summary-llm`. Start with
the two lossless modes; summary-LLM tools are opt-in. `summary_cache` and
`cache_delete_latest` remain available without an LLM because they only inspect
or modify cached summaries locally.

## Selecting sessions and windows

A partial `session_id` selects the most recent matching session. An omitted or
empty ID selects the most recent session for session-scoped MCP tools. The CLI
accepts `--session <id>`; search also accepts repeatable `--sessions <id>`.

MCP listing always uses its window. Search uses its window when
`session_id` is omitted or empty. `hours_back: 0` means that tool's default
window, not the whole store. Use `all: true` for the whole MCP store; it cannot
be combined with a non-zero `hours_back`. `directory` filters by a
case-insensitive literal substring of the session directory.

| Operation | MCP default | CLI default | Whole store |
|---|---|---|---|
| List | 240 hours | `--hours 0`: unbounded | MCP `all: true`; CLI `--hours 0` |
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
1000. Its default byte budget is the 8 MiB ceiling; report tools instead default
to 16384 bytes. `offset` is 0-based; omit it for the most recent page, or start
at 0 and advance by the number of returned data records (or the overflow
marker's `records_returned`). There is no `next_offset` field.

CLI extraction is unbounded unless `--limit` or `--max-bytes` is supplied.
`--max-record-bytes` independently clamps each record. Notices and truncation
information go to stderr so stdout remains a data stream; CLI paging notices may
include a `next_offset` suggestion.

For exact tool inputs and results, use `max_record_bytes: 0` or
`--max-record-bytes 0`. A positive message clamp truncates `content` and
`thinking`; `extract_by_type` instead emits a valid JSON preview marked
`_truncated: true` when its record exceeds the clamp.

## Output and overflow

MCP `help`, `skill`, and `line_histogram` return text. Other MCP tools return a
compact JSON array whose first element is a `type=meta` record.

| Control | Contract |
|---|---|
| `max_bytes` | Default **16384** bytes for report tools and **8 MiB** for extraction; accepted from 1 through the hard ceiling of **8 MiB (8,388,608 bytes)**. Extraction also accepts 0 for its default; larger values are rejected, never unbounded. |
| `max_record_bytes` | Per-record extraction clamp; **0** disables clamping and preserves exact tool inputs/results. Positive values accept 1..=8388608 bytes. Byte-budget overflow alone does not clamp records. |
| `offset` | Paging cursor; advance by the marker's `records_returned` or by the number of returned data records. There is no `next_offset` field. |
| Overflow file | Mode-600 JSONL under **`$TMPDIR/total-recall/`** with the complete selected stream, meta first; pruned by later capped calls after **24 hours**. |

A positive `max_record_bytes` clamps `content` and `thinking`; `extract_by_type`
emits a valid JSON preview marked `_truncated: true` when a record exceeds the
clamp. Byte-budget overflow alone does not clamp records.

When a record array exceeds `max_bytes`, the response keeps a never-torn array
prefix followed by an `--- [EOF-TRUNCATED] ---` marker naming the complete
mode-600 JSONL file under `$TMPDIR/total-recall/`. Each line is one compact JSON
object, with meta first; later capped calls prune files older than 24 hours. Use
MCP `line_histogram` to inspect them.

Page with `offset`, advancing it by the marker's `records_returned` (or by the
number of returned data records), not by bytes. There is no `next_offset` field.

**Never shrink output by piping it through `head`, `tail`, or a filter**
(`grep`, `jq`, ...) to cut it down. Those can silently discard the
`--- [EOF-TRUNCATED] ---` marker and hide the overflow, so records beyond the
first page are lost. Bound the call with `max_bytes`, page with `offset`, and
run `jq`/`rg`/`line_histogram` against the overflow file, which always holds
the complete stream. The same rule applies to CLI output: when `--max-bytes` is
set, truncation notices go to stderr so stdout remains a data stream — read
stderr before treating stdout as complete.

CLI presentation is command-specific:

| Command | Default | Options |
|---|---|---|
| `list` | Text rows | `--markdown`, `--json` |
| `profile` | Text | `--json` |
| `user-messages` | JSON array | `--markdown`, `--json` |
| `extract-by-type` | Raw `type,timestamp,json` lines | Presentation flags are ignored |
| `he-said-she-said-they-did` | Bounded JSON record array | `--max-bytes` |

The profile is computed fresh on every call, routed through the columnar read
pipeline (live session map + clock-checked per-harness intermediate).

## Search

Search covers message content and readable thinking. Codex encrypts reasoning at
rest, so that content is unavailable. The query is tokenized on
whitespace/punctuation and matched case-insensitively; up to 10 hits per
searched session are returned, merged by token-occurrence score.

There is no index to build or refresh: each selected session is read through
its per-harness columnar intermediate — the clock check reuses the parquet
when it is fresh and rebuilds it whole when the source has moved — and a
session that cannot be read is named in the `unreadable` list of the search
metadata, never treated as empty history.

For retrospective reading, use `search` to find candidate source records,
then `extract_messages` or `extract_by_type` to read them verbatim. Search is
a lossless selection step, not a lossy summary.

Intermediates and caches are disposable. Their locations are listed in
[Configuration](configuration.md#generated-files).

## Optional summaries

`summarise_from`, `prior_period_summary`, and `chat_with_summary_llm` are the
three lossy, LLM-backed read tools. They are opt-in: the default build compiles
no LLM vendor, and MCP keeps all three out of `tools/list` until its
compiled-in default provider's key is configured. The lossless inventory is
unchanged.

Build with `--features mercury`, `--features mistral`, or both to compile a
vendor. MCP discovery is enabled by `INCEPTION_API_KEY` in a Mercury-first build
or `MISTRAL_API_KEY` in a Mistral-only build. A vendor-free build exposes none of
the three tools. CLI commands remain listed in help but fail before any request
when the provider is unknown, not compiled in, or missing/empty its key.

Keys may come from the process environment, the MCP registration's environment
block, or a `.env` at or above the working directory. The CLI's global
`--provider mercury|mistral` selects the vendor for all three commands.
`chat_with_summary_llm` also accepts an MCP `provider` parameter;
`summarise_from` and `prior_period_summary` use the compiled-in default provider.
No configured provider or key means no outbound request.

Run `summary_cache` before `summarise_from`; `from_id` must equal the tail's
first unsummarised message ID. Both read through the columnar pipeline, and the
summary ledger is valid only while the session's source clock is covered by the
ledger's write clock — a stale ledger reads as absent, so coverage restarts at
ID 1. `summarise_from` size-bounds the slice into chunks (one LLM call and one
append-only block per chunk, so an over-cap slice is chunked, never a dead
end), and every block record, footer, and ledger row states both figure pairs:
the raw slice's chars/tokens and the prompt's actual bytes/tokens, plus the
clipping policy in force (`tool->500B, text->1500B, thinking dropped`).
`cache_delete_latest` rolls back one cached block locally and is not an LLM
call.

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
`max_bytes: 16384`; extraction defaults to the 8 MiB ceiling.
