# Troubleshooting

## The MCP server refuses to start, exit 2

The harness is unset or unknown. Set `HARNESS` in the registration environment
or pass `--harness <name>` to `mcp`. Valid values are
`vibe|opencode|codex|pi|mistral-vibe`; `mistral-vibe` aliases `vibe`.

The server prints the reason to stdout and stderr and exits 2 rather than
binding tools to the wrong store.

## 401 "Incorrect API key" from an LLM-backed tool

`chat_with_mercury`, `summarise_from`, and `prior_period_summary` need
`INCEPTION_API_KEY`. List, profile, extract, index, search, `skill`, `help`,
and `line_histogram` do not.

Put the key in the MCP registration environment block or export it in the
shell that launches the client. A `.env` is searched in the working directory
and its ancestors; a spawned server's working directory is client-controlled,
so the environment block is more reliable.

## "LLM provider `mercury` is not compiled into this build"

Rebuild with `cargo build --release --features mercury`, or keep the
vendor-free build and use the log-mining tools. LLM-backed MCP names stay in
`tools/list`; the call reports the missing feature.

## `unknown LLM provider '<name>'`

Valid CLI providers are `mercury` and `mistral`. Unknown or uncompiled vendors
fail explicitly.

## The sandbox guard refuses to build an adapter

`TOTAL_RECALL_SANDBOX=1` is armed and the harness has no root override. Set the
matching `TOTAL_RECALL_<HARNESS>_ROOT` variable or unset the sandbox. The guard
never falls back to a live store.

## An override resolves to nothing usable

An empty override counts as unset. A non-empty override is used as-is, with no
fallback to `$HOME`. Check the variable and path. A missing root may produce an
empty listing; a read path names the failing payload rather than pretending the
session is empty.

## "No sessions found"

Check the harness, its resolved root, and whether the harness has written
sessions there. A partial `session_id` that matches nothing is an error, not a
reason to guess another session.

## The CLI exits 2 with a path in the message

A payload could not be resolved or read. Permissions and unresolved session
ids are common causes. Malformed JSONL lines are skipped with a `WARN` carrying
the line number. `list_sessions` is the exception: unreadable payloads remain
listed with a `read_error` field.

## `he_said_she_said_they_did` — why SHE SAID looks thin

SHE SAID contains assistant text only. Thinking is available through
`extract_by_type` with `types: ["thinking"]`; tool results are not assistant
text, and tool-call records appear in THEY DID.

## A Vibe session reads as empty or as one or two records

From Vibe 3.1.2, session records live in content-addressed
`chunks/<sha256>.json`; `journal/*.jsonl` is only the recovery tail. The adapter
reads chunks where they exist and falls back to the journal for older stores.

## Search reports "not indexed" or "corrupt"

Run `index_sessions` or `total-recall --harness <h> index`. Missing or stale
file-backed indexes are rebuilt automatically during search; OpenCode's
database-backed sessions require explicit indexing when no index exists.
Status appears in the MCP meta record or CLI header, and a corrupt index is not
fatal.

## A tool name looks wrong in the agent's surface

MCP publishes bare names such as `list_sessions`. A client may display a
`total-recall_` prefix derived from the registration key. Keep the server key
`total-recall` for consistent display, but the protocol names are bare.

## Extraction came back truncated

MCP extraction returns a compact JSON array. On overflow the fitting prefix is
followed by an EOF marker naming a pure-JSONL file with every selected record
after any explicit per-record clamp. Advance `offset` by the returned
data-record count or the marker's `records_returned`. Metadata has no
`next_offset`. See [Tools](tools.md#bounded-output).

For exact OpenCode tool inputs and results, set `max_record_bytes: 0`. Current
OpenCode text/file tool content and native input are preserved without a
per-record clamp; a positive clamp can truncate them. `extract_by_type` emits
valid JSON rather than torn JSON, with an `_truncated: true` object preview when
the cap can hold the marker and a smaller valid preview otherwise. Byte-cap
overflow alone does not remove data from the JSONL report.

CLI extraction is unbounded unless `--limit` or `--max-bytes` is supplied;
`--max-record-bytes` independently clamps each record. Notices go to stderr so
stdout remains a raw stream.

## "even one record ... exceeds max_bytes"

With an explicit CLI byte budget, one record can be larger than the whole
budget. Raise `max_bytes`, or set `max_record_bytes` to a positive clamp. MCP
record tools instead overflow to JSONL. `max_record_bytes: 0` means no clamp.

## The store is huge and `list` is slow

A scoped listing pushes its window, directory filter, and 200-row cap into the
store query. An unscoped CLI `list` is a full aggregate scan. Narrow the window
or use the [store-vacuum runbook](operations/opencode-store-vacuum.md).

## Most of the listing window is not printed

`list_sessions` selects at most 200 rows before byte capping. The meta record
reports `window_count`, `records_returned`, and `records_total`; there is no
`held_back` field. Raise `max_bytes` or narrow `hours_back` / `directory`.

## "unrecognised field `hour_back'"

Unknown fields are rejected by name and the accepted fields are listed. Use
`hours_back`, not `hour_back`.

## "`limit` is out of range" / "`max_bytes` is out of range"

Extraction accepts `limit: 0` for the default 100, otherwise `1..=1000`, and
`max_bytes: 0` for the default 8 MiB, otherwise `1..=8388608`. Report tools
require `max_bytes: 1..=8388608` and default to 16384. Line selectors are
1-based. The served schema states each bound.
