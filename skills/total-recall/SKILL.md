---
name: total-recall
description: Total-recall MCP tool and CLI for mining agent session rollouts across OpenCode, Vibe/Mistral Vibe, Codex, and Pi. Use it for lossless in-the-now reading and retrospective Tantivy retrieval, or explicitly opt into lossy summary-LLM context booting.
---

# Total Recall

`total-recall` is an MCP server and CLI for mining agent session rollouts.
Run it as an MCP server with `total-recall mcp --harness <name>`, or use the
CLI directly. The CLI requires `--harness <name>` for store-backed commands;
the MCP server uses `--harness` first, then the `HARNESS` environment variable.

## Harnesses and storage roots

One binary and one tool surface serve every harness. `mistral-vibe` is an alias
for `vibe`.

| Harness | Built-in store | Environment override | Shadow root |
|---------|----------------|----------------------|-------------|
| `opencode` | `~/.local/share/opencode/opencode.db` (a directory also works) | `TOTAL_RECALL_OPENCODE_ROOT` | `~/.local/share/opencode/.tantivy/` |
| `vibe` | `~/.vibe/logs/session/` | `TOTAL_RECALL_VIBE_ROOT`, then `TOTAL_RECALL_MISTRAL_VIBE_ROOT` | `~/.vibe/logs/.tantivy/` |
| `codex` | `~/.codex/sessions/` | `TOTAL_RECALL_CODEX_ROOT` | `~/.codex/.tantivy/` |
| `pi` | `~/.pi/agent/sessions/` | `TOTAL_RECALL_PI_ROOT` | `~/.pi/agent/.tantivy/` |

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
| `list_sessions` | `list` | List rollout summaries with session-level model when recorded; MCP returns meta followed by `type=row` records. |
| `profile_session` | `profile` | Profile one rollout with session-level model; MCP returns meta plus `type=event` records. The profile cache is on by default. |
| `extract_messages` | — | MCP-only normalized message extraction; returns meta plus `type=message` records. There is no CLI `extract` command. |
| `extract_user_messages` | `user-messages` | Extract verbatim user messages; injected records are skipped by default. |
| `extract_by_type` | `extract-by-type` | Select `user\|assistant\|tool\|thinking\|todo\|compaction\|questions\|model_change\|all`. MCP returns meta plus `type=entry` records; the CLI emits raw `type,timestamp,json` lines. |
| `index_sessions` | `index` | Build per-session tantivy shadow indexes. This is an explicit write to the disposable shadow root. |
| `rebuild_tantivy_index` | `rebuild-tantivy-index` | Explicitly replace per-session tantivy indexes after missing, stale, or corrupt states. |
| `tantivy_ranked_search` | `tantivy-ranked-search` | Lossless retrospective retrieval: read-only Tantivy search over existing fresh indexes, then extract the source record. |
| `summary_cache` | `summary-cache` | Inspect summary-cache blocks and the unsummarised tail without calling an LLM. |
| `summarise_from` | `summarise-from` | Lossy context booting: summarise from the first unsummarised 1-based message id. Opt-in LLM tool. |
| `chat_with_summary_llm` | `chat-with-summary-llm` | Lossy context booting: one-call summary-LLM key check and chat completion. Opt-in LLM tool. |
| `cache_delete_latest` | `cache-delete-latest` | Roll the summary cache back one block. |
| `he_said_she_said_they_did` | `he-said-she-said-they-did` | Lossless in-the-now report: user text, assistant text, actions, and compaction boundaries. |
| `prior_period_summary` | `prior-period-summary` | Lossy context booting: orientation summary of a prior period. Opt-in LLM tool. |
| `line_histogram` | — | MCP-only file profiler: line-size distribution or a bounded line range. There is no CLI `line-histogram` command. |

## Three read modes

Choose by fidelity, not convenience:

| Mode | Use | Fidelity |
|---|---|---|
| **In the now** | `he_said_she_said_they_did` for the full current-conversation report; `extract_messages` or `extract_by_type` for verbatim source records. | **Lossless.** User text, assistant text, actions, and compaction boundaries. No LLM. |
| **Retrospective** | `tantivy_ranked_search` to locate where something was said, then extraction to read the source. | **Lossless.** Tantivy ranking selects records; it does not summarise them. No LLM. |
| **Context booting** | `summarise_from`, `prior_period_summary`, or `chat_with_summary_llm` when the user asks for orientation. | **Lossy.** LLM summaries compress history and can omit detail. Never substitute them for exact wording or evidence. |

Start with the two lossless modes. Summary-LLM tools are opt-in: the default
build has no LLM vendor, and MCP hides all three lossy tools until the
compiled-in provider's key is configured. `summary_cache` and
`cache_delete_latest` are local cache operations, not LLM calls.

The CLI equivalents are `he-said-she-said-they-did`,
`tantivy-ranked-search`, `summarise-from`, `prior-period-summary`, and
`chat-with-summary-llm`.

### Per-call cost and which mode to choose

| Path | Actual per-call work | Use it when |
|---|---|---|
| `he_said_she_said_they_did` | Resolves the session, rereads and parses the **whole session**, computes compaction markers, and reads the summary ledger/status. The response cap limits output, not this source work. | You need the full ordered account of one known session: participant text, actions, and compaction boundaries. |
| `tantivy_ranked_search` | Lists the selected scope, checks index metadata against the current source stamp, opens each **fresh** index, and retrieves at most 10 hits per session with a 200-character matched fragment. No payload parse for a fresh indexed session and no index writes. | You need targeted retrieval across indexed history, then source extraction for exact evidence. |

`he_said_she_said_they_did` has **no report-cache fast path**. It calls
`read_session_mmap` on every invocation: legacy Vibe/Codex/Pi mmap and fully
parse JSONL; OpenCode queries indexed SQLite message/part rows and parses and
normalises the JSON; unified Vibe reads and parses/replays all chunk files (or
journal segments). It never consults the separate `profile_session` cache, and
existing summary-cache blocks do not satisfy or shorten the source read. Its
meta record does include cache-block ranges and the watermark, but those are
context, not cached report content. Prefer extraction for an exact record or a
bounded slice rather than building the full report.

Tantivy's cost depends on the selected scope and listing adapter. OpenCode
listing uses SQLite aggregates; Codex, Pi, and legacy Vibe `list_sessions_scoped`
build summaries with whole-file reads/parses, and a broad search can pay that
cost before checking any index. A session-scoped search still resolves through
the adapter's session listing. The expensive full read and index build happen
only at explicit `index_sessions` / `rebuild_tantivy_index` time, not during
search.

Search never repairs its inputs. `not_indexed`, `stale`, and `corrupt` sessions
are reported and skipped; `unmatched` IDs are reported separately. Rebuild
explicitly, then search again:

```bash
total-recall --harness <name> rebuild-tantivy-index --sessions <id>
total-recall --harness <name> tantivy-ranked-search --query '<query>' --sessions <id>
```

MCP uses `rebuild_tantivy_index` with `session_id` (or its normal window/all
scope) before calling `tantivy_ranked_search`. `index` and
`rebuild-tantivy-index` are the write operations; `tantivy-ranked-search` is
read-only.

## Indexing and search

Indexes live in the disposable shadow root listed above. Build or refresh
indexes from the CLI:

```bash
total-recall --harness opencode index --hours 48
```

MCP `index_sessions` selects one `session_id` (partial match). With no
`session_id`, it uses `hours_back` (default 24; `0` means that default),
optional `directory`, or `all: true` for the whole store.

Search from the CLI:

```bash
total-recall --harness opencode tantivy-ranked-search \
  --query "tantivy index" --hours 48
```

MCP `tantivy_ranked_search` takes `query`, one optional
`session_id`, `hours_back` (default 48; `0` means that default), optional
`directory`, `all`, and `max_bytes`. It does not take a `sessions` array.
Hits are `type=hit` records ordered by relevance; `thinking: true` marks a
match in reasoning. Missing indexes are reported in the meta record.

## Response shapes and overflow

MCP transport is JSON-RPC 2.0 over stdio. `help`, `skill`, and
`line_histogram` return text. Record-shaped tools return a bare compact JSON
array: element 0 is `{"type":"meta","tool":"…",…}`, followed by data records.

| Control | Contract |
|---|---|
| `max_bytes` | Default 16384 bytes for report tools and 8 MiB for extraction; accepted from 1 through the hard ceiling of 8 MiB (8,388,608 bytes). Extraction also accepts 0 for its default; larger values are rejected. |
| `max_record_bytes` | Per-record clamp for extraction; `0` disables clamping and preserves exact inputs/results. Positive values accept 1..=8388608 bytes. |
| `offset` | Page with this, advancing by the marker's `records_returned` or by the number of returned data records. There is no `next_offset` field. |
| Overflow file | Mode-600 JSONL under `$TMPDIR/total-recall/`, containing the complete selected stream with meta first. Pruned by later capped calls after 24 hours. |

When a record array would exceed `max_bytes`, the never-torn fitting prefix is
followed by the `--- [EOF-TRUNCATED] ---` marker naming the complete JSONL file,
one compact object per line with meta first. Byte-budget overflow alone does not
clamp records: the file carries every selected record after any explicit
per-record clamp. A positive clamp truncates `content`/`thinking`;
`extract_by_type` emits valid JSON, using an `_truncated: true` object preview
when the cap can hold the marker and a smaller valid preview otherwise.

### Never shrink output with `head`, `tail`, or a filter

Never pipe a response through `head`, `tail`, or a filter such as `grep`/`jq`
to shrink it. Those can silently discard the `--- [EOF-TRUNCATED] ---` marker
and hide overflow, so records beyond the first page are lost. Bound the
response with `max_bytes`, page with `offset`, and use the overflow file for
the complete stream: `rg`/`jq`/`line_histogram` operate on the file, not on a
truncated pipe. CLI output is unbounded by default; when `--max-bytes` is set,
notices go to stderr so stdout stays a data stream.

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
# Keep the parseable array prefix and remove the EOF marker:
sed 's/--- \[EOF-TRUNCATED\] ---.*$//' response.txt

# Search the complete overflow stream:
rg 'pattern' "$TMPDIR"/total-recall/list_sessions_*.jsonl

# Extract fields:
jq -c 'select(.type=="row") | {session_id, title}' file.jsonl
jq -c 'select(.type=="hit")  | {session_id, score, fragment}' file.jsonl
jq -c 'select(.type=="meta")' file.jsonl

# Profile a file through MCP:
line_histogram({"file_path": "file.jsonl"})
```

For a local sweep, invoke the MCP `line_histogram` tool for each candidate
path; do not run `total-recall line-histogram`, which is not a CLI command.

## Opt-in summary-LLM contract

The default build has no LLM vendor. Build with `--features mercury`,
`--features mistral`, or both to enable summary-LLM tools. MCP hides
`summarise_from`, `prior_period_summary`, and `chat_with_summary_llm` from
`tools/list` until the compiled-in default provider's key is valid:
`INCEPTION_API_KEY` for a Mercury-first build, `MISTRAL_API_KEY` for a
Mistral-only build. A vendor-free build exposes none of them. The lossless
tool inventory is unchanged.

The CLI keeps `chat-with-summary-llm`, `summarise-from`, and
`prior-period-summary` available, but guards them before any request: an
unknown provider, a provider missing from the build, or a missing/empty key
produces a setup error. Put keys in the process environment, the MCP
registration's environment block, or a `.env` at or above the working directory.
No key and no configured provider means no outbound request.

On the CLI, `--provider mercury|mistral` selects the vendor for all three
commands. `chat_with_summary_llm` accepts the same MCP `provider` parameter;
`summarise_from` and `prior_period_summary` use the compiled-in default provider.
Only call these lossy tools when the user wants a summary or orientation and the
selected session text may be sent to that provider. See `SECURITY.md` for the
redaction and privacy limits.

Key check:

```bash
total-recall chat-with-summary-llm "hello"
# Or select a compiled vendor explicitly:
total-recall --provider mistral chat-with-summary-llm "hello"
```

Or call MCP `chat_with_summary_llm` with `{"message":"hello"}` (optionally
`"provider":"mistral"`). This command is harness-free. `skill`, `help`,
`line_histogram`, and all lossless log-mining tools need no API key.
