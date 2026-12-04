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
total-recall --harness pi do-android-dream-of-electric-sheep --query 'error handling'
```

`--harness` is required for store-backed CLI commands. Run
`total-recall --help` for the complete CLI surface or `total-recall skill` for
the bundled usage guide.

## Data handling

Session stores are opened read-only. total-recall does not compact, prune, or
rewrite harness history. Search indexes and profile/summary caches live in
separate disposable directories; large tool responses may create private
overflow files in the system temporary directory.

Only the optional LLM tools send session text to an external provider. Listing,
profiling, extraction, indexing, search, cache inspection, and reading reports
stay local and need no key. See [Configuration](configuration.md#optional-llm-summaries).

## Get started

- [Installation](installation.md)
- [MCP setup](mcp-setup.md)
- [Tools](tools.md)
- [Configuration](configuration.md)
- [Troubleshooting](troubleshooting.md)
- [Operations](operations/opencode-store-vacuum.md)
