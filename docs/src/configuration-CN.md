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

核心日志挖掘在本地完成且不需要密钥：列举、剖析、提取、搜索、摘要缓存检查、阅读报告、`help`、`skill` 和 `line_histogram` 都不需要 API 密钥。

三个有损 MCP 工具可以调用外部 LLM：

| MCP 工具 | CLI 命令 | 提供商与密钥 |
|---|---|---|
| `summarise_from` | `summarise-from` | 编译内置默认提供商 |
| `prior_period_summary` | `prior-period-summary` | 编译内置默认提供商 |
| `chat_with_summary_llm` | `chat-with-summary-llm` | MCP `provider` 或 CLI `--provider`；省略时使用编译内置默认提供商 |

这些工具会把选定的文本发送给提供商。不要对必须保持本地的历史调用它们。常见的密钥模式在请求前会被脱敏，但脱敏并不保证所有敏感内容都被移除。

### 显式启用构建与发现

默认构建不含 LLM 提供商。显式编译一个：

```sh
cargo build --release --features mercury
cargo build --release --features mistral
cargo build --release --features mercury,mistral
```

只有在编译内置默认提供商拥有有效密钥时，MCP 才会在 `tools/list` 中暴露这三个有损工具：Mercury 优先的构建使用 `INCEPTION_API_KEY`，仅含 Mistral 的构建使用 `MISTRAL_API_KEY`。无提供商的构建不会暴露它们。无损日志挖掘工具在所有构建中保持可见。CLI 命令仍列在帮助中，但在所选提供商未知、未编译进构建或缺少/密钥为空时，会在发出请求之前失败。

通过进程环境或 MCP 注册的环境块提供密钥。工作目录或其父目录中的 `.env` 也会被支持提供商的构建加载。由于 MCP 客户端控制服务器的工作目录，注册环境才是最可靠的途径。

在 CLI 上，全局 `--provider mercury|mistral` 适用于 `chat-with-summary-llm`、
`summarise-from` 和 `prior-period-summary`。MCP 的 `chat_with_summary_llm` 接受等价的 `provider` 字段。`summarise_from` 和 `prior_period_summary` 没有 MCP 提供商选择器，使用编译内置默认提供商。MCP 服务器不会读取 CLI 的 `--provider` 标志。

在 <https://platform.inceptionlabs.ai> 获取 Inception 密钥。Mistral 密钥由 Mistral 签发。未包含提供商的构建会报告该提供商未被编译进来；请使用支持提供商的发布版或从源码重建。这不影响本地日志挖掘工具。

要验证提供商而不读取会话历史，请调用
`total-recall chat-with-summary-llm "hello"`，或用 `{"message":"hello"}` 调用 MCP 的 `chat_with_summary_llm`。密钥检查会在构建提供商和发出任何网络请求之前运行。

## 生成的文件

会话存储绝不会被写入。可丢弃的中间产物和缓存分开存放：

| Harness | 缓存根目录 | 中间产物根目录 | 内容 |
|---|---|---|---|
| `opencode` | `~/.local/share/opencode/.tr_cache/` | `~/.local/share/opencode/.tr_intermediates/` | 摘要账本与分块；每会话的 parquet |
| `vibe` | `~/.vibe/logs/.tr_cache/` | `~/.vibe/logs/.tr_intermediates/` | 同上 |
| `codex` | `~/.codex/.tr_cache/` | `~/.codex/.tr_intermediates/` | 同上 |
| `pi` | `~/.pi/agent/.tr_cache/` | `~/.pi/agent/.tr_intermediates/` | 同上 |

中间产物先写入产物旁的唯一临时文件，再通过原子重命名发布。溢出文件以 JSONL 形式位于 `$TMPDIR/total-recall/`，在 Unix 上权限为 mode-600，超过 24 小时后由后续受限调用清除。所有这些文件都是可丢弃的；不要提交位于 Git 仓库内部的缓存或中间产物根目录。分页和标记规则参见[输出与溢出](tools-CN.md#输出与溢出)。

`TOTAL_RECALL_SKILL_PATH` 将 `skill` 命令和 MCP 工具指向特定的 `SKILL.md`。否则它们会先在 `~/.config/opencode/skills/total-recall/SKILL.md` 查找，然后从可执行文件向上查找 `skills/total-recall/SKILL.md`。

`OPENCODE_DB` 不会被 `total-recall` 读取；它只被独立的 store-vacuum 辅助脚本使用。
