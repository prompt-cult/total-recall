# total-recall

Session history mined as long-term memory with backend and skills for multiple harnesses.

Query the session history your coding agents already store. `total-recall` runs
as an MCP server or a CLI and exposes the same feature surface across Mistral
Vibe, OpenCode, Codex, and Pi.

[简体中文](index-CN.html)

- List, profile, extract, index, and search session history.
- Read-only access to harness stores; indexes and caches are disposable and
  stored separately.
- Optional LLM-backed summaries. Core log-mining needs no API key.
- Bounded responses with overflow files for large results.

## Three read modes

Choose by fidelity:

| Mode | Surface | Guarantee |
|---|---|---|
| **In the now** | `he_said_she_said_they_did`, `extract_messages`, `extract_by_type` | Lossless current-conversation reading: verbatim user/assistant text, actions, and compaction boundaries. No LLM. |
| **Retrospective** | `tantivy_ranked_search` (`tantivy-ranked-search`), then extraction | Lossless historical lookup. Tantivy ranking finds source records; extraction reads them without summarising. No LLM. |
| **Context booting** | `summarise_from`, `prior_period_summary`, `chat_with_summary_llm` | Lossy LLM orientation. Summaries compress history and may omit detail; use a lossless mode when exact wording or completeness matters. |

The first two modes are the default. Summary-LLM tools are opt-in: the default
build has no LLM vendor, and MCP hides the three lossy tools until its
compiled-in provider key is configured. See
[Configuration](configuration.md#optional-llm-summaries).

## Harnesses

| Harness | Default store |
|---|---|
| `vibe` | `~/.vibe/logs/session/` |
| `opencode` | `~/.local/share/opencode/opencode.db` |
| `codex` | `~/.codex/sessions/` |
| `pi` | `~/.pi/agent/sessions/` |

`mistral-vibe` is an alias for `vibe`. The same MCP tools and CLI commands are
available for every harness. What can be extracted depends on what the harness
recorded: for example, todo and question entries are absent when a session has
none, and Codex's encrypted reasoning cannot be indexed.

See [Configuration](configuration.md#storage-roots) to select another store.

## Choose MCP or the CLI

Use MCP when an agent should query history on your behalf. Run
`total-recall mcp` and bind each server instance to one harness; see
[MCP setup](mcp-setup.md).

Use the CLI for direct queries and scripts:

```sh
total-recall --harness vibe list
total-recall --harness opencode --session <id> extract-by-type --type user --full
total-recall --harness codex index --hours 24
total-recall --harness pi tantivy-ranked-search --query 'error handling'
```

`--harness` is required for store-backed CLI commands. Run
`total-recall --help` for the complete CLI surface or `total-recall skill` for
the bundled usage guide.

## Data handling

Session stores are opened read-only. total-recall does not compact, prune, or
rewrite harness history. Search indexes and profile/summary caches live in
separate disposable directories; large tool responses may create private
overflow files in the system temporary directory. Never shrink a bounded
response with `head`, `tail`, or a filter: page with `offset` and read the
overflow file the EOF marker names instead. See
[Tools](tools.md#output-and-overflow).

Only the optional lossy LLM tools send text to an external provider. Listing,
profiling, extraction, indexing, search, cache inspection, and the lossless
reading report stay local and need no key. See
[Configuration](configuration.md#optional-llm-summaries) for the opt-in build,
key, and MCP discovery contract.

## Get started

- [Installation](installation.md)
- [MCP setup](mcp-setup.md)
- [Tools](tools.md)
- [Configuration](configuration.md)
- [Troubleshooting](troubleshooting.md)
- [Operations](operations/opencode-store-vacuum.md)
