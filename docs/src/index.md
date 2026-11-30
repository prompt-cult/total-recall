# total-recall

Total recall for your agents. Rollouts passed by reference. Session history
mined as long-term memory on every harness you run.

Fast log mining of agent session rollouts, as an MCP server or a CLI. Reads
the session store a coding agent already writes on your machine and turns it
into a queryable long-term memory.

Two surfaces, one binary. `total-recall mcp` is an MCP JSON-RPC 2.0 stdio
server. `total-recall <subcommand>` is a CLI over the same adapters. MCP
`help`, `skill`, and `line_histogram` return text; record-shaped tools return
a bare compact JSON array with a `type=meta` first record.

## Why

The NOOA paper ([arXiv:2607.20709](https://arxiv.org/abs/2607.20709))
advocates pass-by-reference over historic rollouts. The model sees a bounded
preview of each past event; large events are linked to rather than copied into
the prompt. Every coding agent already writes the full rollout to disk, and
those harness-specific files are the long-term memory.

Log mining needs no LLM. Every profile, extract, index, and search tool works
in a vendor-free build with no API key. Compaction summaries are opt-in
through [Inception Mercury 3](https://www.inceptionlabs.ai).

## Supported harnesses

| Harness | Store | Format |
|---|---|---|
| `vibe` | `~/.vibe/logs/session/` | JSONL / content-addressed JSON chunks |
| `opencode` | `~/.local/share/opencode/opencode.db` | SQLite |
| `codex` | `~/.codex/sessions/` | date-hierarchical JSONL |
| `pi` | `~/.pi/agent/sessions/` | project-slug JSONL |

`mistral-vibe` is an alias for `vibe`.

Session stores are opened read-only. Disposable indexes and caches live in
shadow roots beside them:

| Harness | Shadow root |
|---|---|
| `opencode` | `~/.local/share/opencode/.tantivy/` |
| `vibe` | `~/.vibe/logs/.tantivy/` |
| `codex` | `~/.codex/.tantivy/` |
| `pi` | `~/.pi/agent/.tantivy/` |

See [Tools](tools.md#indexing-and-full-text-search).

## What the tools do

| Tool | What it returns |
|---|---|
| `harness` | The harness this server is bound to, as a meta record. |
| `help` | Help and version details: the built release version followed by the generated CLI help page. |
| `skill` | This release's `SKILL.md`, as capped text. |
| `list_sessions` | A window listing: meta plus `type=row` records most-recent-first. |
| `profile_session` | One rollout: size, counts, index flag, and `type=event` records. |
| `extract_messages` | MCP-only normalized messages: meta plus `type=message` records. |
| `extract_user_messages` | The same record-array shape over verbatim user messages. |
| `extract_by_type` | Meta plus `type=entry` records for `user\|assistant\|tool\|thinking\|todo\|compaction\|questions\|all`. The CLI emits raw `type,timestamp,json` lines instead. |
| `index_sessions` | Builds or refreshes per-session tantivy indexes. |
| `do_android_dream_of_electric_sheep` | Full-text search across indexes, merged by score. |
| `summary_cache` | Summary-cache blocks plus the unsummarised tail. |
| `summarise_from` | An LLM-backed structured summary from an explicit unsummarised id. |
| `chat_with_mercury` | An LLM-backed Mercury 3 chat completion and key check. |
| `cache_delete_latest` | Rolls the summary cache back one block. |
| `he_said_she_said_they_did` | A full reading report: user text, assistant text, actions, and compaction boundaries. |
| `prior_period_summary` | An LLM-backed orientation summary of a prior period. |
| `line_histogram` | Text-path line-size histogram or bounded line extraction. |

Full parameters and CLI equivalents: [Tools](tools.md).

## Reading a store is read-only

total-recall never writes inside a session store. It creates disposable
indexes and caches in the shadow root, temporary index-staging files beside
the shadow root, and overflow files under `$TMPDIR/total-recall/`.

## Error contract

A payload that cannot be resolved or read is an error, never an empty session.
The MCP tool returns an error result; the CLI names the path and exits 2. A
genuinely empty payload still reads as an empty session. A malformed JSONL line
is skipped with a `WARN` carrying its line number.

`list_sessions` is the exception: a session whose payload cannot be read is
still listed with whatever counts could be read and a `read_error` field.
`index_sessions` propagates read errors rather than building an empty index.

## Where to go next

- [Installation](installation.md) — release binary or build from source.
- [MCP setup](mcp-setup.md) — register the server with any supported harness.
- [Configuration](configuration.md) — roots, sandbox, keys, and vendor features.
- [Troubleshooting](troubleshooting.md) — common failure modes.
- [Operations](operations/opencode-store-vacuum.md) — OpenCode store vacuum.
