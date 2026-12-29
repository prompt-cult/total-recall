---
name: total-recall
description: Total-recall MCP tool and CLI for mining agent session rollouts across OpenCode, Vibe/Mistral Vibe, Codex, and Pi. Use it for lossless in-the-now reading and retrospective search over the columnar read pipeline, or explicitly opt into lossy summary-LLM context booting.
---

# Total Recall

`total-recall` is an MCP server and CLI for mining agent session rollouts.
Run it as an MCP server with `total-recall mcp --harness <name>`, or use the
CLI directly. The CLI requires `--harness <name>` for store-backed commands;
the MCP server uses `--harness` first, then the `HARNESS` environment variable.

## Harnesses and storage roots

One binary and one tool surface serve every harness. `mistral-vibe` is an alias
for `vibe`.

| Harness | Built-in store | Environment override | Cache / intermediate roots |
|---------|----------------|----------------------|-------------|
| `opencode` | `~/.local/share/opencode/opencode.db` (a directory also works) | `TOTAL_RECALL_OPENCODE_ROOT` | `~/.local/share/opencode/.tr_cache/`, `.tr_intermediates/` |
| `vibe` | `~/.vibe/logs/session/` | `TOTAL_RECALL_VIBE_ROOT`, then `TOTAL_RECALL_MISTRAL_VIBE_ROOT` | `~/.vibe/logs/.tr_cache/`, `.tr_intermediates/` |
| `codex` | `~/.codex/sessions/` | `TOTAL_RECALL_CODEX_ROOT` | `~/.codex/.tr_cache/`, `.tr_intermediates/` |
| `pi` | `~/.pi/agent/sessions/` | `TOTAL_RECALL_PI_ROOT` | `~/.pi/agent/.tr_cache/`, `.tr_intermediates/` |

Root precedence is **global `--root` > non-empty harness environment override >
built-in default**. `--root` applies to the selected harness and is a global
option, so pass it before the subcommand:

```bash
total-recall --root /path/to/store --harness opencode list
total-recall --root /path/to/store --harness codex mcp
```

Register one MCP server per store. `--harness` selects the harness; `HARNESS`
is the MCP environment fallback.

## The actions

MCP publishes bare tool names. A client may display them with a
`total-recall_` prefix derived from the server registration key.

| MCP tool | CLI | What it does |
|---|---|---|
| `harness` | — | Report the harness this MCP server is bound to. |
| `help` | `--help` / `help` | Return help and version details: the built release version first, then the generated CLI help page. |
| `skill` | `skill` | Return this file through the capped-text path. |
| `list_sessions` | `list` | List rollout summaries with session-level model when recorded; MCP returns a markdown bullet list, one line per session. |
| `profile_session` | `profile` | Profile one rollout with session-level model; MCP returns a markdown profile card with one bullet per interesting event. Computed fresh on every call through the columnar read pipeline. |
| `extract_messages` | `extract-messages` | Extract normalized messages as delimited text; uses global `--harness`, `--session`, and extraction bounds. |
| `extract_user_messages` | `user-messages` | Extract verbatim user messages; injected records are skipped by default. |
| `extract_by_type` | `extract-by-type` | Select `user\|assistant\|tool\|thinking\|todo\|compaction\|questions\|model_change\|all`. MCP and the CLI return the delimited `--- #N type=… ts=… ---` text view. |
| `search` | `search` | Lossless retrospective retrieval: search session content and thinking through the columnar read pipeline, then extract the source record. |
| `fast_check` | `fast-check` | Lossless fast pre-filter: a time-bounded exact-literal scan over the store (case-sensitive, no regex), without indexing or extraction. Same scan as the CLI `fast-check`. |
| `summary_cache` | `summary-cache` | Inspect summary-cache blocks (raw AND prompt figures + clipping policy) and the unsummarised tail without calling an LLM. Ledger validity is the law-2 clock check. |
| `summarise_from` | `summarise-from` | Lossy context booting: summarise from the first unsummarised 1-based message id, size-bounded into one chunk per LLM call (one append-only block each). Opt-in LLM tool. |
| `chat` | `chat` | Lossy context booting: one-call summary-LLM key check and chat completion. Opt-in LLM tool. |
| `cache_delete_latest` | `cache-delete-latest` | Roll the summary cache back one block. |
| `he_said_she_said_they_did` | `he-said-she-said-they-did` | Lossless in-the-now report: user text, assistant text, actions, and compaction boundaries. |
| `prior_period_summary` | `prior-period-summary` | Lossy context booting: orientation summary of a prior period. Opt-in LLM tool. |
| `line_histogram` | `line-histogram` | Profile a file by line-size distribution or extract a bounded line range. This command does not require a harness. |
| `transfer_ticket` | `transfer-ticket` | Novate or adopt a ticket between sessions (the shared ticket store). |

CLI/MCP parity: MCP tools and CLI commands are the same surface (the table
above is the map). Two intentional asymmetries: the CLI `mcp` subcommand
starts the server (there is no `mcp` tool — the server is the tool surface),
and the MCP `harness` tool reports `harness: <name>` (the CLI has no
`harness` command; the binding is `--harness` / `HARNESS`). Every other
command maps both ways.

## Three read modes

Choose by fidelity, not convenience:

| Mode | Use | Fidelity |
|---|---|---|
| **In the now** | `he_said_she_said_they_did` for the full current-conversation report; `extract_messages` or `extract_by_type` for verbatim source records. | **Lossless.** User text, assistant text, actions, and compaction boundaries. No LLM. |
| **Retrospective** | `search` to locate where something was said, then extraction to read the source. `fast_check` is the exact-literal pre-filter for unindexed or live sessions. | **Lossless.** Search ranking selects records; it does not summarise them. No LLM. |
| **Context booting** | `summarise_from`, `prior_period_summary`, or `chat` when the user asks for orientation. | **Lossy.** LLM summaries compress history and can omit detail. Never substitute them for exact wording or evidence. |

Start with the two lossless modes. Summary-LLM tools are opt-in: the default
build has no LLM vendor, and MCP hides all three lossy tools until the
compiled-in provider's key is configured. `summary_cache` and
`cache_delete_latest` are local cache operations, not LLM calls.

The CLI equivalents are `he-said-she-said-they-did`,
`search`, `summarise-from`, `prior-period-summary`, and
`chat`.

### Per-call cost and which mode to choose

| Path | Actual per-call work | Use it when |
|---|---|---|
| `he_said_she_said_they_did` | Resolves the session, rereads and parses the **whole session**, computes compaction markers, and reads the summary ledger/status. The response cap limits output, not this source work. | You need the full ordered account of one known session: participant text, actions, and compaction boundaries. |
| `search` | Lists the selected scope from the live session map, reads each selected session through its per-harness columnar intermediate (clock check: reuse when fresh, whole rebuild when the source moved), and retrieves at most 10 hits per session with a 200-character matched fragment. | You need targeted retrieval across session history, then source extraction for exact evidence. |

`he_said_she_said_they_did` has **no report-cache fast path**. It calls
`read_session_mmap` on every invocation: legacy Vibe/Codex/Pi mmap and fully
parse JSONL; OpenCode queries indexed SQLite message/part rows and parses and
normalises the JSON; unified Vibe reads and parses/replays all chunk files (or
journal segments). It never consults the separate `profile_session` cache, and
existing summary-cache blocks do not satisfy or shorten the source read. Its
report header does include cache-block ranges and the watermark, but those are
context, not cached report content. Prefer extraction for an exact record or a
bounded slice rather than building the full report.

Search cost depends on the selected scope and listing adapter. OpenCode
listing uses SQLite aggregates; Codex, Pi, and legacy Vibe `list_sessions_scoped`
build summaries with whole-file reads/parses, and a broad search can pay that
cost before scanning messages. A session-scoped search still resolves through
the adapter's session listing. There is no index build step at all: the
per-harness parquet intermediate is rebuilt whole by the clock check only when
the source has moved since the last write.

Search never silently drops a session. `unreadable` sessions are named in the
`# unreadable:` header line; `unmatched` IDs are reported separately. Nothing needs an explicit
rebuild — the next call retries:

```bash
total-recall --harness <name> search --query '<query>' --sessions <id>
```

MCP `search` takes the same selector shape as the other window tools.

`fast_check` (CLI `fast-check`) is the exact-literal pre-filter: a
time-bounded scan (case-sensitive, no regex) over the store with no indexing
and no extraction. It returns a `# fast-check — literal … | window … | cutoff
… | harness …` header, one `- timestamp | session_id | message_id | excerpt`
bullet per match (the raw literal or its JSON-body-escaped form), and a
`# fast-check — hits … | elapsed_s …` trailer, through the same overflow
contract below. `hours: 0` is unbounded; 1 or more bounds to the last N hours.

## Search

The per-harness columnar intermediates live in the disposable
`.tr_intermediates/` root listed above; summary caches live in `.tr_cache/`.

Search from the CLI:

```bash
total-recall --harness opencode search \
  --query "error handling" --hours 48
```

MCP `search` takes `query`, one optional
`session_id`, `hours_back` (default 48; `0` means that default), optional
`directory`, `all`, and `max_bytes`. It does not take a `sessions` array.
Hits are `- score | session_id | ts | ROLE | fragment` bullets ordered by
token-occurrence score; `[thinking]` marks a match in reasoning. Unreadable
sessions are named in the `# unreadable:` header line.

**Do not `index` or `search` current (live) sessions.** The index goes
stale the moment the session keeps growing and is immediately useless.
`search` reads only the indexed store and fails with
`unindexed session <id> - see fast-check (or index it)` for anything
without a fresh index. Use `fast-check` with simple literal strings instead
(repeat for more strings).

## Response shapes and overflow

MCP transport is JSON-RPC 2.0 over stdio. Every tool returns TEXT (laws 4-5):
the MCP envelope JSON-escapes it via the standard crate — there is no
record-array envelope. Each tool picks its own format: bullet lists for
`list_sessions`/`search`, delimited `--- #N [ROLE] ts ---` blocks for
`extract_messages`/`extract_user_messages`, `--- #N type=… ts=… ---` blocks
for `extract_by_type`, named `###` sections for the summary tools.

| Control | Contract |
|---|---|
| `max_bytes` | Default 16384 bytes for report tools and 8 MiB for extraction; accepted from 1 through the hard ceiling of 8 MiB (8,388,608 bytes). Extraction also accepts 0 for its default; larger values are rejected. |
| `max_record_bytes` | Per-record clamp for extraction; `0` disables clamping and preserves exact inputs/results. Positive values accept 1..=8388608 bytes. A clamped record always appends its `sid://<session>?record=<key>` pointer (law 3). |
| `offset`/`limit` | Real paging. Every windowed output's header states `records start..end of total` and `next_offset` (or `none — fully covered`); continue with `offset = next_offset`. `list_sessions` takes `offset`/`limit` too. |
| Overflow file | Mode-600 plain-text `.txt` under `$TMPDIR/total-recall/`, carrying the WHOLE output. Pruned by later capped calls after 24 hours. Publication is fail-closed (#148): a write failure is an error, never a marker. |

When text would exceed `max_bytes`, the response is the text cut at a line
boundary followed by the `--- [EOF-TRUNCATED] ---` marker: exactly `tool`,
`returned_bytes`, `total_bytes`, `total_lines`, `full_report: file://<path>`,
`next_offset` (the first full-report line NOT returned), and `note`. There is
no histogram block in the marker — the line histogram is a separate
`line_histogram` call. Continue with `line_histogram`
`mode=extract start=next_offset`.

### Never shrink output with `head`, `tail`, or a filter

Never pipe a response through `head`, `tail`, or a filter such as `grep`/`jq`
to shrink it. Those can silently discard the `--- [EOF-TRUNCATED] ---` marker
and hide overflow, so content beyond the first page is lost. Bound the
response with `max_bytes`, page with `offset`/`next_offset`, and use the
overflow file for the complete stream: `rg`/`line_histogram` operate on the
file, not on a truncated pipe. CLI output is unbounded by default; when
`--max-bytes` is set, notices go to stderr so stdout stays a data stream.

Session rows and profile metadata expose the session-level
`model: {id, providerID, variant}` when recorded. Assistant message/entry
records expose `model` only when their own harness record carries identity;
missing members are `null`, and session state is never used as a backfill.
For a compact history of model switches, use `extract_by_type` with
`types: ["model_change"]`; records carry `model` and optional `previous` from
explicit OpenCode, Pi, or Codex harness events.

Public message and entry records omit the internal `tool_calls_summary` field.
Non-empty assistant call summaries move to public `tool_calls`; tool entries also
carry `tool_call_name` and `tool_call_input`.
Current OpenCode v2 tool results preserve `state.content[]` text items verbatim
and file items as compact JSON, joined in source order with newlines; legacy
`state.output` remains the fallback. OpenCode `tool_call_input` is native
`state.input` when available, not a truncated summary.

Recipes:

```bash
# Grep the complete overflow stream (plain text):
rg 'pattern' "$TMPDIR"/total-recall/list_sessions_*.txt

# Continue an overflowing response from its marker:
#   read next_offset, then: line_histogram({"file_path": full_report, "mode": "extract", "start": next_offset})

# Profile a file through MCP:
line_histogram({"file_path": "file.jsonl"})
```

For a local sweep, run `total-recall line-histogram <path>`; no harness is
required. Add `--mode extract --line N` or `--mode extract --start N --end M`
to print selected lines.

## Opt-in summary-LLM contract

The default build has no LLM vendor. Build with `--features groq`,
`--features mistral`, `--features ollama`, or a combination to enable
summary-LLM tools. MCP hides
`summarise_from`, `prior_period_summary`, and `chat` from
`tools/list` until the compiled-in default provider's key is valid:
`GROQ_API_KEY` for a Groq-first build, `MISTRAL_API_KEY` for a
Mistral-only build, `OLLAMA_API_KEY` for an Ollama-only build. A
vendor-free build exposes none of them. The lossless tool inventory is
unchanged.

The CLI keeps `chat`, `summarise-from`, and
`prior-period-summary` available, but guards them before any request: an
unknown provider, a provider missing from the build, or a missing/empty key
produces a setup error. Put keys in the process environment, the MCP
registration's environment block, or a `.env` at or above the working directory.
No key and no configured provider means no outbound request.

On the CLI, `--provider groq|mistral|ollama` selects the vendor for all three
commands. `chat` accepts the same MCP `provider` parameter;
`summarise_from` and `prior_period_summary` use the compiled-in default provider.
Only call these lossy tools when the user wants a summary or orientation and the
selected session text may be sent to that provider. See `SECURITY.md` for the
redaction and privacy limits.

Key check:

```bash
total-recall chat "hello"
# Or select a compiled vendor explicitly:
total-recall --provider mistral chat "hello"
```

Or call MCP `chat` with `{"message":"hello"}` (optionally
`"provider":"mistral"`). This command is harness-free. `skill`, `help`,
`line_histogram`, and all lossless log-mining tools need no API key.

## Defaults Law
Every rule here is a DEFAULT. The user may override any rule, but an override
is scoped to the ticket it was given on — when that ticket ends, the defaults
reset. Additional or follow-on work does NOT inherit an override. When the
user's words suggest an override was meant to cover a batch of work and it is
ambiguous, ASK (Q&A) before acting; otherwise revert to the defaults.
