# Troubleshooting

## The MCP server refuses to start, exit 2

The harness is unset or unknown. Set `HARNESS` in the server environment or run
`total-recall mcp --harness <name>`. Valid values are `vibe`, `opencode`,
`codex`, `pi`, and the alias `mistral-vibe`. The `--harness` flag wins over
`HARNESS`.

## "No sessions found"

Check the selected harness and its
[storage root](configuration.md#storage-roots). Confirm that the harness has
written sessions there. A partial session ID that matches nothing is an error,
not a reason to select another session.

For MCP, call `harness` to confirm the server binding. Remember that listing
defaults to a time window; use `all: true` or a larger `hours_back` when older
sessions are expected.

## A root override does not work

Root precedence is built-in default, then the harness environment variable,
then global `--root PATH`. Empty or whitespace-only environment overrides count
as unset. Non-empty paths are used as-is, with no fallback to `$HOME`.

Check the exact variable name and path. For OpenCode, the root may be the
database file or a directory containing `opencode.db`. Use `--root` when an
explicit path must win over the environment.

## The CLI exits 2 with a path in the message

A session payload could not be resolved or read. Check permissions and the
session ID. Unreadable payloads are errors, never empty sessions. Malformed
JSONL lines are skipped with a warning that names the line number.

`list_sessions` is the exception: an unreadable session remains listed with a
`read_error` field and whatever counts could be read. Indexing propagates read
errors rather than creating a misleading empty index.

## 401 or a missing-key error from an LLM tool

`chat_with_mercury`, `summarise_from`, and `prior_period_summary` need
`INCEPTION_API_KEY` on MCP. CLI summarisation can instead use
`--provider mistral` with `MISTRAL_API_KEY`.

Put the key in the MCP registration environment or export it in the shell that
starts the server. A `.env` in the working directory or an ancestor also works
for provider-enabled builds, but the client controls that directory. Local
log-mining tools do not need a key.

## "LLM provider is not compiled into this build"

Use a provider-enabled release binary or rebuild from source with that provider.
The local log-mining tools remain usable without it.

## "unknown LLM provider"

The known CLI providers are `mercury` and `mistral`. `--provider` applies to
`summarise-from` and `prior-period-summary`.
MCP and `chat` always use Mercury 3.

## `skill` cannot find `SKILL.md`

Install the release's `SKILL.md` at
`~/.config/opencode/skills/total-recall/SKILL.md`, or set
`TOTAL_RECALL_SKILL_PATH` to its absolute path. See
[Installation](installation.md).

## Search reports "not indexed" or "corrupt"

Run `total-recall --harness <name> index` or MCP `index_sessions`, then search
again. File-backed indexes refresh automatically when their source changes.
OpenCode indexes are not freshness-checked; rerun `index` after sessions change.

A corrupt index is reported in the search metadata. Delete the affected
disposable [shadow root](configuration.md#generated-files) and rebuild if the
error persists.

## Extraction is truncated

MCP extraction returns a bounded JSON array. On overflow, an EOF marker names a
JSONL file containing the complete selected stream. Advance `offset` by the
returned data-record count or the marker's `records_returned`; metadata has no
`next_offset`.

For exact tool inputs and results, set `max_record_bytes: 0`. Byte-budget
overflow alone does not clamp records. CLI extraction is unbounded unless
`--limit` or `--max-bytes` is set; notices go to stderr.

## "even one record exceeds max_bytes"

The first selected record is larger than the explicit CLI byte budget. Raise
`--max-bytes` or set a positive `--max-record-bytes` clamp. MCP record tools use
an overflow file instead of failing this way.

## `he_said_she_said_they_did` has little assistant text

The `she_said` section contains assistant text only. Thinking is available via
`extract_by_type` with `types: ["thinking"]`; tool results are not assistant
text. Tool calls appear in `they_did` without their results.

## Todo, question, or thinking entries are missing

An empty result can mean the harness did not record that data. Todo history is
currently OpenCode-only. Question entries appear only for sessions with recorded
question/answer interactions. Codex reasoning is encrypted at rest and cannot
be extracted or indexed.

## A scoped listing omits rows

MCP selects at most 200 rows before byte capping; CLI `list --hours N` applies
the same row cap. Narrow `hours_back` or `directory`, raise `max_bytes`, or use
the CLI's unbounded `list --hours 0` when a full stream is intended.

## "unrecognised field" or "out of range"

Use the exact field names from MCP `tools/list`: the window field is
`hours_back`, not `hour_back`. Extraction accepts `limit` from 0 to 1000 and
`max_bytes` from 0 to 8 MiB, where 0 selects the default. Report tools require
`max_bytes` from 1 to 8 MiB and default to 16384. Line selectors are 1-based.
