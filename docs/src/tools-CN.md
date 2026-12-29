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
| `profile_session` | 计数、时间戳、事件和会话级模型。 | `profile` |
| `extract_messages` | 提取规范化消息。 | `extract-messages` |
| `extract_user_messages` | 逐字提取用户消息。 | `user-messages` |
| `extract_by_type` | 提取选定的消息与派生条目类型。 | `extract-by-type` |
| `search` | 无损回溯检索：通过列式读取管道搜索会话的内容与思考，再提取源记录。 | `search` |
| `fast_check` | 无损快速预过滤：对存储做时间有界的精确字面量扫描，不需要索引或提取。 | `fast-check` |
| `summary_cache` | 检查缓存的摘要块与未摘要的尾部，不调用 LLM。 | `summary-cache` |
| `summarise_from` | 有损上下文启动：从第一个未摘要的消息 ID 开始摘要。需显式启用的 LLM 工具。 | `summarise-from` |
| `chat` | 有损上下文启动：调用一次摘要 LLM 来检查密钥并聊天。需显式启用的 LLM 工具。 | `chat` |
| `cache_delete_latest` | 删除最新的摘要缓存块，不调用 LLM。 | `cache-delete-latest` |
| `he_said_she_said_they_did` | 无损当下读取：用户文本、助手文本、动作和压缩边界。 | `he-said-she-said-they-did` |
| `prior_period_summary` | 有损上下文启动：摘要上一周期并为下一个会话定位。需显式启用的 LLM 工具。 | `prior-period-summary` |
| `line_histogram` | 剖析文件的行大小或提取一个行区间。 | `line-histogram` |
| `transfer_ticket` | 在会话之间转让或认领一张工单（共享工单存储）。 | `transfer-ticket` |

### CLI/MCP 对等性与有意的不对称

MCP 工具与 CLI 命令是同一套工具面；上表是权威映射。有两处不对称是有意为之，并在此指名而非静默丢弃：CLI 的 `mcp` 子命令用于启动服务器（没有 `mcp` 工具——服务器本身就是工具面），MCP 的 `harness` 工具以 `harness: <名字>` 报告所绑定的 harness（CLI 没有 `harness` 命令；绑定来自 `--harness` 标志或 `HARNESS` 环境变量）。除此之外，每个 CLI 命令都映射到一个 MCP 工具并可反向映射。

`extract-messages` 是面向存储的命令，使用全局 `--harness` 和 `--session` 选项，
也接受 `--full`、`--limit`、`--offset`、`--max-bytes` 和 `--max-record-bytes` 等提取边界。
`line-histogram` 处理文件，不需要 harness：

```bash
total-recall --harness codex --session <id> extract-messages
total-recall line-histogram dump.txt --mode extract --line 42
```

## 三种读取模式

按保真度选择模式：

| 模式 | 工具 | 保真度与用途 |
|---|---|---|
| **当下读取** | `he_said_she_said_they_did`；逐字记录使用 `extract_messages` 或 `extract_by_type` | **无损。** 读取当前对话：用户文本、助手文本、动作和压缩边界。不调用 LLM。 |
| **回溯检索** | `search`，然后提取；`fast_check` 用于精确字面量预过滤 | **无损。** 在会话历史中定位某段话，再读取源记录。`fast_check` 不需要索引或提取即可找到命中。搜索排序只选择记录，不改写内容。不调用 LLM。 |
| **上下文启动** | `summarise_from`、`prior_period_summary`、`chat` | **有损。** 可选的 LLM 摘要压缩历史以帮助定位，可能遗漏细节。需要准确措辞、证据或完整性时，请使用无损工具。 |

CLI 等价命令为 `he-said-she-said-they-did`、`search`、
`summarise-from`、`prior-period-summary` 和 `chat`。默认从两种无损模式开始；摘要 LLM 工具需要显式启用。`summary_cache` 和 `cache_delete_latest` 无需 LLM 也可使用，因为它们只在本地检查或修改缓存摘要。

## 选择会话与时间窗口

部分 `session_id` 会选择最近匹配的会话。省略或留空 ID 时，会话级 MCP 工具会选择最近的会话。CLI 接受 `--session <id>`；搜索也接受可重复的 `--sessions <id>`。

MCP 列举总是使用自身的窗口。搜索在 `session_id` 省略或为空时使用自身的窗口。`hours_back: 0` 表示该工具的默认窗口，而不是整个存储。要覆盖整个 MCP 存储，使用 `all: true`；它不能与非零的 `hours_back` 组合。`directory` 按会话目录的不区分大小写的字面子串过滤。

| 操作 | MCP 默认 | CLI 默认 | 整个存储 |
|---|---|---|
| 列举 | 240 小时 | `--hours 0`：无界 | MCP `all: true`；CLI `--hours 0` |
| 搜索 | 48 小时 | `--hours 48` | MCP `all: true`；CLI `--hours 0` |
| 上一周期卷表 | 24 小时 | 24 小时 | 不可配置 |

MCP 列举在应用响应字节预算前最多选择 200 行。列表的文本头报告 `window_count`、所示的确切行范围及其 `next_offset` 续页（#140：`list_sessions` 提供真实的 `offset`/`limit` 分页参数）。

## 提取

`extract_by_type` 接受 `user`、`assistant`、`tool`、`thinking`、`todo`、`compaction`、`questions` 和 `model_change` 的任意组合；空选择或 `all` 选择所有类型。注入的合成用户记录会被跳过，除非设置了 `include_injected: true` 或 `--include-injected`。

`list_sessions` 的行和 `profile_session` 的元数据在 harness 记录了会话级模型时携带 `model: {id, providerID, variant}`。这是一个便利/默认值，并非声称每条消息都使用该模型。来自 `extract_messages` 和 `extract_by_type` 的助手记录只在它们自己的 harness 记录包含身份信息时才携带 `model`；缺失的成员（如 `variant`）为 `null`。消息身份绝不会从会话模型推断。

对紧凑的显式模型变更流，使用带 `types: ["model_change"]` 的 `extract_by_type`（CLI：`--type model_change`）。记录携带 `model`，并且在 harness 记录时携带 `previous`。OpenCode 读取 `model-switched` 行，Pi 读取 `model_change` 事件，Codex 报告 `turn_context` 模型记录之间的变更。

`extract_messages` 和 `extract_by_type` 默认从最后一个压缩点开始读取。穿透整个会话，请传 `full: true` 或 `--full`。用户消息提取和 `he_said_she_said_they_did` 总是读取完整会话。

MCP 提取默认返回最近 100 条记录，`limit` 上限为 1000。其默认字节预算为 8 MiB 上限；报告工具的默认值则是 16384 字节。每个带窗口的输出都是文本，头部写明确切范围——`records {start}..{end} of {total}`——以及续页 `next_offset: {end}`（或 `next_offset: none — fully covered`）。`offset` 从 0 开始；省略它表示最近一页，或从 0 开始并用 `offset = next_offset` 续页（#149：续页始终是显式的）。

CLI 提取无界，除非提供了 `--limit` 或 `--max-bytes`。`--max-record-bytes` 独立钳制每条记录。提示与截断信息写入 stderr，因此 stdout 保持为数据流。

要获得精确的工具输入与结果，使用 `max_record_bytes: 0` 或 `--max-record-bytes 0`。正的钳制会截断 `content` 和 `thinking`；`extract_by_type` 在记录超过钳制时改为发出标记为 `_truncated: true` 的合法 JSON 预览。

## 输出与溢出

每个工具的主输出都是文本（法规 4-5）：每个工具选择自己最直观的格式——`list_sessions` 用 markdown 项目符号列表，提取工具用分隔的 `--- #N [角色] 时间 ---` / `--- #N type=… 时间=… ---` 视图，`search` 用命中项目符号，摘要工具用命名节。MCP 通道通过标准 crate 对文本做 JSON 转义（法规 4）；没有记录数组信封，也没有 JSONL 汇。

| 控制 | 约定 |
|---|---|
| `max_bytes` | 报告工具默认 **16384** 字节，提取默认 **8 MiB**；接受 1 到硬上限 **8 MiB（8,388,608 字节）**。提取还接受 0 表示其默认值；更大的值会被拒绝，绝不无界。 |
| `max_record_bytes` | 单条记录的提取钳制；**0** 关闭钳制并保留精确的工具输入/结果。正值接受 1..=8388608 字节。被钳制的记录总是携带其 `sid://` 指针（法规 3）。 |
| `offset`/`limit` | 真实分页；头部写明 `records start..end of total` 与 `next_offset`（或 `none — fully covered`）。`list_sessions` 也接受 `offset`/`limit`。 |
| 溢出文件 | **`$TMPDIR/total-recall/`** 下 mode-600 纯文本 **`.txt`**，携带完整输出；超过 **24 小时** 后由后续受限调用清除。发布是失败关闭的：写失败是错误，绝不会发出指向不存在文件的标记（#148）。 |

当文本超过 `max_bytes` 时，响应是按行边界切割的文本，后跟 `--- [EOF-TRUNCATED] ---` 标记，带有指向完整文件的 `file://` 指针和 `next_offset`（未返回的首行完整报告行号）。用 MCP `line_histogram`（`mode=extract, start=next_offset`）从文件续读。

**绝不要用 `head`、`tail` 或过滤器管道缩小输出**。那可能丢弃 `--- [EOF-TRUNCATED] ---` 标记并隐藏溢出。应改为用 `max_bytes` 限制调用，用 `offset`/`next_offset` 分页，并对溢出文件运行 `rg`/`line_histogram`——它始终包含完整流。CLI 输出同样：设置 `--max-bytes` 时截断提示写入 stderr，stdout 保持数据流。

CLI 输出与 MCP 工具提供的文本相同：

| 命令 | 输出 | 选项 |
|---|---|---|
| `list` | Markdown 项目符号列表 | `--hours`、`--max-bytes` |
| `profile` | Markdown 卡片 | `--max-bytes` |
| `user-messages` | 分隔文本视图 | `--limit`、`--offset`、`--max-bytes`、`--max-record-bytes` |
| `extract-by-type` | 分隔文本视图 | 同上 |
| `he-said-she-said-they-did` | 文本报告 | `--max-bytes` |
| `fast-check` | 头部 + 命中项目符号 + 尾部 | `--literal`、`--hours`、`--max-bytes` |

## 搜索

搜索覆盖消息内容和可读思考。Codex 对推理进行静态加密，因此这些内容不可用。查询按空白和标点切词，并不区分大小写地匹配；每个被搜索的会话最多返回 10 个命中，按词频得分合并。

没有需要构建或刷新的索引：每个所选会话都会经过其各 harness 的列式中间产物读取——时钟检查在 parquet 新鲜时复用它，在源已更新时整体重建——无法读取的会话会在搜索元数据的 `unreadable` 列表中指名，绝不会当作空历史处理。

回溯读取时，用 `search` 找到候选源记录，再用 `extract_messages` 或 `extract_by_type` 逐字读取。搜索是无损的选择步骤，不是有损摘要。

`fast_check` 是未索引或活跃会话的伴随工具：对存储做时间有界的精确字面量扫描（区分大小写、无正则），不需要索引也不需要提取。它与 CLI 的 `fast-check` 命令提供相同的文本——头部（literal、window、cutoff、harness）、每个命中一行 `- timestamp | session_id | message_id | excerpt`，以及 `# fast-check — hits … | elapsed_s …` 尾部——并遵循下面同样的溢出约定。`hours: 0`（或省略）表示无界；1 及以上将扫描限定为最近 N 小时。

中间产物和缓存是可丢弃的。它们的位置列在[配置](configuration-CN.md#生成的文件)。

## 可选摘要

`summarise_from`、`prior_period_summary` 和 `chat` 是三个有损、由 LLM 支持的读取工具。它们需要显式启用：默认构建不编译任何 LLM 提供商，MCP 在其编译内置默认提供商的密钥配置好之前，不会在 `tools/list` 中列出这三个工具。无损工具清单保持不变。

使用 `--features groq`、`--features mistral`、`--features ollama` 或它们之间的组合来编译提供商。在 Groq 优先的构建中，`GROQ_API_KEY` 会启用 MCP 发现；在仅含 Mistral 的构建中，则由 `MISTRAL_API_KEY` 启用；在仅含 Ollama 的构建中，则由 `OLLAMA_API_KEY` 启用。无提供商的构建不会暴露这三个工具。CLI 命令仍列在帮助中，但在提供商未知、未编译或缺少/密钥为空时，会在任何请求之前失败。

密钥可以来自进程环境、MCP 注册的环境块，或工作目录及其父目录中的 `.env`。CLI 的全局 `--provider groq|mistral|ollama` 为三个命令选择提供商。`chat` 还接受 MCP 的 `provider` 参数；`summarise_from` 和 `prior_period_summary` 使用编译内置默认提供商。未配置提供商或密钥时不会发出外部请求。

在 `summarise_from` 之前运行 `summary_cache`；`from_id` 必须等于尾部第一个未摘要消息 ID。两者都通过列式管道读取，且摘要账本仅在会话源时钟被账本写入时钟覆盖时有效——过期的账本视为不存在，覆盖范围从 ID 1 重新开始。`summarise_from` 将切片按大小切块（每块一次 LLM 调用、一条仅追加的块记录，超限切片自动分块而非报错卡死），每个块记录、页脚和账本行都会同时给出两组数字：原始切片的字符数/预估词元，以及实际发送的提示字节数/词元，外加生效的截断策略（`tool->500B, text->1500B, thinking dropped`）。`cache_delete_latest` 在本地回滚一个已缓存块，不是 LLM 调用。

`prior_period_summary` 覆盖自上一个压缩边界以来的工作，没有边界时覆盖整个会话。它包含最近的卷、可用的计划/todo 信息、提交和定位摘要。它不会推断进行中的工作或下一步。它的提示是字节有界的；当丢弃更早的上下文时，元数据会报告丢弃的字节数和消息数。

Todo 历史派生自每种 harness 上记录下来的 todo 更新。没有记录更新的会话就没有可报告的 todo 历史。

## 参数

使用 MCP 的 `tools/list` 查看提供的 schema，使用 `total-recall --help` 或 `total-recall <command> --help` 查看 CLI 参数。全局 `--root PATH` 为两种界面选择存储；参见[配置](configuration-CN.md#存储根目录)。未知的 MCP 字段和超出范围的数值会按名称拒绝。报告工具默认 `max_bytes: 16384`；提取默认为 8 MiB 上限。
