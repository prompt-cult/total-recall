# Configuration

## Storage-root overrides

Each adapter resolves its storage root from `$HOME` by default. Set the
harness's override to use fixtures or a scratch copy without touching live
sessions.

| Harness | Env var | Default root |
|---|---|---|
| `vibe` | `TOTAL_RECALL_VIBE_ROOT`, then `TOTAL_RECALL_MISTRAL_VIBE_ROOT` | `~/.vibe/logs/session/` |
| `opencode` | `TOTAL_RECALL_OPENCODE_ROOT` | `~/.local/share/opencode/opencode.db` (a directory also works) |
| `codex` | `TOTAL_RECALL_CODEX_ROOT` | `~/.codex/sessions/` |
| `pi` | `TOTAL_RECALL_PI_ROOT` | `~/.pi/agent/sessions/` |

`mistral-vibe` is an alias for `vibe`; both Vibe variables address the same
store, with `TOTAL_RECALL_VIBE_ROOT` taking precedence. Set the harness with
`HARNESS` in the MCP environment or `--harness <name>` on the CLI.

Precedence is explicit root (tests), then non-empty environment override, then
the `$HOME` default. An empty override counts as unset. A non-empty override is
used as-is; there is no silent fallback to `$HOME`.

## The sandbox guard

`TOTAL_RECALL_SANDBOX=1` refuses to build an adapter whose root did not come
from its override:

```
TOTAL_RECALL_SANDBOX is set but TOTAL_RECALL_OPENCODE_ROOT is not: refusing to
read the live store. Point TOTAL_RECALL_OPENCODE_ROOT at a fixture or scratch copy.
```

The constructor check covers every tool and every harness.

## API keys

| Variable | Vendor | Needed for |
|---|---|---|
| `INCEPTION_API_KEY` | Inception Mercury 3 | `chat_with_mercury` / `chat`, uncached `summarise_from` / `summarise-from`, and `prior_period_summary` / `prior-period-summary` |
| `MISTRAL_API_KEY` | Mistral | CLI summarisation flows using `--provider mistral` |

A key reaches the binary through its environment/MCP environment block, or a
`.env` in the working directory or an ancestor. A spawned server's working
directory is chosen by the MCP client, so the registration environment block
is the reliable route. Only a default build loads `.env`.

`skill`, `help`, `line_histogram`, and all log-mining tools need no key.

## Build features

The LLM vendor is a compile-time Cargo feature:

```toml
[features]
default = ["mercury", "mistral"]
mercury = ["dep:dotenvy"]
mistral = ["dep:dotenvy"]
```

```bash
cargo build --release                        # both vendors
cargo build --release --no-default-features   # vendor-free
```

A vendor-free build makes no LLM calls and needs no API key.

| Tool | Vendor-free build | Default build |
|---|---|---|
| `harness`, `help`, `skill`, `line_histogram`, `list_sessions`, `profile_session`, `extract_messages`, `extract_user_messages`, `extract_by_type`, `index_sessions`, `do_android_dream_of_electric_sheep`, `summary_cache`, `cache_delete_latest`, `he_said_she_said_they_did` | works | works |
| `summarise_from` / `summarise-from` | registered; a covered tail serves the cache, a real summarise errors | calls Mercury, or `--provider mistral` |
| `chat_with_mercury` / `chat` | registered; errors naming the missing feature | calls Mercury |
| `prior_period_summary` / `prior-period-summary` (`recall`, `compact`) | registered; errors naming the missing feature | calls Mercury, or `--provider mistral` |

LLM-backed MCP names stay in `tools/list` in every build so clients can bind by
name; the call reports a missing vendor.

## Provider selection

`--provider` selects `mercury` or `mistral` for CLI summarisation and recall
commands. The MCP server constructs the default Mercury provider. Unknown or
uncompiled vendors fail explicitly.

## `OPENCODE_DB`

Not read by the binary. `scripts/opencode-db-vacuum.sh` reads it for the
store-vacuum runbook, defaulting to `$HOME/.local/share/opencode/opencode.db`.

## What is written where

Nothing is written inside a session store. Disposable indexes and caches live
in shadow roots:

| Harness | Shadow root | Contents |
|---|---|---|
| `opencode` | `~/.local/share/opencode/.tantivy/` | per-session indexes, profile caches, summary ledgers/parts |
| `vibe` | `~/.vibe/logs/.tantivy/` | same |
| `codex` | `~/.codex/.tantivy/` | same |
| `pi` | `~/.pi/agent/.tantivy/` | same |

Temporary index-staging files sit beside the shadow root. Overflow files live
under `$TMPDIR/total-recall/` and are pruned after 24 hours. All are disposable;
a shadow root inside a Git repository MUST NOT be committed.
