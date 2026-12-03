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

The examples above need no key. To enable LLM-backed tools, add
`INCEPTION_API_KEY` to the same server environment. For example, in Vibe:

```toml
env = { HARNESS = "vibe", INCEPTION_API_KEY = "your-key" }
```

In OpenCode, add `"INCEPTION_API_KEY": "your-key"` to `environment`; in Codex,
add it under `[mcp_servers.total-recall-codex.env]`; in Pi, pass another
`--env INCEPTION_API_KEY=your-key` before `--`.

MCP always uses Mercury 3 for LLM calls. `--provider` is a CLI option and is not
read by the `mcp` subcommand. See
[Configuration](configuration.md#optional-llm-summaries) for which tools need a
key and what data they send.

## Confirm the binding

Call the `harness` tool. Its meta record names the selected harness:

```json
{"type":"meta","tool":"harness","harness":"opencode"}
```

Then call `list_sessions`. If it returns no sessions, check the harness name and
[storage root](configuration.md#storage-roots). An unset or unknown harness
makes the server refuse to start with exit code 2 rather than read the wrong
store.
