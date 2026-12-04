# total-recall

把多套 harness 上的会话历史当作长期记忆来挖掘，提供后端与技能。

查询你的编码代理已经存储的会话历史。`total-recall` 既可以作为 MCP 服务器运行，也可以作为 CLI 运行，并在 Mistral Vibe、OpenCode、Codex 和 Pi 之上暴露同一套功能。

[English](index.html)

- 对会话历史进行列举（list）、剖析（profile）、提取（extract）、索引（index）与搜索（search）。
- 只读访问 harness 存储；索引与缓存是可丢弃的，且分开存放。
- 可选的 LLM 支持的摘要。核心日志挖掘无需 API 密钥。
- 大结果采用有界响应，并附溢出文件。

## Harness

| Harness | 默认存储 |
|---|---|
| `vibe` | `~/.vibe/logs/session/` |
| `opencode` | `~/.local/share/opencode/opencode.db` |
| `codex` | `~/.codex/sessions/` |
| `pi` | `~/.pi/agent/sessions/` |

`mistral-vibe` 是 `vibe` 的别名。每种 harness 都提供相同的 MCP 工具与 CLI 命令。能够提取什么取决于 harness 记录了什么：例如，当会话中不存在 todo 或提问条目时，这些字段就是空的；Codex 的加密推理无法被索引。

要选择其他存储，请参阅[配置](configuration-CN.md#存储根目录)。

## 选择 MCP 还是 CLI

当代理应代表你查询历史记录时，使用 MCP。运行 `total-recall mcp`，并将每个服务器实例绑定到一种 harness；参见[MCP 设置](mcp-setup-CN.md)。

直接查询和脚本使用 CLI：

```sh
total-recall --harness vibe list
total-recall --harness opencode --session <id> extract-by-type --type user --full
total-recall --harness codex index --hours 24
total-recall --harness pi do-android-dream-of-electric-sheep --query 'error handling'
```

面向存储的 CLI 命令必须提供 `--harness`。运行 `total-recall --help` 查看完整 CLI 面，或运行 `total-recall skill` 获取内置用法指南。

## 数据处理

会话存储以只读方式打开。total-recall 不会压缩、清理或重写 harness 历史。搜索索引与剖析/摘要缓存存放在独立的可丢弃目录中；大型工具响应可能会在系统临时目录中创建私有溢出文件。

只有可选的 LLM 工具会把会话文本发送给外部提供商。列举、剖析、提取、索引、搜索、缓存检查和阅读报告都保留在本地，不需要任何密钥。参见[配置](configuration-CN.md#可选-llm-摘要)。

## 开始使用

- [安装](installation-CN.md)
- [MCP 设置](mcp-setup-CN.md)
- [工具](tools-CN.md)
- [配置](configuration-CN.md)
- [故障排查](troubleshooting-CN.md)
- [运维](operations/opencode-store-vacuum-CN.md)
