# 故障排查

## MCP 服务器拒绝启动，退出码 2

harness 未设置或未知。在服务器环境中设置 `HARNESS`，或运行 `total-recall mcp --harness <name>`。合法的值是 `vibe`、`opencode`、`codex`、`pi` 以及别名 `mistral-vibe`。`--harness` 标志优先于 `HARNESS`。

## "No sessions found"（未找到会话）

检查所选的 harness 及其[存储根目录](configuration-CN.md#存储根目录)。确认 harness 已在那里写入会话。部分会话 ID 匹配不到任何内容是错误，而不是选择另一个会话的理由。

对于 MCP，调用 `harness` 确认服务器绑定。请记住列举默认使用时间窗口；当预期有更早的会话时，使用 `all: true` 或更大的 `hours_back`。

## 根目录覆盖不生效

根目录优先级是内置默认，然后是 harness 环境变量，最后是全局 `--root PATH`。空或仅空白的环境覆盖视为未设置。非空路径按原样使用，不回退到 `$HOME`。

检查确切变量名和路径。对于 OpenCode，根目录可以是数据库文件，也可以是包含 `opencode.db` 的目录。当显式路径必须优先于环境时，使用 `--root`。

## CLI 以退出码 2 退出，消息中带有路径

会话载荷无法解析或读取。检查权限和会话 ID。不可读的载荷是错误，绝不是空会话。格式错误的 JSONL 行会被跳过，并给出指明行号的警告。

`list_sessions` 是例外：不可读的会话仍会列出，并带 `read_error` 字段以及能够读取到的计数。索引会传播读取错误，而不是创建误导性的空索引。

## LLM 工具被隐藏或拒绝缺少密钥

`chat_with_summary_llm`、`summarise_from` 和 `prior_period_summary` 需要显式启用，而且是有损的。默认构建不含 LLM 提供商。请用 `--features mercury`、`--features mistral` 或两者构建，然后配置编译内置默认提供商的密钥：Mercury 优先的构建使用 `INCEPTION_API_KEY`，仅含 Mistral 的构建使用 `MISTRAL_API_KEY`。

没有该密钥时，MCP 不会在 `tools/list` 中列出这三个工具。直接调用 CLI 命令会在任何请求之前失败。把密钥放入 MCP 注册环境，或在启动服务器的 shell 中导出它。工作目录或其父目录中的 `.env` 对支持提供商的构建也有效，但客户端控制该目录。无损日志挖掘工具不需要密钥。

CLI 的 `--provider mercury|mistral` 为三个命令选择提供商。MCP 的 `chat_with_summary_llm` 有 `provider` 字段；`summarise_from` 和 `prior_period_summary` 使用编译内置默认提供商。未知提供商或未编译进构建的提供商属于设置错误，而不是缺少密钥错误。

## "LLM provider is not compiled into this build"（LLM 提供商未编译进本构建）

使用支持提供商的发布二进制，或带该提供商从源码重建。本地日志挖掘工具在缺少它时仍然可用。

## "unknown LLM provider"（未知 LLM 提供商）

已知的 CLI 提供商是 `mercury` 和 `mistral`。`--provider` 适用于 `chat-with-summary-llm`、`summarise-from` 和 `prior-period-summary`。提供商还必须编译进构建。MCP 的 `chat_with_summary_llm` 接受自己的 `provider` 字段；另外两个 MCP 摘要工具使用编译内置默认提供商。

## `skill` 找不到 `SKILL.md`

把发布版的 `SKILL.md` 安装到 `~/.config/opencode/skills/total-recall/SKILL.md`，或将 `TOTAL_RECALL_SKILL_PATH` 设置为其绝对路径。参见[安装](installation-CN.md)。

## 搜索报告 "not indexed"（未索引）、"stale"（过期）或 "corrupt"（损坏）

搜索绝不会重建索引。请对受影响的会话或范围运行 `total-recall --harness <name> rebuild-tantivy-index` 或 MCP 的 `rebuild_tantivy_index`，然后重新搜索。`index` 和 `index_sessions` 仍是显式索引入口。

损坏或过期的索引会在搜索元数据中报告并被跳过。显式重建会替换它；如果重建报错，请检查所指的[影子根目录](configuration-CN.md#生成的文件)，不要假定旧索引仍然保留。

## 提取被截断

MCP 提取返回有界 JSON 数组。溢出时，EOF 标记指明一个包含完整所选流的 JSONL 文件。按返回的数据记录数或标记中的 `records_returned` 推进 `offset`；元数据没有 `next_offset`。

绝不要用 `head`、`tail` 或过滤器缩小响应：那可能丢弃 `--- [EOF-TRUNCATED] ---` 标记并隐藏溢出。应改为读取指明的 JSONL 文件。报告工具默认 `max_bytes: 16384`，上限 8 MiB；`max_record_bytes: 0` 保持记录原样。仅字节预算溢出不会钳制记录。CLI 提取无界，除非设置了 `--limit` 或 `--max-bytes`；提示写入 stderr。

## "even one record exceeds max_bytes"（连一条记录都超过 max_bytes）

第一条选中的记录大于显式 CLI 字节预算。提高 `--max-bytes`，或设置正的 `--max-record-bytes` 钳制。MCP 记录工具改用溢出文件，不会这样失败。

## `he_said_she_said_they_did` 的助手文本很少

`she_said` 部分只包含助手文本。思考可以通过带 `types: ["thinking"]` 的 `extract_by_type` 获取；工具结果不是助手文本。工具调用出现在 `they_did` 中，但不含其结果。

## Todo、提问或思考条目缺失

空结果可能意味着 harness 没有记录该数据。Todo 历史需要记录的 todo 更新；提问条目需要记录的问答交互。Codex 的推理在静态状态下加密，无法提取或索引。

## 限定范围的列举遗漏行

MCP 在字节上限前最多选择 200 行；CLI 的 `list --hours N` 应用相同的行上限。需要完整流时，收窄 `hours_back` 或 `directory`、提高 `max_bytes`，或使用 CLI 无界的 `list --hours 0`。

## "unrecognised field"（无法识别的字段）或 "out of range"（超出范围）

使用 MCP `tools/list` 中的字段名：窗口字段是 `hours_back`，而不是 `hour_back`。提取接受 0 到 1000 的 `limit` 和 0 到 8 MiB 的 `max_bytes`，其中 0 选择 8 MiB 默认值。报告工具要求 `max_bytes` 在 1 到 8 MiB 之间，默认 16384。提取的 `max_record_bytes` 接受 0（不钳制）或 1..=8388608。行选择器从 1 开始。
