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

## Three read modes

Choose the mode by fidelity, not convenience:

| Mode | MCP tools / CLI | Fidelity and use |
|---|---|---|
| In the now | `he_said_she_said_they_did` / `he-said-she-said-they-did`, with `extract_messages` or `extract_by_type` | **Lossless.** Read the current conversation: user text, assistant text, actions, and compaction boundaries. Use extraction for verbatim records. No LLM. |
| Retrospective | `tantivy_ranked_search` / `tantivy-ranked-search`, then extraction | **Lossless.** Find where something was said across indexed history, then read the source record. Ranking selects records; it does not rewrite them. No LLM. |
| Context booting | `summarise_from`, `prior_period_summary`, `chat_with_summary_llm` / `summarise-from`, `prior-period-summary`, `chat-with-summary-llm` | **Lossy.** Optional LLM summaries compress history for orientation and can omit detail. Use a lossless tool when exact wording, evidence, or completeness matters. |

Start with the two lossless modes by default. The summary-LLM tools are
opt-in: the default build has no LLM vendor, and an MCP server exposes those
tools only when its compiled-in provider's key is configured. See
[Configuration](https://prompt-cult.github.io/total-recall/configuration.html#optional-llm-summaries)
for keys, providers, and privacy details.

### Cost and selection: report versus retrospective search

`he_said_she_said_they_did` is the **whole-session, per-call read**. It rereads
the selected session from the source on every call: mmap plus full JSONL parse
for legacy Vibe/Codex/Pi, indexed SQLite rows plus JSON parsing and
normalisation for OpenCode, or all chunk files plus parsing/replay for unified
Vibe. It then computes compaction markers and summary-cache status. Its output
cap bounds the response, not the upstream work. The profile cache is separate
and is never consulted by this report; existing summary blocks do not replace
the source read.

Use the report for a full, ordered account of one session: what participants
said, what actions occurred, and where compaction boundaries fall. Prefer
extraction when only exact records are needed.

`tantivy_ranked_search` is **read-only over existing fresh indexes**. It lists
the selected sessions, reads each index's small metadata file, and compares the
stored source stamp with the current source stamp; it does not read or parse
session payloads in order to search a fresh index. It opens each fresh index
and retrieves at most 10 hits per session, with a 200-character matched
fragment. Listing cost is harness-dependent: OpenCode uses SQLite aggregates,
while Codex, Pi, and legacy Vibe summaries can scan whole JSONL files. A broad
search is therefore not automatically cheap. Missing, stale, or corrupt indexes
are reported and skipped, never rebuilt; call `rebuild_tantivy_index` or run
`total-recall rebuild-tantivy-index` explicitly before searching them again.

Choose the report for breadth within one known session. Choose Tantivy for
targeted retrieval across indexed history, then extract the source record for
exact evidence.

## Overflow protection

MCP record tools bound every response with `max_bytes` (default 16384 for report
tools, 8 MiB for extraction; hard ceiling 8 MiB / 8,388,608 bytes). An
overflowing response keeps a parseable array prefix followed by an
`--- [EOF-TRUNCATED] ---` marker that names the
complete stream: a private mode-600 JSONL file under `$TMPDIR/total-recall/`,
pruned after 24 hours by later capped calls. Page with `offset`, advancing it
by the marker's `records_returned`. `max_record_bytes` clamps individual
records (`0` keeps them exact); byte-budget overflow alone does not clamp them.
Never pipe output through `head`, `tail`, or a filter to shrink it: that can
discard the marker and hide overflow. Extract from the overflow file with `jq`,
`rg`, or MCP `line_histogram` instead. The
[tool reference](https://prompt-cult.github.io/total-recall/tools.html#output-and-overflow)
has the complete contract.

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
total-recall --harness pi tantivy-ranked-search --query 'error handling'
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

### 三种读取模式

按所需保真度选择模式，而不是图方便：

| 模式 | MCP 工具 / CLI | 保真度与用途 |
|---|---|---|
| 当下读取 | `he_said_she_said_they_did` / `he-said-she-said-they-did`，以及 `extract_messages` 或 `extract_by_type` | **无损。** 读取当前对话：用户文本、助手文本、动作和压缩边界。逐字记录请用提取工具。不调用 LLM。 |
| 回溯检索 | `tantivy_ranked_search` / `tantivy-ranked-search`，然后提取 | **无损。** 在已索引的历史中定位某段话，再读取源记录。排序只选择记录，不改写内容。不调用 LLM。 |
| 上下文启动 | `summarise_from`、`prior_period_summary`、`chat_with_summary_llm` / `summarise-from`、`prior-period-summary`、`chat-with-summary-llm` | **有损。** 可选的 LLM 摘要压缩历史以帮助定位，可能遗漏细节。需要准确措辞、证据或完整性时，请使用无损工具。 |

默认从两种无损模式开始。摘要 LLM 工具需要显式选择启用：默认构建不含 LLM 提供商，MCP 服务器只有在其编译内置提供商的密钥已配置时才会暴露这些工具。密钥、提供商和隐私详情参见[配置](https://prompt-cult.github.io/total-recall/configuration-CN.html#可选-llm-摘要)。

### 成本与选择：报告 versus 回溯搜索

`he_said_she_said_they_did` 是**每次调用读取整个会话**。它每次从源存储重新读取所选会话：旧版 Vibe、Codex 和 Pi 使用 mmap 并完整解析 JSONL；OpenCode 通过带索引的 SQLite 查询读取行，再解析 JSON 并规范化；统一存储的 Vibe 读取所有 chunk 文件并解析、回放。随后计算压缩标记和摘要缓存状态。输出上限只限制响应，不会减少上游工作。剖析缓存是另一套机制，该报告从不使用它；已有摘要块也不能替代源读取。

需要完整、有序地了解一个会话的参与者发言、动作和压缩边界时，使用该报告。只需要精确记录时，优先用提取工具。

`tantivy_ranked_search` 是**只读地搜索已有的新鲜索引**。它列出所选会话，读取每个索引的小型元数据文件，并将构建时记录的源戳与当前源戳比较；搜索新鲜索引时不会为了检索而读取或解析会话载荷。它打开每个新鲜索引，每个会话最多取 10 个命中，并返回 200 字符的匹配片段。列举成本取决于 harness：OpenCode 使用 SQLite 聚合，而 Codex、Pi 和旧版 Vibe 的摘要可能扫描整个 JSONL 文件。因此，大范围搜索不一定便宜。缺失、过期或损坏的索引会被报告并跳过，绝不会自动重建；再次搜索前，请显式调用 `rebuild_tantivy_index` 或运行 `total-recall rebuild-tantivy-index`。

需要全面了解一个已知会话时，选择报告；需要在已索引的历史中定向检索时，选择 Tantivy，然后提取源记录作为精确证据。

### 溢出保护

MCP 记录工具用 `max_bytes` 限制每个响应（报告工具默认 16384，提取默认 8 MiB；硬上限 8 MiB / 8,388,608 字节）。溢出的响应会保留一个可解析的数组前缀，后跟 `--- [EOF-TRUNCATED] ---` 标记，指明完整流所在的位置：`$TMPDIR/total-recall/` 下一个私有的 mode-600 JSONL 文件，超过 24 小时后由后续受限调用清理。用 `offset` 分页，并按标记中的 `records_returned` 递增。`max_record_bytes` 钳制单条记录（`0` 表示保持原样）；仅字节预算溢出不会钳制记录。绝不要用 `head`、`tail` 或过滤器缩小输出：那可能丢弃标记并隐藏溢出。应改用 `jq`、`rg` 或 MCP `line_histogram` 从溢出文件中提取。完整约定参见[工具参考](https://prompt-cult.github.io/total-recall/tools-CN.html#输出与溢出)。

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
total-recall --harness pi tantivy-ranked-search --query 'error handling'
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
