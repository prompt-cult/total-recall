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
| `extract_messages` | Extract normalized messages. | `extract-messages` |
| `extract_user_messages` | Extract verbatim user messages. | `user-messages` |
| `extract_by_type` | Extract selected message and derived entry types. | `extract-by-type` |
| `search` | Lossless retrospective retrieval: search session content and thinking through the columnar read pipeline, then extract source records. | `search` |
| `fast_check` | Lossless fast pre-filter: a time-bounded exact-literal scan over the store, without indexing or extraction. | `fast-check` |
| `summary_cache` | Inspect cached summary blocks and the unsummarised tail without calling an LLM. | `summary-cache` |
| `summarise_from` | Lossy context booting: summarise from the first unsummarised message ID. Opt-in LLM tool. | `summarise-from` |
| `chat` | Lossy context booting: one-call summary-LLM key check and chat completion. Opt-in LLM tool. | `chat` |
| `cache_delete_latest` | Delete the newest summary-cache block without calling an LLM. | `cache-delete-latest` |
| `he_said_she_said_they_did` | Lossless current reading: user text, assistant text, actions, and compaction boundaries. | `he-said-she-said-they-did` |
| `prior_period_summary` | Lossy context booting: summarise a prior period and orient the next session. Opt-in LLM tool. | `prior-period-summary` |
| `line_histogram` | Profile a file's line sizes or extract a line range. | `line-histogram` |
| `transfer_ticket` | Novate or adopt a ticket between sessions (the shared ticket store). | `transfer-ticket` |

### CLI/MCP parity and intentional asymmetries

MCP tools and CLI commands are the same surface; the table above is the
authoritative map. Two asymmetries are intentional and named here rather than
silently dropped: the CLI `mcp` subcommand starts the server (there is no
`mcp` tool — the server is the tool surface), and the MCP `harness` tool
reports the bound harness as `harness: <name>` (the CLI has no `harness`
command; the binding is the `--harness` flag or `HARNESS` env). Every other
CLI command maps to one MCP tool and back.

`extract-messages` is store-backed and uses the global `--harness` and
`--session` options. It also accepts the global extraction bounds such as
`--full`, `--limit`, `--offset`, `--max-bytes`, and `--max-record-bytes`.
`line-histogram` operates on a file and does not require a harness:

```bash
total-recall --harness codex --session <id> extract-messages
total-recall line-histogram dump.txt --mode extract --line 42
```

## Three read modes

Choose the mode by fidelity:

| Mode | Tools | Fidelity and use |
|---|---|---|
| **In the now** | `he_said_she_said_they_did`; `extract_messages` or `extract_by_type` for verbatim records | **Lossless.** Read the current conversation: user text, assistant text, actions, and compaction boundaries. No LLM. |
| **Retrospective** | `search`, then extraction; `fast_check` for an exact-literal pre-filter | **Lossless.** Locate where something was said across session history, then read the source record. `fast_check` finds hits without indexing or extraction. Search ranking selects records; it does not rewrite them. No LLM. |
| **Context booting** | `summarise_from`, `prior_period_summary`, `chat` | **Lossy.** Optional LLM summaries compress history for orientation and can omit detail. Use a lossless tool when exact wording, evidence, or completeness matters. |

CLI equivalents are `he-said-she-said-they-did`, `search`,
`summarise-from`, `prior-period-summary`, and `chat`. Start with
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
The listing's text header reports `window_count` and the exact row range shown
with its `next_offset` continuation (#140: `offset`/`limit` are real paging
params on `list_sessions`).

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
to 16384 bytes. Every windowed output is TEXT with a header stating the exact
range — `records {start}..{end} of {total}` — and the continuation
`next_offset: {end}` (or `next_offset: none — fully covered`). `offset` is
0-based; omit it for the most recent page, or start at 0 and continue with
`offset = next_offset` (#149: the continuation is always explicit).

CLI extraction is unbounded unless `--limit` or `--max-bytes` is supplied.
`--max-record-bytes` independently clamps each record. Notices and truncation
information go to stderr so stdout remains a data stream.

For exact tool inputs and results, use `max_record_bytes: 0` or
`--max-record-bytes 0`. A positive `max_record_bytes` clips the record's text
in the view and appends the law-3 pointer to the full record:
`… [clipped N bytes — full record: sid://<session>?record=<key>]`.

## Output and overflow

Every tool's primary output is TEXT (laws 4-5): each tool picks its own obvious
format — a markdown bullet list for `list_sessions`, a delimited
`--- #N [ROLE] ts ---` / `--- #N type=… ts=… ---` view for the extract tools,
bullet hits for `search`, named sections for the summary tools. The MCP
modality JSON-escapes the text via the standard crate (law 4); there is no
record-array envelope and no JSONL sink.

| Control | Contract |
|---|---|
| `max_bytes` | Default **16384** bytes for report tools and **8 MiB** for extraction; accepted from 1 through the hard ceiling of **8 MiB (8,388,608 bytes)**. Extraction also accepts 0 for its default; larger values are rejected, never unbounded. |
| `max_record_bytes` | Per-record extraction clamp; **0** disables clamping and preserves exact tool inputs/results. Positive values accept 1..=8388608 bytes. A clamped record always carries its `sid://` pointer (law 3). |
| `offset`/`limit` | Real paging; the header states `records start..end of total` and `next_offset` (or `none — fully covered`). `list_sessions` takes `offset`/`limit` too. |
| Overflow file | Mode-600 plain-text **`.txt`** under **`$TMPDIR/total-recall/`** carrying the WHOLE output; pruned by later capped calls after **24 hours**. Publication is fail-closed: a write failure is an error, never a marker pointing at a missing file (#148). |

When text exceeds `max_bytes`, the response is the text cut at a line boundary
followed by the `--- [EOF-TRUNCATED] ---` marker naming the full file with a
`file://` pointer and `next_offset` (the first full-report line NOT returned).
Use MCP `line_histogram` (`mode=extract, start=next_offset`) to continue from
the file.

**Never shrink output by piping it through `head`, `tail`, or a filter**
(`grep`, `jq`, ...) to cut it down. Those can silently discard the
`--- [EOF-TRUNCATED] ---` marker and hide the overflow. Bound the call with
`max_bytes`, page with `offset`/`next_offset`, and run `rg`/`line_histogram`
against the overflow file, which always holds the complete stream. The same
rule applies to CLI output: when `--max-bytes` is set, truncation notices go
to stderr so stdout remains a data stream — read stderr before treating
stdout as complete.

CLI output is the same text the MCP tool serves:

| Command | Output | Options |
|---|---|---|
| `list` | Markdown bullet list | `--hours`, `--max-bytes` |
| `profile` | Markdown card | `--max-bytes` |
| `user-messages` | Delimited text view | `--limit`, `--offset`, `--max-bytes`, `--max-record-bytes` |
| `extract-by-type` | Delimited text view | same |
| `he-said-she-said-they-did` | Text report | `--max-bytes` |
| `fast-check` | Header + hit bullets + trailer | `--literal`, `--hours`, `--max-bytes` |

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

`fast_check` is the companion for unindexed or live sessions: a time-bounded
exact-literal scan (case-sensitive, no regex) over the store with no indexing
and no extraction. It serves the same TEXT as the CLI `fast-check` command —
a header (literal, window, cutoff, harness), one `- timestamp | session_id |
message_id | excerpt` bullet per match, and a `# fast-check — hits … | elapsed_s …`
trailer — through the same overflow contract below. `hours: 0` (or omitted)
is unbounded; 1 or more bounds the scan to the last N hours.

Intermediates and caches are disposable. Their locations are listed in
[Configuration](configuration.md#generated-files).

## Optional summaries

`summarise_from`, `prior_period_summary`, and `chat` are the
three lossy, LLM-backed read tools. They are opt-in: the default build compiles
no LLM vendor, and MCP keeps all three out of `tools/list` until its
compiled-in default provider's key is configured. The lossless inventory is
unchanged.

Build with `--features groq`, `--features mistral`, `--features
ollama`, or a combination to compile a vendor. MCP discovery is enabled by
`GROQ_API_KEY` in a Groq-first build, `MISTRAL_API_KEY` in a Mistral-only
build, or `OLLAMA_API_KEY` in an Ollama-only build. A vendor-free build
exposes none of the three tools. CLI commands remain listed in help but fail
before any request when the provider is unknown, not compiled in, or
missing/empty its key.

Keys may come from the process environment, the MCP registration's environment
block, or a `.env` at or above the working directory. The CLI's global
`--provider groq|mistral|ollama` selects the vendor for all three commands.
`chat` also accepts an MCP `provider` parameter;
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
