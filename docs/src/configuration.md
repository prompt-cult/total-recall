# Configuration

## Harness selection

Store-backed CLI commands require `--harness <name>`. The MCP server uses
`--harness` when supplied, otherwise `HARNESS` from its environment. Valid names
are `vibe`, `opencode`, `codex`, and `pi`; `mistral-vibe` aliases `vibe`.

## Storage roots

Each harness has a built-in `$HOME`-derived default. Set its environment
variable to read a fixture or scratch copy instead.

| Harness | Environment variable | Built-in default |
|---|---|---|
| `vibe` | `TOTAL_RECALL_VIBE_ROOT`, then `TOTAL_RECALL_MISTRAL_VIBE_ROOT` | `~/.vibe/logs/session/` |
| `opencode` | `TOTAL_RECALL_OPENCODE_ROOT` | `~/.local/share/opencode/opencode.db` |
| `codex` | `TOTAL_RECALL_CODEX_ROOT` | `~/.codex/sessions/` |
| `pi` | `TOTAL_RECALL_PI_ROOT` | `~/.pi/agent/sessions/` |

Root precedence is **built-in default < harness environment override < global
`--root`**. An empty or whitespace-only environment override counts as unset. A
non-empty override is used as-is; there is no silent fallback to `$HOME`. The
OpenCode root may name either the database file or a directory containing
`opencode.db`.

`--root PATH` works with both the CLI and MCP and wins over the environment:

```sh
total-recall --harness opencode --root /path/to/opencode-copy list
total-recall --root /path/to/opencode-copy mcp --harness opencode
```

If `HOME` is unset and no override is supplied, root resolution falls back to a
path relative to the working directory.

## Optional LLM summaries

Core log mining is local and needs no key: listing, profiling, extraction,
indexing, search, summary-cache inspection, reading reports, `help`, `skill`, and
`line_histogram` all work without an API key.

Three MCP tools can call an external LLM:

| MCP tool | CLI command | Provider and key |
|---|---|---|
| `summarise_from` | `summarise-from` | Mercury 3 with `INCEPTION_API_KEY`, or Mistral with `--provider mistral` and `MISTRAL_API_KEY` |
| `prior_period_summary` | `prior-period-summary` | Same CLI provider choice |
| `chat_with_mercury` | `chat` | Mercury 3 with `INCEPTION_API_KEY` |

These tools send the selected session text to the provider. Do not enable them
for history that must remain local. Common secret patterns are redacted before
requests, but redaction is not a guarantee that all sensitive content is removed.

MCP always uses Mercury 3 and has no provider selector. On the CLI,
`--provider mercury|mistral` applies to `summarise-from` and
`prior-period-summary` (including its aliases); `chat` always uses Mercury 3.

Supply keys through the process environment or the MCP registration's
environment block. A `.env` in the working directory or an ancestor is also
loaded by provider-enabled builds. Because an MCP client controls the server's
working directory, the registration environment is the reliable route.

Get an Inception key at <https://platform.inceptionlabs.ai>. Mistral keys are
issued by Mistral. A binary built without a provider reports that the provider
is not compiled in; use a provider-enabled release or rebuild from source. This
does not affect the local log-mining tools.

## Generated files

Session stores are never written. Disposable indexes and caches are stored
separately:

| Harness | Shadow root | Contents |
|---|---|---|
| `opencode` | `~/.local/share/opencode/.tantivy/` | Search indexes, profile caches, summary ledgers and parts |
| `vibe` | `~/.vibe/logs/.tantivy/` | Same |
| `codex` | `~/.codex/.tantivy/` | Same |
| `pi` | `~/.pi/agent/.tantivy/` | Same |

Temporary index-staging files sit beside the shadow root. Overflow files live
under the system temporary directory in `total-recall/`. All of these files are
disposable; do not commit a shadow root that falls inside a Git repository.

`TOTAL_RECALL_SKILL_PATH` points the `skill` command and MCP tool at a specific
`SKILL.md`. Otherwise they look in
`~/.config/opencode/skills/total-recall/SKILL.md`, then walk up from the
executable looking for `skills/total-recall/SKILL.md`.

`OPENCODE_DB` is not read by `total-recall`; it is only used by the separate
store-vacuum helper script.
