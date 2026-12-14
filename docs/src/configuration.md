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

Three lossy MCP tools can call an external LLM:

| MCP tool | CLI command | Provider and key |
|---|---|---|
| `summarise_from` | `summarise-from` | Compiled-in default provider |
| `prior_period_summary` | `prior-period-summary` | Compiled-in default provider |
| `chat_with_summary_llm` | `chat-with-summary-llm` | MCP `provider` or CLI `--provider`; compiled-in default when omitted |

These tools send the selected text to the provider. Do not call them for history
that must remain local. Common secret patterns are redacted before requests, but
redaction is not a guarantee that all sensitive content is removed.

### Opt-in build and discovery

The default build has no LLM vendor. Compile one explicitly:

```sh
cargo build --release --features mercury
cargo build --release --features mistral
cargo build --release --features mercury,mistral
```

MCP exposes the three lossy tools in `tools/list` only when the compiled-in
default provider has a valid key: `INCEPTION_API_KEY` for a Mercury-first build,
or `MISTRAL_API_KEY` for a Mistral-only build. A vendor-free build exposes none
of them. The lossless log-mining tools remain visible in every build. CLI
commands remain listed in help but fail before making a request when the
selected provider is unknown, absent from the build, or missing/empty its key.

Supply keys through the process environment or the MCP registration's
environment block. A `.env` in the working directory or an ancestor is also
loaded by provider-enabled builds. Because an MCP client controls the server's
working directory, the registration environment is the reliable route.

On the CLI, global `--provider mercury|mistral` applies to `chat-with-summary-llm`,
`summarise-from`, and `prior-period-summary`. MCP `chat_with_summary_llm` accepts
the equivalent `provider` field. `summarise_from` and `prior_period_summary`
have no MCP provider selector and use the compiled-in default. The MCP server
does not read the CLI's `--provider` flag.

Get an Inception key at <https://platform.inceptionlabs.ai>. Mistral keys are
issued by Mistral. A binary built without a provider reports that the provider
is not compiled in; use a provider-enabled release or rebuild from source. This
does not affect the local log-mining tools.

To verify a provider without reading session history, call
`total-recall chat-with-summary-llm "hello"` or MCP
`chat_with_summary_llm` with `{"message":"hello"}`. The key guard runs before
provider construction and any network request.

## Generated files

Session stores are never written. Disposable indexes and caches are stored
separately:

| Harness | Cache root | Intermediate root | Contents |
|---|---|---|---|
| `opencode` | `~/.local/share/opencode/.tr_cache/` | `~/.local/share/opencode/.tr_intermediates/` | Summary ledgers and parts; per-session parquet |
| `vibe` | `~/.vibe/logs/.tr_cache/` | `~/.vibe/logs/.tr_intermediates/` | Same |
| `codex` | `~/.codex/.tr_cache/` | `~/.codex/.tr_intermediates/` | Same |
| `pi` | `~/.pi/agent/.tr_cache/` | `~/.pi/agent/.tr_intermediates/` | Same |

Intermediates are written to a unique temporary file beside the artifact and
published by atomic rename. Overflow files live
under `$TMPDIR/total-recall/` as mode-600 plain-text `.txt` on Unix and are
pruned after 24 hours by later capped calls. All of these files are disposable; do not commit a
cache or intermediate root that falls inside a Git repository. See
[Output and overflow](tools.md#output-and-overflow) for paging and marker rules.

`TOTAL_RECALL_SKILL_PATH` points the `skill` command and MCP tool at a specific
`SKILL.md`. Otherwise they look in
`~/.config/opencode/skills/total-recall/SKILL.md`, then walk up from the
executable looking for `skills/total-recall/SKILL.md`.

`OPENCODE_DB` is not read by `total-recall`; it is only used by the separate
store-vacuum helper script.
