# 工具

`total-recall` 通过 MCP 和 CLI 暴露同一套工具面。`mcp` 子命令会启动一个绑定到一种 harness 的 JSON-RPC 2.0 stdio 服务器。CLI 对面向存储的命令要求提供 `--harness`。

## MCP 工具

MCP 发布下面这些裸名称。客户端可能显示一个由服务器注册名称派生的 `total-recall_` 前缀。

| 工具 | 用途 | CLI 等价命令 |
|---|---|---|
| `harness` | 报告所绑定的 harness。 | — |
| `help` | 返回版本和生成的 CLI 帮助。 | `--help`、`help` |
| `skill` | 返回内置用法指南。 | `skill` |
| `list_sessions` | 列出会话摘要，包括记录下来的会话级模型。 | `list` |
| `profile_session` | 计数、时间戳、事件、索引状态和会话级模型。 | `profile` |
| `extract_messages` | 提取规范化消息。 | — |
| `extract_user_messages` | 逐字提取用户消息。 | `user-messages` |
| `extract_by_type` | 提取选定的消息与派生条目类型。 | `extract-by-type` |
| `index_sessions` | 构建或刷新搜索索引。 | `index` |
| `do_android_dream_of_electric_sheep` | 搜索已索引的内容与思考。 | `do-android-dream-of-electric-sheep` |
| `summary_cache` | 检查缓存的摘要块与未摘要的尾部。 | `summary-cache` |
| `summarise_from` | 从第一个未摘要的消息 ID 开始摘要。 | `summarise-from` |
| `chat_with_mercury` | 发送一条消息给 Mercury 3。 | `chat` |
| `cache_delete_latest` | 删除最新的摘要缓存块。 | `cache-delete-latest` |
| `he_said_she_said_they_did` | 读取用户文本、助手文本、动作和压缩边界。 | `he-said-she-said-they-did` |
| `prior_period_summary` | 摘要上一周期并为下一个会话定位。 | `prior-period-summary` |
| `line_histogram` | 剖析文件的行大小或提取一个行区间。 | — |

`extract_messages` 和 `line_histogram` 仅存在于 MCP。没有 CLI 的 `extract` 或 `line-histogram` 命令。

## 选择会话与时间窗口

部分 `session_id` 会选择最近匹配的会话。省略或留空 ID 时，会话级 MCP 工具会选择最近的会话。CLI 接受 `--session <id>`；`index` 和搜索接受可重复的 `--sessions <id>`。

MCP 列举总是使用自身的窗口。索引和搜索在 `session_id` 省略或为空时使用自身的窗口。`hours_back: 0` 表示该工具的默认窗口，而不是整个存储。要覆盖整个 MCP 存储，使用 `all: true`；它不能与非零的 `hours_back` 组合。`directory` 按会话目录的不区分大小写的字面子串过滤。

| 操作 | MCP 默认 | CLI 默认 | 整个存储 |
|---|---|---|
| 列举 | 240 小时 | `--hours 0`：无界 | MCP `all: true`；CLI `--hours 0` |
| 索引 | 24 小时 | `--hours 0`：无界 | MCP `all: true`；CLI `--hours 0` |
| 搜索 | 48 小时 | `--hours 48` | MCP `all: true`；CLI `--hours 0` |
| 上一周期卷表 | 24 小时 | 24 小时 | 不可配置 |

MCP 列举在应用响应字节预算前最多选择 200 行。meta 记录报告 `window_count`，溢出元数据报告 `records_returned` 和 `records_total`。

## 提取

`extract_by_type` 接受 `user`、`assistant`、`tool`、`thinking`、`todo`、`compaction`、`questions` 和 `model_change` 的任意组合；空选择或 `all` 选择所有类型。注入的合成用户记录会被跳过，除非设置了 `include_injected: true` 或 `--include-injected`。

`list_sessions` 的行和 `profile_session` 的元数据在 harness 记录了会话级模型时携带 `model: {id, providerID, variant}`。这是一个便利/默认值，并非声称每条消息都使用该模型。来自 `extract_messages` 和 `extract_by_type` 的助手记录只在它们自己的 harness 记录包含身份信息时才携带 `model`；缺失的成员（如 `variant`）为 `null`。消息身份绝不会从会话模型推断。

对紧凑的显式模型变更流，使用带 `types: ["model_change"]` 的 `extract_by_type`（CLI：`--type model_change`）。记录携带 `model`，并且在 harness 记录时携带 `previous`。OpenCode 读取 `model-switched` 行，Pi 读取 `model_change` 事件，Codex 报告 `turn_context` 模型记录之间的变更。

`extract_messages` 和 `extract_by_type` 默认从最后一个压缩点开始读取。穿透整个会话，请传 `full: true` 或 `--full`。用户消息提取和 `he_said_she_said_they_did` 总是读取完整会话。

MCP 提取默认返回最近 100 条记录，`limit` 上限为 1000，`max_bytes` 上限为 8 MiB。`offset` 从 0 开始；省略它表示最近一页，或者从 0 开始并按返回的数据记录数前进。没有 `next_offset` 字段。

CLI 提取无界，除非提供了 `--limit` 或 `--max-bytes`。`--max-record-bytes` 独立钳制每条记录。提示与截断信息写入 stderr，因此 stdout 保持为数据流。

要获得精确的工具输入与结果，使用 `max_record_bytes: 0` 或 `--max-record-bytes 0`。正的钳制会截断 `content` 和 `thinking`；`extract_by_type` 在记录超过钳制时改为发出标记为 `_truncated: true` 的合法 JSON 预览。

## 输出与溢出

MCP 的 `help`、`skill` 和 `line_histogram` 返回文本。其他 MCP 工具返回紧凑 JSON 数组，其第一个元素是 `type=meta` 记录。

当记录数组超过 `max_bytes` 时，响应保留一个永不撕裂的数组前缀，后跟 `--- [EOF-TRUNCATED] ---` 标记。该标记指明一个私有 JSONL 溢出文件（Unix 上权限 0600），其中包含完整的所选流，包括 meta 记录。这些文件位于系统临时目录下的 `total-recall/` 中，并会被 24 小时更早的后续受限调用清除。使用 MCP 的 `line_histogram` 检查它们。

CLI 的呈现方式随命令而异：

| 命令 | 默认 | 选项 |
|---|---|---|
| `list` | 文本行 | `--markdown`、`--json` |
| `profile` | 文本 | `--json`、`--no-cache` |
| `user-messages` | JSON 数组 | `--markdown`、`--json` |
| `extract-by-type` | 原始 `type,timestamp,json` 行 | 忽略呈现选项 |
| `he-said-she-said-they-did` | 有界 JSON 记录数组 | `--max-bytes` |

剖析缓存默认开启。`--no-cache` 或 MCP 的 `cache: false` 会强制重新计算且不更新缓存。

## 索引与搜索

索引覆盖消息内容和可读思考。Codex 对推理进行静态加密，因此这些内容不可用。搜索使用 Tantivy 查询语法，针对 `content` 和 `thinking` 字段，每个被搜索的会话最多返回 10 个命中，按相关性合并。

搜索会对照适配器的载荷戳对每个索引做新鲜度检查，并在源变化时重建。缺失或损坏的索引会在搜索元数据中报告，而不是当作空历史处理。

索引和缓存是可丢弃的。它们的位置列在[配置](configuration-CN.md#生成的文件)。

## 可选摘要

`summarise_from`、`prior_period_summary` 和 `chat_with_mercury` 会调用 LLM。其他工具不需要 API 密钥。

在 `summarise_from` 之前运行 `summary_cache`；`from_id` 必须等于尾部第一个未摘要消息 ID。`cache_delete_latest` 回滚一个已缓存块，不是 LLM 调用。

`prior_period_summary` 覆盖自上一个压缩边界以来的工作，没有边界时覆盖整个会话。它包含最近的卷、可用的计划/todo 信息、提交和定位摘要。它不会推断进行中的工作或下一步。它的提示是字节有界的；当丢弃更早的上下文时，元数据会报告丢弃的字节数和消息数。

Todo 历史派生自每种 harness 上记录下来的 todo 更新。没有记录更新的会话就没有可报告的 todo 历史。

## 参数

使用 MCP 的 `tools/list` 查看提供的 schema，使用 `total-recall --help` 或 `total-recall <command> --help` 查看 CLI 参数。全局 `--root PATH` 为两种界面选择存储；参见[配置](configuration-CN.md#存储根目录)。未知的 MCP 字段和超出范围的数值会按名称拒绝。报告工具默认 `max_bytes: 16384`；提取默认 8 MiB。
