# Tools

`total-recall` exposes one binary through two surfaces. The CLI is for scripts
and direct store reads. The MCP server uses JSON-RPC 2.0 over stdio and is
bound to one harness.

## Output contract

MCP `help`, `skill`, and `line_histogram` return text. Record-shaped MCP tools
return a bare compact JSON array whose first element is a `type=meta` record.
On overflow, the never-torn array prefix is followed by an
`--- [EOF-TRUNCATED] ---` marker naming a mode-600 pure-JSONL file containing
every selected record.

CLI output is command-specific:

| Command | Default | Opt-in presentation |
|---|---|---|
| `list` | human-readable text | `--markdown` table, `--json` object |
| `profile` | human-readable text | `--json` |
| `user-messages` | JSON array | `--markdown` numbered list, `--json` |
| `extract-by-type` | raw `type,timestamp,json` lines | presentation flags are ignored |
| `he-said-she-said-they-did` | capped JSON record array with EOF marker on overflow | `--max-bytes` |

There is no CLI `extract` or `line-histogram` command. MCP exposes
`extract_messages` and `line_histogram` instead.

## MCP tools

MCP publishes bare names; a client may add a `total-recall_` display prefix.

| Tool | Parameters | CLI equivalent |
|---|---|---|
| `harness` | none | — |
| `help` | none | `--help` / `help` |
| `skill` | `max_bytes` (default 16384) | `skill --max-bytes N` |
| `list_sessions` | `hours_back`, `directory`, `all`, `max_bytes` | `list --hours N [--json]` |
| `profile_session` | `session_id`, `cache` | `profile [--no-cache]` |
| `extract_messages` | `session_id`, `full`, `limit`, `offset`, `max_bytes`, `max_record_bytes` | — |
| `extract_user_messages` | `session_id`, `limit`, `offset`, `max_bytes`, `max_record_bytes` | `user-messages` |
| `extract_by_type` | `session_id`, `full`, `types`, `include_injected`, `limit`, `offset`, `max_bytes`, `max_record_bytes` | `extract-by-type --type KIND` |
| `index_sessions` | `session_id`, `hours_back`, `directory`, `all` | `index [--sessions ID] [--hours N]` |
| `do_android_dream_of_electric_sheep` | `query`, `session_id`, `hours_back`, `directory`, `all`, `max_bytes` | `do-android-dream-of-electric-sheep --query QUERY` |
| `summary_cache` | `session_id` | `summary-cache` |
| `summarise_from` | `session_id`, `from_id` | `summarise-from --from-id N` |
| `chat_with_mercury` | `message`, `max_tokens`, `system` | `chat MESSAGE` |
| `cache_delete_latest` | `session_id` | `cache-delete-latest` |
| `he_said_she_said_they_did` | `session_id`, `max_bytes` | `he-said-she-said-they-did` |
| `prior_period_summary` | `session_id`, `hours_back`, `max_bytes` | `prior-period-summary` (`recall`, `compact`) |
| `line_histogram` | `file_path`, `mode`, `line`, `start`, `end` | — |

`chat_with_mercury`, `summarise_from`, and `prior_period_summary` are
LLM-backed. The other tools need no API key.

## Bounded output

Extraction defaults to `limit: 100` (maximum 1000) and `max_bytes: 8 MiB`.
`offset` is 0-based; omit it for the most recent page. MCP extraction metadata
contains `total_records`, `offset`, `limit`, `max_bytes`, and
`clamped_record_indices`. It does not contain `next_offset`. Advance by the
number of returned data records or the EOF marker's `records_returned`.

`max_record_bytes: 0` disables per-record clamping; otherwise it accepts
`1..=8388608` bytes. CLI extraction is unbounded unless `--limit` or
`--max-bytes` is supplied. With an explicit byte budget, the CLI reports when
even one record cannot fit.

Report tools default to `max_bytes: 16384` and accept `1..=8388608`.
`list_sessions` selects at most 200 rows before byte capping and reports
`window_count`, `records_returned`, and `records_total`; there is no
`held_back` field.

## Indexing and full-text search

`index_sessions` takes one partial `session_id`. Without one, it uses
`hours_back` (default 24; `0` means the default), optional `directory`, or
`all: true`. Search uses the same selection shape plus required `query`; its
default window is 48 hours. Neither MCP tool takes a `sessions` array.

| Harness | Shadow root |
|---|---|
| `opencode` | `~/.local/share/opencode/.tantivy/` |
| `vibe` | `~/.vibe/logs/.tantivy/` |
| `codex` | `~/.codex/.tantivy/` |
| `pi` | `~/.pi/agent/.tantivy/` |

Indexes and profile/summary caches are disposable and never committed.

## Flood control

Record arrays overflow to pure JSONL; text tools overflow to a text file. Both
files are private, live under `$TMPDIR/total-recall/`, and are pruned after 24
hours. Use MCP `line_histogram` to inspect a file by path; it is not a CLI
subcommand.
