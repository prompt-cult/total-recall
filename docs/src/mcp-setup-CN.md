# MCP 设置

`total-recall` 是一个 MCP JSON-RPC 2.0 stdio 服务器。直接启动：

```sh
total-recall mcp --harness <name>
```

也可以在服务器环境中设置 `HARNESS`，然后运行 `total-recall mcp`。两者都存在时，`--harness` 优先。合法的名称是 `vibe`、`opencode`、`codex` 和 `pi`；`mistral-vibe` 是 `vibe` 的别名。

全局 `--root PATH` 也可以与 MCP 一起使用，并且优先于 harness 的根目录环境变量：

```sh
total-recall --root /path/to/store mcp --harness opencode
```

## 每个服务器实例绑定一种 harness

每个实例读取一个 harness 存储。要查询多种 harness，请为每个存储注册一个服务器，使用不同的名称和对应的 `HARNESS` 值。工具不接受 harness 参数；`harness` 工具会报告该实例的绑定。

在客户端配置中使用已安装可执行文件的绝对路径。服务器直接读取所选的 harness 存储。

## Mistral Vibe

添加到 `~/.vibe/config.toml`：

```toml
[[mcp_servers]]
name = "total-recall-vibe"
transport = "stdio"
command = "/path/to/total-recall"
args = ["mcp"]
env = { HARNESS = "vibe" }
```

## OpenCode

添加到 `~/.config/opencode/opencode.jsonc`：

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

或者从 CLI 注册同一个服务器：

```sh
opencode mcp add total-recall-opencode --global \
  --env HARNESS=opencode -- /path/to/total-recall mcp
```

## Codex

添加到 `~/.codex/config.toml`：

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

## 可选 API 密钥

上面的示例不需要任何密钥，并且只暴露无损工具。默认构建也不编译 LLM 提供商；请使用支持提供商的发布版，或用 `--features mercury`、`--features mistral` 或两者构建。编译进提供商后，在同一个服务器环境中添加其密钥，即可让三个需显式启用的摘要 LLM 工具出现在 `tools/list` 中。对于 Mercury 优先的构建：

```toml
env = { HARNESS = "vibe", INCEPTION_API_KEY = "your-key" }
```

在 OpenCode 中，把 `"INCEPTION_API_KEY": "your-key"` 添加到 `environment`；在 Codex 中，把它添加到 `[mcp_servers.total-recall-codex.env]`；在 Pi 中，在 `--` 之前再传一个 `--env INCEPTION_API_KEY=your-key`。

对于仅含 Mistral 的构建，请改为设置 `MISTRAL_API_KEY`。新出现的三个工具是 `summarise_from`、`prior_period_summary` 和 `chat_with_summary_llm`。没有有效密钥时，它们保持隐藏，直接调用会在任何请求之前被拒绝。`chat_with_summary_llm` 接受 MCP 的 `provider` 字段；另外两个使用编译内置默认提供商。MCP 服务器不会读取 CLI 的 `--provider` 标志。哪些工具需要密钥、会发送什么数据，参见[配置](configuration-CN.md#可选-llm-摘要)。

## 确认绑定

调用 `harness` 工具。它的 meta 记录会指明所选的 harness：

```json
{"type":"meta","tool":"harness","harness":"opencode"}
```

然后调用 `list_sessions`。如果没有返回任何会话，请检查 harness 名称和[存储根目录](configuration-CN.md#存储根目录)。未设置或未知的 harness 会使服务器以退出码 2 拒绝启动，而不是读取错误的存储。
