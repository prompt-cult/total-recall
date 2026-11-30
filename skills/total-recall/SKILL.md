---
name: total-recall
description: Total-recall MCP tool and CLI for mining agent session rollouts across OpenCode, Vibe/Mistral Vibe, Codex, and Pi. Use it to list, profile, extract, index, and search session history, inspect summary caches, and optionally call Mercury 3 for compaction summaries.
---

# Total Recall

`total-recall` is an MCP server and CLI for mining agent session rollouts.
Run it as an MCP server with `total-recall mcp --harness <name>`, or use the
CLI directly. The CLI requires `--harness <name>` for store-backed commands;
the MCP server uses `--harness` first, then the `HARNESS` environment variable.

Harnesses:

- `opencode` — SQLite at `~/.local/share/opencode/opencode.db`
- `vibe` — JSONL/content-addressed store at `~/.vibe/logs/session/`
- `mistral-vibe` — alias for `vibe`
- `codex` — date-hierarchical rollouts at `~/.codex/sessions/`
- `pi` — project-slug JSONL store at `~/.pi/agent/sessions/`

Each harness can be installed independently through a versioned binary or a
symlink. OpenCode and Vibe may track `latest`; other harnesses may track a
`0.21` patch-release symlink. The CLI on `PATH` can remain the latest release
for ad-hoc use.

## The actions

MCP publishes bare tool names. A client may display them with a
`total-recall_` prefix derived from the server registration key.

| MCP tool | CLI | What it does |
|---|---|---|
| `harness` | — | Report the harness this MCP server is bound to. |
| `help` | `--help` / `help` | Return help and version details: the built release version first, then the generated CLI help page. |
| `skill` | `skill` | Return this file through the capped-text path. |
| `list_sessions` | `list` | List rollout summaries; MCP returns a meta record followed by `type=row` records. |
| `profile_session` | `profile` | Profile one rollout; MCP returns meta plus `type=event` records. The profile cache is on by default. |
| `extract_messages` | — | MCP-only normalized message extraction; returns meta plus `type=message` records. There is no CLI `extract` command. |
| `extract_user_messages` | `user-messages` | Extract verbatim user messages; injected records are skipped by default. |
| `extract_by_type` | `extract-by-type` | Select `user\|assistant\|tool\|thinking\|todo\|compaction\|questions\|all`. MCP returns meta plus `type=entry` records; the CLI emits raw `type,timestamp,json` lines. |
| `index_sessions` | `index` | Build or refresh per-session tantivy shadow indexes. |
| `do_android_dream_of_electric_sheep` | `do-android-dream-of-electric-sheep` | Ranked full-text search over indexed content and thinking. |
| `summary_cache` | `summary-cache` | Inspect summary-cache blocks and the unsummarised tail without calling an LLM. |
| `summarise_from` | `summarise-from` | Summarise from the first unsummarised 1-based message id. LLM-backed. |
| `chat_with_mercury` | `chat` | One-call Mercury 3 key check and chat completion. LLM-backed. |
| `cache_delete_latest` | `cache-delete-latest` | Roll the summary cache back one block. |
| `he_said_she_said_they_did` | `he-said-she-said-they-did` | Full per-session reading report: user text, assistant text, actions, and compaction boundaries. |
| `prior_period_summary` | `prior-period-summary` | Orientation summary of a prior period. LLM-backed. CLI aliases `recall` and `compact` remain available. |
| `line_histogram` | — | MCP-only file profiler: line-size distribution or a bounded line range. There is no CLI `line-histogram` command. |

## Choosing the pass

- For a verbatim question, use `extract_by_type` — the exact record, not a
  ranked search. Use `do_android_dream_of_electric_sheep` to find where
  something was said, then extract it.
- Reading and indexing tools do not call an LLM. Use `summarise_from` or
  `prior_period_summary` only when the user asks for a summary or orientation.

## Indexing and search

Indexes live in a disposable shadow root beside the session store:

| Harness | Shadow root |
|---|---|
| `opencode` | `~/.local/share/opencode/.tantivy/` |
| `vibe` | `~/.vibe/logs/.tantivy/` |
| `codex` | `~/.codex/.tantivy/` |
| `pi` | `~/.pi/agent/.tantivy/` |

Build or refresh indexes from the CLI:

```bash
total-recall --harness opencode index --hours 48
```

MCP `index_sessions` selects one `session_id` (partial match). With no
`session_id`, it uses `hours_back` (default 24; `0` means that default),
optional `directory`, or `all: true` for the whole store.

Search from the CLI:

```bash
total-recall --harness opencode do-android-dream-of-electric-sheep \
  --query "tantivy index" --hours 48
```

MCP `do_android_dream_of_electric_sheep` takes `query`, one optional
`session_id`, `hours_back` (default 48; `0` means that default), optional
`directory`, `all`, and `max_bytes`. It does not take a `sessions` array.
Hits are `type=hit` records ordered by relevance; `thinking: true` marks a
match in reasoning. Missing indexes are reported in the meta record.

## Response shapes and overflow

MCP transport is JSON-RPC 2.0 over stdio. `help`, `skill`, and
`line_histogram` return text. Record-shaped tools return a bare compact JSON
array: element 0 is `{"type":"meta","tool":"…",…}`, followed by data records.

When a record array would exceed `max_bytes`, the never-torn fitting prefix is
followed by an `--- [EOF-TRUNCATED] ---` marker. The marker names a mode-600
pure-JSONL overflow file under `$TMPDIR/total-recall/`, pruned after 24 hours.
The file contains every selected record, one compact object per line, meta
first. Advance `offset` by the marker's `records_returned` (or by the number
of returned data records).

`max_record_bytes: 0` disables per-record clamping and preserves exact tool
inputs/results; otherwise it accepts `1..=8388608` bytes. `extract_messages`
clamps `content`/`thinking`; `extract_by_type` emits valid JSON, using an
`_truncated: true` object preview when the cap can hold the marker and a smaller
valid preview otherwise. Byte-cap overflow alone does not clamp records: the
JSONL file carries every selected record after any explicit per-record clamp.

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

## The key-check recipe

```bash
total-recall --harness opencode chat "hello"
```

Or call MCP `chat_with_mercury` with `{"message":"hello"}`.
`chat_with_mercury`, `summarise_from`, and `prior_period_summary` are
LLM-backed. `skill`, `help`, `line_histogram`, and all log-mining tools need
no API key.
