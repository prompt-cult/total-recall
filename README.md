# total-recall

Query the session history your coding agents already store. `total-recall` runs
as an MCP server or a CLI and exposes one tool surface across Mistral Vibe,
OpenCode, Codex, and Pi.

- List, profile, extract, index, and search session history.
- Read-only access to harness stores; indexes and caches are disposable and
  stored separately.
- Optional LLM-backed summaries. Core log-mining tools need no API key.
- Bounded responses with overflow files for large results.

## Install

See the [installation guide](https://prompt-cult.github.io/total-recall/installation.html).

With [mise](https://mise.jdx.dev):

```sh
mise use github:prompt-cult/total-recall
```

## CLI

```sh
total-recall --help
total-recall --harness vibe list
total-recall --harness opencode --session <id> extract-by-type --type user --full
total-recall --harness codex index --hours 24
total-recall --harness pi do-android-dream-of-electric-sheep --query 'error handling'
```

`--harness` is required for store-backed commands. `mistral-vibe` is an alias
for `vibe`. Store roots resolve from the built-in default, then the harness's
non-empty environment override, then global `--root <PATH>` (highest
precedence). For example:

```sh
total-recall --harness opencode --root /path/to/opencode.db list
```

Run `total-recall skill` for the full usage guide.

## MCP

Run `total-recall mcp` and set `HARNESS` to the harness whose store the server
should read. See [MCP setup](https://prompt-cult.github.io/total-recall/mcp-setup.html).

## Documentation

- [Documentation site](https://prompt-cult.github.io/total-recall/)
- [Tool reference](https://prompt-cult.github.io/total-recall/tools.html)
- [Security](SECURITY.md)
- [Contributing](CONTRIBUTING.md)
- [Changelog](CHANGELOG.md)
