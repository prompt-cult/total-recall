# 更新日志

## v0.2.3

本版本新增安全的全局日志 opt-in 和渐进式披露指南。Lua 轮询行为保持不变。

### 新增

- `GH_ACTIONS_MONITOR_LOG_DIR`：无需共享固定文件即可全局记录日志。未设置 `GH_ACTIONS_MONITOR_LOG` 时，包装脚本会创建目录，并使用 `mktemp` 为每次调用分配唯一文件。
- 显式规定 `GH_ACTIONS_MONITOR_LOG` 优先于 `GH_ACTIONS_MONITOR_LOG_DIR`。
- 渐进式披露文档：检查工具可用性、说明超时与日志的收益和风险，并在编辑 shell 配置或安装工具前请求批准。
- 经批准的 zsh 默认值：包装脚本路径、1800 秒外部超时，以及 `~/.local/state/gh-actions-monitor` 下的逐次调用日志。

### 范围

- 未设置 `GH_ACTIONS_MONITOR_TIMEOUT`、`GH_ACTIONS_MONITOR_LOG` 和 `GH_ACTIONS_MONITOR_LOG_DIR` 时，直接 `exec` 快速路径保持不变。
- 两种日志模式均会保留外部超时和 `tee` 日志过程中的退出状态。
- 规范 Lua 轮询逻辑保持不变；仅将其版本字符串升级为 `0.2.3`。

### 必需工具

- `gh`
- `jq`
- LuaJIT，或面向 Lua 5.1 API 的 `lua`

### 可选工具

- `timeout` 或 `gtimeout`，仅与 `GH_ACTIONS_MONITOR_TIMEOUT` 一起使用
- `tee`，与 `GH_ACTIONS_MONITOR_LOG` 或 `GH_ACTIONS_MONITOR_LOG_DIR` 一起使用
- `mktemp`，在未设置 `GH_ACTIONS_MONITOR_LOG` 时与 `GH_ACTIONS_MONITOR_LOG_DIR` 一起使用
- `actionlint`，用于验证工作流
- `shellcheck`，用于检查包装脚本

## v0.2.2

本版本新增可选的 POSIX `sh` 入口，并扩展了运维文档。Lua 轮询行为保持不变。

### 新增

- `gh-actions-monitor/gh-actions-monitor`：通过 ShellCheck 的 POSIX 包装脚本，优先使用 `luajit`，回退到 `lua`，原样转发参数并保留退出状态。
- `GH_ACTIONS_MONITOR_TIMEOUT`：显式使用 `timeout` 或 `gtimeout` 包裹整个 Lua 进程。
- `GH_ACTIONS_MONITOR_LOG`：显式使用 `tee` 记录合并后的 stdout/stderr，同时保留 Lua 工具的退出状态。
- 必需与可选依赖说明、macOS 超时工具说明、原始 Lua 逃生通道，以及使用 gitignored `.tmp/` 文件和编号 clobber 日志的生产环境日志模式。
- README 和技能文档的简体中文对应版本。

### 范围

- 未设置任何可选环境变量时，包装脚本直接 `exec` Lua 工具，不会产生 `timeout`、`gtimeout` 或 `tee` 开销。
- 规范 Lua 轮询逻辑保持不变；仅将其版本字符串升级为 `0.2.2`。
- 请求但不可用的可选包装脚本工具会以状态 `5` 失败，而不会被静默忽略。

### 必需工具

- `gh`
- `jq`
- LuaJIT，或面向 Lua 5.1 API 的 `lua`

### 可选工具

- `timeout` 或 `gtimeout`，仅与 `GH_ACTIONS_MONITOR_TIMEOUT` 一起使用
- `tee`，仅与 `GH_ACTIONS_MONITOR_LOG` 一起使用
- `actionlint`，用于验证工作流
- `shellcheck`，用于检查包装脚本
