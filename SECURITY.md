# Security Policy

## Supported versions

| Version | Supported |
|---------|-----------|
| 0.29.x | yes |
| < 0.29 | no |

Security fixes land on `main` and are released in the next patch tag; see
[CHANGELOG.md](CHANGELOG.md). There is no LTS branch.

## API keys

Two API keys are read, both only by the opt-in LLM-backed tools
(`chat_with_summary_llm`, `summarise_from`, and `prior_period_summary`, with their
CLI equivalents `chat-with-summary-llm`, `summarise-from`, and
`prior-period-summary`):

| Variable | Vendor | Read by |
|----------|--------|---------|
| `INCEPTION_API_KEY` | Inception Mercury 3 | `src/mercury.rs` |
| `MISTRAL_API_KEY` | Mistral (`--provider mistral` or MCP `provider`) | `src/mercury.rs` |

The default build compiles no LLM vendor. In a provider-enabled build, MCP
exposes these three lossy tools only when the compiled-in default provider's
key is non-empty. CLI calls fail before any request if the selected provider is
unknown, not compiled in, or missing its key. The lossless tools never read a
key or send session content.

A key reaches the binary one of two ways:

- **Environment / MCP environment block.** An MCP server finds a key only in
  its own environment, so the key belongs in the registration snippet's
  `environment` map (or `[mcp_servers.env]`). Exporting it in the shell that
  launches the client works too — the server inherits it. This is the
  recommended path: a spawned server's working directory is chosen by the MCP
  client, not by you, so a `.env` file may simply not be found.
- **A `.env` file**, loaded by `dotenvy` at the point a vendor is constructed.
  Only the key name matters; the file is never written by this tool.

`.env` is gitignored (`.gitignore` matches both `*.env` and `.env`), and only
`.env.template` — which holds placeholder values — is tracked. Never commit a
key. A key in a committed file is a compromised key: rotate it at the vendor
immediately, then remove it from history.

A **vendor-free build** (`cargo build --release`, or explicitly with
`--no-default-features`) reads no key at all and does not even load a `.env`:
`dotenvy` sits behind the opt-in `mercury` and `mistral` features. Every
lossless log-mining tool works in that build; the three lossy tools stay out of
MCP discovery. Enable a vendor explicitly with `--features mercury`,
`--features mistral`, or both.

## What leaves your machine

**No telemetry, ever.** There is no analytics, no crash reporting, no usage
ping, no update check. The only outbound requests the binary can make are the
two LLM chat-completion endpoints, and only when an LLM-backed tool is called:

- `https://api.inceptionlabs.ai/v1/chat/completions`
- `https://api.mistral.ai/v1/chat/completions`

Everything else is local. If no LLM-backed tool is called, nothing is sent
anywhere.

### Session content is redacted before it is sent

When you call a session-summary tool, the session's messages — your prompts,
the assistant's replies and thinking, and tool calls and results — are sent to
the vendor's API to be summarized. Before they go, every credential shape in
them is replaced with a
`[REDACTED:<kind>]` marker. This is unconditional: there is no switch, no
environment variable, and no vendor-by-vendor opt-out, on the CLI or over MCP.

The classes that are redacted:

| Class | What it covers | Marker |
|-------|----------------|--------|
| Vendor keys | `sk_` (Inception), `sk-` (OpenAI), `sk-ant-` (Anthropic), `tvly-` (Tavily), `ctx7sk-` (Context7), plus Slack, GitLab and Google shapes | `[REDACTED:vendor-key]` |
| GitHub tokens | `ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_`, `github_pat_` | `[REDACTED:github-token]` |
| Authorization | `Bearer` values and `Authorization` assignments using `Basic` or `Digest` | `[REDACTED:bearer]` or `[REDACTED:secret]` |
| Assignments | `api_key`, `apikey`, `token`, `secret`, `password`, `passwd`, `passphrase`, `private_key`, `credentials`, `authorization` in `key = value`, `key: value`, `"key":"value"` and query-string forms | `[REDACTED:secret]` |
| Private keys | `-----BEGIN … PRIVATE KEY-----` blocks, including one whose `END` was cut off | `[REDACTED:pem]` |
| JWTs | three-segment `eyJ…` tokens | `[REDACTED:jwt]` |

A shape is treated as a secret on sight. Nothing asks whether a match is real
or live, because that judgement is the one that fails open. Redaction therefore
errs towards over-redacting: a hyphenated identifier or a word that reads like
a credential name can be replaced when it is not one. That costs a little
summary fidelity and is the correct trade against shipping a key.

Two further guardrails apply to the prompt itself:

- Tool results are snipped to 500 characters during prompt assembly.
- A per-call input cap rejects an over-large prompt with an error instead of
  truncating it.

The key name and the surrounding structure survive, so a summary still shows
*which* field was removed. Redaction runs before the 500-character tool-result
snip rather than after, so a key cannot be cut in half and have its surviving
prefix shipped; the log-mining tools
(`list_sessions`, `profile_session`, `extract_messages`,
`extract_user_messages`, `extract_by_type`, `he_said_she_said_they_did`,
`search`) make no outbound call
at all and never transmit content.

Two limits worth stating plainly. A credential in prose with no separator —
"the password is hunter-two" — is not an assignment and is not matched; a
shape matcher cannot tell it from an ordinary sentence. And a credential in a
format none of the classes above describes will pass through. If you are
pasting something you would not want a third party to read, the log-mining
tools and the vendor-free build (`--no-default-features`) make no outbound call
whatsoever.

## Reading your session stores

Session stores contain your prompts, source code, and tool output. The binary
treats them as read-only: SQLite is opened with `SQLITE_OPEN_READ_ONLY`, and
no tool writes, migrates, or repairs a store.

The binary writes only derived data outside the store:

| Written | Path |
|---------|------|
| columnar intermediate (per harness, per session) | `<intermediate root>/<harness>/<session_id>.parquet` + `.meta.json` |
| summary-cache ledger | `<cache root>/tr_<session_id>_summary.csv` + `.meta.json` (law-2 clock pair) |
| summary-cache parts | `<cache root>/tr_<session_id>_summary_parts/` |
| response overflow files | `$TMPDIR/total-recall/` (mode-600 JSONL on Unix, pruned after 24 hours) |

| Harness | Cache root | Intermediate root |
|---------|------------|-------------------|
| `opencode` | `~/.local/share/opencode/.tr_cache/` | `~/.local/share/opencode/.tr_intermediates/` |
| `vibe` | `~/.vibe/logs/.tr_cache/` | `~/.vibe/logs/.tr_intermediates/` |
| `codex` | `~/.codex/.tr_cache/` | `~/.codex/.tr_intermediates/` |
| `pi` | `~/.pi/agent/.tr_cache/` | `~/.pi/agent/.tr_intermediates/` |

Columnar intermediates rebuild from the store via the clock check; summary
caches may need to be regenerated. Overflow files are private on Unix and
pruned after 24 hours.
Never commit derived data.

The operator-run
[`scripts/opencode-db-vacuum.sh`](scripts/opencode-db-vacuum.sh) script can
write to a live store. It is not part of the binary and is never invoked
automatically. Read the
[store-vacuum runbook](docs/src/operations/opencode-store-vacuum.md) and back
up the store before using it.

## Storage roots

Each harness has a built-in default under `$HOME`. Root selection uses this
precedence:

1. the global `--root` option;
2. the selected harness's non-empty environment override;
3. the built-in default.

| Harness | Env var | Built-in default |
|---------|---------|------------------|
| `vibe` | `TOTAL_RECALL_VIBE_ROOT`, then `TOTAL_RECALL_MISTRAL_VIBE_ROOT` | `~/.vibe/logs/session/` |
| `opencode` | `TOTAL_RECALL_OPENCODE_ROOT` | `~/.local/share/opencode/opencode.db` |
| `codex` | `TOTAL_RECALL_CODEX_ROOT` | `~/.codex/sessions/` |
| `pi` | `TOTAL_RECALL_PI_ROOT` | `~/.pi/agent/sessions/` |

An empty environment value counts as unset. For OpenCode, the override may
name either the database file or its containing directory. A selected path
that cannot be read produces an error; it never silently falls back to the
live store.

Use `--root` or the matching environment variable to point development and
test runs at a fixture or scratch copy.

## Unreadable data is an error, not an empty result

A payload that exists but cannot be read — permissions, I/O error, corrupt
record — is never reported as an empty session. Every adapter read path returns
`Result<T, String>`: the failure surfaces as a tool error naming the path (or
CLI exit 2), `index_sessions` propagates it rather than building an empty
index, and a malformed JSONL line is skipped with a `WARN` carrying its line
number. Silently-shrinking results are treated as bugs.

## Reporting a vulnerability

Report privately through GitHub's private vulnerability reporting on this
repository: **Security** → **Report a vulnerability** at
[prompt-cult/total-recall](https://github.com/prompt-cult/total-recall). That
form reaches the maintainer alone — a public issue is the wrong channel for a
vulnerability report, because publishing the detail first removes the user's
ability to patch.

Please include: the version, the harness, the exact command or MCP tool call,
what you observed, and what you expected. A proof of concept is welcome.

What to expect: acknowledgement, then a fix and a release, then a credit in
[CHANGELOG.md](CHANGELOG.md) unless you ask not to be named.
