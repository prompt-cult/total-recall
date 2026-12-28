# MCP setup

`total-recall` is an MCP JSON-RPC 2.0 stdio server. Start it directly with:

```sh
total-recall mcp --harness <name>
```

Alternatively, set `HARNESS` in the server environment and run
`total-recall mcp`. If both are present, `--harness` wins. Valid names are
`vibe`, `opencode`, `codex`, and `pi`; `mistral-vibe` aliases `vibe`.

Global `--root PATH` also works with MCP and takes precedence over the harness's
root environment variable:

```sh
total-recall --root /path/to/store mcp --harness opencode
```

## One harness per server instance

Each instance reads one harness store. To query several harnesses, register one
server per store with a distinct name and the matching `HARNESS` value. Tools do
not take a harness parameter; the `harness` tool reports the instance's binding.

Use an absolute path to the installed executable in client configuration. The
server reads the selected harness store directly.

## Mistral Vibe

Add to `~/.vibe/config.toml`:

```toml
[[mcp_servers]]
name = "total-recall-vibe"
transport = "stdio"
command = "/path/to/total-recall"
args = ["mcp"]
env = { HARNESS = "vibe" }
```

## OpenCode

Add to `~/.config/opencode/opencode.jsonc`:

```jsonc
{
  "mcp": {
    "servers": {
      "total-recall-opencode": {
        "type": "local",
        "command": ["/path/to/total-recall", "mcp"],
        "environment": { "HARNESS": "opencode" }
      }
    }
  }
}
```

Or register the same server from the CLI:

```sh
opencode mcp add total-recall-opencode --global \
  --env HARNESS=opencode -- /path/to/total-recall mcp
```

## Codex

Add to `~/.codex/config.toml`:

```toml
[mcp_servers.total-recall-codex]
command = "/path/to/total-recall"
args = ["mcp"]

[mcp_servers.total-recall-codex.env]
HARNESS = "codex"
```

## Pi

```sh
pi mcp add total-recall-pi --env HARNESS=pi -- /path/to/total-recall mcp
pi mcp list
```

## Optional API key

The examples above need no key and expose only lossless tools. The default
build also compiles no LLM vendor; use a provider-enabled release or build with
`--features groq`, `--features mistral`, `--features ollama`, or a
combination. Once a provider is compiled in, add its key to the same server
environment to make the three opt-in summary-LLM tools appear in
`tools/list`. For a Groq-first build:

```toml
env = { HARNESS = "vibe", GROQ_API_KEY = "your-key" }
```

In OpenCode, add `"GROQ_API_KEY": "your-key"` to `environment`; in Codex,
add it under `[mcp_servers.total-recall-codex.env]`; in Pi, pass another
`--env GROQ_API_KEY=your-key` before `--`.

For a Mistral-only build, set `MISTRAL_API_KEY` instead; for an Ollama-only
build, set `OLLAMA_API_KEY`. The three newly
visible tools are `summarise_from`, `prior_period_summary`, and
`chat`. Without a valid key, they stay hidden and direct calls
are refused before any request. `chat` accepts an MCP
`provider` field; the other two use the compiled-in default provider. The MCP
server does not read the CLI's `--provider` flag. See
[Configuration](configuration.md#optional-llm-summaries) for which tools need a
key and what data they send.

## Confirm the binding

Call the `harness` tool. Its single text line names the selected harness:

```json
{"type":"meta","tool":"harness","harness":"opencode"}
```

Then call `list_sessions`. If it returns no sessions, check the harness name and
[storage root](configuration.md#storage-roots). An unset or unknown harness
makes the server refuse to start with exit code 2 rather than read the wrong
store.
