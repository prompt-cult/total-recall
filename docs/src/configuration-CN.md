# 配置

## Harness 选择

面向存储的 CLI 命令要求提供 `--harness <name>`。MCP 服务器在提供 `--harness` 时使用它，否则使用环境变量 `HARNESS`。合法的名称是 `vibe`、`opencode`、`codex` 和 `pi`；`mistral-vibe` 是 `vibe` 的别名。

## 存储根目录

每种 harness 都有一个内置的、由 `$HOME` 派生的默认值。设置相应环境变量即可改为读取固定装置或草稿副本。

| Harness | 环境变量 | 内置默认 |
|---|---|---|
| `vibe` | `TOTAL_RECALL_VIBE_ROOT`，然后是 `TOTAL_RECALL_MISTRAL_VIBE_ROOT` | `~/.vibe/logs/session/` |
| `opencode` | `TOTAL_RECALL_OPENCODE_ROOT` | `~/.local/share/opencode/opencode.db` |
| `codex` | `TOTAL_RECALL_CODEX_ROOT` | `~/.codex/sessions/` |
| `pi` | `TOTAL_RECALL_PI_ROOT` | `~/.pi/agent/sessions/` |

根目录优先级为 **内置默认 < harness 环境覆盖 < 全局 `--root`**。空或仅空白的环境覆盖视为未设置。非空覆盖按原样使用；没有静默回退到 `$HOME`。OpenCode 根目录可以指向数据库文件，也可以指向包含 `opencode.db` 的目录。

`--root PATH` 同时适用于 CLI 和 MCP，并且优先于环境变量：

```sh
total-recall --harness opencode --root /path/to/opencode-copy list
total-recall --root /path/to/opencode-copy mcp --harness opencode
```

如果 `HOME` 未设置且没有提供覆盖，根目录解析会回退到相对工作目录的路径。

## 可选 LLM 摘要

核心日志挖掘在本地完成且不需要密钥：列举、剖析、提取、索引、搜索、摘要缓存检查、阅读报告、`help`、`skill` 和 `line_histogram` 都不需要 API 密钥。

三个 MCP 工具可以调用外部 LLM：

| MCP 工具 | CLI 命令 | 提供商与密钥 |
|---|---|---|
| `summarise_from` | `summarise-from` | Mercury 3，使用 `INCEPTION_API_KEY`；或 Mistral，使用 `--provider mistral` 与 `MISTRAL_API_KEY` |
| `prior_period_summary` | `prior-period-summary` | 相同的 CLI 提供商选择 |
| `chat_with_mercury` | `chat` | Mercury 3，使用 `INCEPTION_API_KEY` |

这些工具会把选定的会话文本发送给提供商。不要对必须保持本地的历史启用它们。常见的密钥模式在请求前会被脱敏，但脱敏并不保证所有敏感内容都被移除。

MCP 始终使用 Mercury 3，没有提供商选择器。在 CLI 上，`--provider mercury|mistral` 适用于 `summarise-from` 和 `prior-period-summary`；`chat` 始终使用 Mercury 3。

通过进程环境或 MCP 注册的环境块提供密钥。工作目录或其父目录中的 `.env` 也会被支持提供商的构建加载。由于 MCP 客户端控制服务器的工作目录，注册环境才是最可靠的途径。

在 <https://platform.inceptionlabs.ai> 获取 Inception 密钥。Mistral 密钥由 Mistral 签发。未包含提供商的构建会报告该提供商未被编译进来；请使用支持提供商的发布版或从源码重建。这不影响本地日志挖掘工具。

## 生成的文件

会话存储绝不会被写入。可丢弃的索引和缓存分开存放：

| Harness | 影子根目录 | 内容 |
|---|---|---|
| `opencode` | `~/.local/share/opencode/.tantivy/` | 搜索索引、剖析缓存、摘要账本与分块 |
| `vibe` | `~/.vibe/logs/.tantivy/` | 同上 |
| `codex` | `~/.codex/.tantivy/` | 同上 |
| `pi` | `~/.pi/agent/.tantivy/` | 同上 |

临时索引暂存文件位于影子根目录旁。溢出文件位于系统临时目录下的 `total-recall/` 中。所有这些文件都是可丢弃的；不要提交位于 Git 仓库内部的影子根目录。

`TOTAL_RECALL_SKILL_PATH` 将 `skill` 命令和 MCP 工具指向特定的 `SKILL.md`。否则它们会先在 `~/.config/opencode/skills/total-recall/SKILL.md` 查找，然后从可执行文件向上查找 `skills/total-recall/SKILL.md`。

`OPENCODE_DB` 不会被 `total-recall` 读取；它只被独立的 store-vacuum 辅助脚本使用。
