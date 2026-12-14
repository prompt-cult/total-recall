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

## An LLM tool is hidden or refuses a missing key

`chat_with_summary_llm`, `summarise_from`, and `prior_period_summary` are
opt-in and lossy. The default build has no LLM vendor. Build with
`--features mercury`, `--features mistral`, or both, then configure the
compiled-in default provider's key: `INCEPTION_API_KEY` for a Mercury-first
build, `MISTRAL_API_KEY` for a Mistral-only build.

Without that key, MCP omits all three tools from `tools/list`. Direct CLI calls
fail before any request. Put the key in the MCP registration environment or
export it in the shell that starts the server. A `.env` in the working directory
or an ancestor also works for provider-enabled builds, but the client controls
that directory. The lossless log-mining tools need no key.

CLI `--provider mercury|mistral` selects a vendor for all three commands.
MCP `chat_with_summary_llm` has a `provider` field; `summarise_from` and
`prior_period_summary` use the compiled-in default. An unknown provider or one
not compiled into the build is a setup error, not a missing-key error.

## "LLM provider is not compiled into this build"

Use a provider-enabled release binary or rebuild from source with that provider.
The local log-mining tools remain usable without it.

## "unknown LLM provider"

The known CLI providers are `mercury` and `mistral`. `--provider` applies to
`chat-with-summary-llm`, `summarise-from`, and `prior-period-summary`. The
provider must also be compiled into the build. MCP `chat_with_summary_llm`
accepts its own `provider` field; the other two MCP summary tools use the
compiled-in default.

## `skill` cannot find `SKILL.md`

Install the release's `SKILL.md` at
`~/.config/opencode/skills/total-recall/SKILL.md`, or set
`TOTAL_RECALL_SKILL_PATH` to its absolute path. See
[Installation](installation.md).

## Search reports a session in "unreadable"

Search reads every selected session through the columnar read pipeline. A
session whose store cannot be read, or whose intermediate cannot be rebuilt,
is named in the `unreadable` list of the search metadata — never silently
skipped. The next search retries it: the clock check rebuilds the
intermediate whole whenever the source has moved, so there is no separate
rebuild command. If a session stays unreadable, inspect the store itself and
the named [intermediate root](configuration.md#generated-files).

## Extraction is truncated

MCP extraction returns bounded TEXT. On overflow, the EOF marker names a
plain-text file (its `file://` pointer) containing the complete stream, and
states `next_offset` — the first full-report line not returned. Continue with
`offset = next_offset` or `line_histogram mode=extract start=next_offset`.

Never pipe the response through `head`, `tail`, or a filter to shrink it: that
can discard the `--- [EOF-TRUNCATED] ---` marker and hide overflow. Read the
named file instead. Report tools default to `max_bytes: 16384` with an
8 MiB ceiling; `max_record_bytes: 0` keeps records exact, and a positive clamp
clips with a `sid://` pointer to the full record. Byte-budget overflow
alone does not clamp records. CLI extraction is unbounded unless `--limit` or
`--max-bytes` is set; notices go to stderr.

## "even one record exceeds max_bytes"

The first selected record is larger than the explicit CLI byte budget. Raise
`--max-bytes` or set a positive `--max-record-bytes` clamp. MCP record tools
use an overflow file instead of failing this way.

## `he_said_she_said_they_did` has little assistant text

The `she_said` section contains assistant text only. Thinking is available via
`extract_by_type` with `types: ["thinking"]`; tool results are not assistant
text. Tool calls appear in `they_did` without their results.

## Todo, question, or thinking entries are missing

An empty result can mean the harness did not record that data. Todo history
requires recorded todo updates; question entries require recorded
question/answer interactions. Codex reasoning is encrypted at rest and cannot
be extracted or indexed.

## A scoped listing omits rows

MCP selects at most 200 rows before byte capping; CLI `list --hours N` applies
the same row cap. Narrow `hours_back` or `directory`, raise `max_bytes`, or use
the CLI's unbounded `list --hours 0` when a full stream is intended.

## "unrecognised field" or "out of range"

Use the exact field names from MCP `tools/list`: the window field is
`hours_back`, not `hour_back`. Extraction accepts `limit` from 0 to 1000 and
`max_bytes` from 0 to 8 MiB, where 0 selects the 8 MiB default. Report tools
require `max_bytes` from 1 to 8 MiB and default to 16384. Extraction's
`max_record_bytes` accepts 0 (no clamp) or 1..=8388608. Line selectors are
1-based.
