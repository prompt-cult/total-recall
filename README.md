# total-recall

Session history mined as long-term memory with backend and skills for multiple harnesses.
把多套 harness 上的会话历史当作长期记忆来挖掘，提供后端与技能。

Query the session history your coding agents already store. `total-recall` runs
as an MCP server or a CLI and exposes one tool surface across Mistral Vibe,
OpenCode, Codex, and Pi.

- List, profile, extract, index, and search session history.
- Read-only access to harness stores; indexes and caches are disposable and
  stored separately.
- Optional LLM-backed summaries. Core log-mining tools need no API key.
- Bounded responses with overflow files for large results.

## Install

## Read pipeline and pointers

New read-path work follows the seven data-model laws in
[`docs/src/read-pipeline.md`](docs/src/read-pipeline.md): live session
metadata, mtime-valid per-harness intermediates, bounded textual output, and
one pointer for every clip. The proof-slice pointer grammar is
`sid://<session-id>?record=<record-id>`. OpenCode resolves the record key as
the exact SQLite `part.id`, so a clipped tool result can be recovered without
confusing it with another part in the same message.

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
- [简体中文 documentation](https://prompt-cult.github.io/total-recall/index-CN.html)
- [Tool reference](https://prompt-cult.github.io/total-recall/tools.html)
- [Security](SECURITY.md)
- [Contributing](CONTRIBUTING.md)
- [Changelog](CHANGELOG.md)

## 中文版

把多套 harness 上的会话历史当作长期记忆来挖掘，提供后端与技能。

查询你的编码代理已经存储的会话历史。`total-recall` 既可以作为 MCP 服务器运行，也可以作为 CLI 运行，并在 Mistral Vibe、OpenCode、Codex 和 Pi 之上暴露同一套功能。

- 对会话历史进行列举（list）、剖析（profile）、提取（extract）、索引（index）与搜索（search）。
- 只读访问 harness 存储；索引与缓存是可丢弃的，且分开存放。
- 可选的 LLM 支持的摘要。核心日志挖掘工具无需 API 密钥。
- 大结果采用有界响应，并附溢出文件。

### 安装

参见[安装指南](https://prompt-cult.github.io/total-recall/installation-CN.html)。

使用 [mise](https://mise.jdx.dev)：

```sh
mise use github:prompt-cult/total-recall
```

### CLI

```sh
total-recall --help
total-recall --harness vibe list
total-recall --harness opencode --session <id> extract-by-type --type user --full
total-recall --harness codex index --hours 24
total-recall --harness pi do-android-dream-of-electric-sheep --query 'error handling'
```

面向存储的命令必须提供 `--harness`。`mistral-vibe` 是 `vibe` 的别名。存储根目录按内置默认、harness 的非空环境覆盖、再全局 `--root <PATH>`（优先级最高）的顺序解析。例如：

```sh
total-recall --harness opencode --root /path/to/opencode.db list
```

运行 `total-recall skill` 获取完整用法指南。

### MCP

运行 `total-recall mcp`，并设置 `HARNESS` 为服务器应读取其存储的 harness。参见 [MCP 设置](https://prompt-cult.github.io/total-recall/mcp-setup-CN.html)。

### 文档

- [中文文档站](https://prompt-cult.github.io/total-recall/index-CN.html)
- [工具参考](https://prompt-cult.github.io/total-recall/tools-CN.html)
- [安全](SECURITY.md)
- [贡献](CONTRIBUTING.md)
- [更新日志](CHANGELOG.md)
