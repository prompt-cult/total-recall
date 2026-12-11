# total-recall

把多套 harness 上的会话历史当作长期记忆来挖掘，提供后端与技能。

查询你的编码代理已经存储的会话历史。`total-recall` 既可以作为 MCP 服务器运行，也可以作为 CLI 运行，并在 Mistral Vibe、OpenCode、Codex 和 Pi 之上暴露同一套功能。

[English](index.html)

- 对会话历史进行列举（list）、剖析（profile）、提取（extract）、索引（index）与搜索（search）。
- 只读访问 harness 存储；索引与缓存是可丢弃的，且分开存放。
- 可选的 LLM 支持的摘要。核心日志挖掘无需 API 密钥。
- 大结果采用有界响应，并附溢出文件。

## 三种读取模式

按保真度选择：

| 模式 | 工具面 | 保证 |
|---|---|---|
| **当下读取** | `he_said_she_said_they_did`、`extract_messages`、`extract_by_type` | 无损读取当前对话：逐字的用户/助手文本、动作和压缩边界。不调用 LLM。 |
| **回溯检索** | `tantivy_ranked_search`（`tantivy-ranked-search`），然后提取 | 无损历史查找。Tantivy 排序用于定位源记录；提取读取记录，不做摘要。不调用 LLM。 |
| **上下文启动** | `summarise_from`、`prior_period_summary`、`chat_with_summary_llm` | 有损的 LLM 定位。摘要压缩历史，可能遗漏细节；需要准确措辞或完整性时，请使用无损模式。 |

前两种模式是默认选择。摘要 LLM 工具需要显式启用：默认构建不含 LLM 提供商，MCP 在其编译内置提供商的密钥配置好之前会隐藏这三个有损工具。参见[配置](configuration-CN.md#可选-llm-摘要)。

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
total-recall --harness pi tantivy-ranked-search --query 'error handling'
```

面向存储的 CLI 命令必须提供 `--harness`。运行 `total-recall --help` 查看完整 CLI 面，或运行 `total-recall skill` 获取内置用法指南。

## 数据处理

会话存储以只读方式打开。total-recall 不会压缩、清理或重写 harness 历史。搜索索引与剖析/摘要缓存存放在独立的可丢弃目录中；大型工具响应可能会在系统临时目录中创建私有溢出文件。绝不要用 `head`、`tail` 或过滤器缩小有界响应：应改为用 `offset` 分页，并读取 EOF 标记所指的溢出文件。参见[工具](tools-CN.md#输出与溢出)。

只有可选的有损 LLM 工具会把文本发送给外部提供商。列举、剖析、提取、索引、搜索、缓存检查和无损阅读报告都保留在本地，不需要任何密钥。显式启用构建、密钥和 MCP 发现约定参见[配置](configuration-CN.md#可选-llm-摘要)。

## 开始使用

- [安装](installation-CN.md)
- [MCP 设置](mcp-setup-CN.md)
- [工具](tools-CN.md)
- [配置](configuration-CN.md)
- [故障排查](troubleshooting-CN.md)
- [运维](operations/opencode-store-vacuum-CN.md)
