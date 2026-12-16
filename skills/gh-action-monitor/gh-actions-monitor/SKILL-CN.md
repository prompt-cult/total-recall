---
name: gh-actions-monitor
description: GitHub Actions 运行 / PR 作业监控与轮询。基于最新 `gh` 状态的阻塞轮询循环；当 `gh --watch` 不可信且不能错过状态变化时使用。
---

# GH Actions Monitor

当 `gh ... --watch` 不够可靠，而你需要一个能快速发现状态变化的阻塞轮询循环，而不是在睡眠中错过状态变化时，使用本工具。

## 工具

首选入口：

`gh-actions-monitor/gh-actions-monitor`

规范实现和原始 Lua 逃生通道：

`gh-actions-monitor/gh-actions-monitor.lua`

示例：

```sh
gh-actions-monitor run 26059219391 \
  --repo livemorecapital/livemore-pricing-engine \
  --interval 15 \
  --soft-deadline 480 \
  --timeout 1200
```

```sh
gh-actions-monitor pr-checks 389 \
  --repo livemorecapital/livemore-pricing-engine \
  --interval 15 \
  --soft-deadline 480 \
  --timeout 1200 \
  --fail-fast
```

退出码：

- `0` 成功
- `2` 被监控对象失败
- `3` 仍处于 pending 时超过软截止时间
- `4` 仍处于 pending 时超过硬超时
- `5` 工具或 `gh` 错误、缺少所需运行时，或请求的包装脚本依赖不可用

外部 `timeout` 或 `gtimeout` 会传递其自身退出状态，超时时通常为 `124`。

## 依赖

必需：

- `gh`
- `jq`
- LuaJIT，或面向 Lua 5.1 API 的 `lua`（优先使用 LuaJIT）

可选：

- `timeout` 或 `gtimeout`，仅在设置 `GH_ACTIONS_MONITOR_TIMEOUT` 时需要
- `tee`，设置 `GH_ACTIONS_MONITOR_LOG` 或 `GH_ACTIONS_MONITOR_LOG_DIR` 时需要
- `mktemp`，仅在设置 `GH_ACTIONS_MONITOR_LOG_DIR` 且未设置 `GH_ACTIONS_MONITOR_LOG` 时需要
- `actionlint`，用于验证工作流
- `shellcheck`，用于检查包装脚本

包装脚本优先使用 `luajit`，其次使用 `lua`；两者都不存在时以状态 `5` 退出。未设置任何可选控制时，它会直接 `exec` Lua 工具，不会调用 `timeout`、`gtimeout`、`tee` 或 `mktemp`。

macOS 上可能没有 `timeout`。Coreutils 提供 `gtimeout`，也可能通过 `libexec/gnubin` 暴露 `timeout`。请检查 `command -v timeout` 和 `command -v gtimeout`；安装任何内容前必须先获得批准。

## 包装脚本控制

当某个 `gh` 调用可能卡住时，使用外部超时。这独立于工具自身的 `--timeout`：

```sh
GH_ACTIONS_MONITOR_TIMEOUT=1200 \
  gh-actions-monitor run RUN_ID --repo OWNER/REPO
```

使用内置日志捕获合并后的 stdout/stderr，同时保留 Lua 工具的退出状态：

```sh
GH_ACTIONS_MONITOR_LOG=.tmp/logs/monitor_00.txt \
  gh-actions-monitor run RUN_ID --repo OWNER/REPO --timeout 1200
```

要安全地全局 opt-in，请设置 `GH_ACTIONS_MONITOR_LOG_DIR`。未设置 `GH_ACTIONS_MONITOR_LOG` 时，包装脚本会创建目录，并使用 `mktemp` 为每次调用分配唯一文件，因此并发运行不会共用写入者。显式设置的 `GH_ACTIONS_MONITOR_LOG` 优先。

```sh
GH_ACTIONS_MONITOR_LOG_DIR=.tmp/logs/gh-actions-monitor \
  gh-actions-monitor run RUN_ID --repo OWNER/REPO --timeout 1200
```

超时控制可以与两种日志模式中的任意一种组合使用。请求的可选工具不可用属于错误；包装脚本不会静默忽略请求。

## 渐进式披露

先使用按命令 opt-in。提出全局默认值之前，请使用 `command -v` 检查工具可用性，说明外部超时可能终止合法的长运行、日志可能包含仓库或运行元数据，并在编辑 shell 配置或安装任何内容前请求批准。

获得批准后，zsh 默认值为：

```zsh
export PATH="$HOME/.config/opencode/skills/gh-actions-monitor/gh-actions-monitor:$PATH"
export GH_ACTIONS_MONITOR_TIMEOUT=1800
export GH_ACTIONS_MONITOR_LOG_DIR="$HOME/.local/state/gh-actions-monitor"
```

## 原始 Lua 逃生通道

显式调用规范工具，绕过包装脚本检测和控制：

```sh
luajit gh-actions-monitor/gh-actions-monitor.lua run RUN_ID --repo OWNER/REPO
```

文件具有可执行权限时，也可以执行：

```sh
./gh-actions-monitor/gh-actions-monitor.lua run RUN_ID --repo OWNER/REPO
```

## 运维提示

- 推送分支或打开 PR 后，在列出运行之前先进行短暂且有界的等待，让 GitHub 有时间注册工作流事件：

  ```sh
  sleep 5
  timeout 15 gh run list --repo OWNER/REPO --branch BRANCH --limit 4
  ```

- 当结果重要时，用 `timeout` 包裹 `gh` 调用，并将输出捕获到仓库本地日志：

  ```sh
  timeout 30 gh run view RUN_ID --repo OWNER/REPO --json jobs \
    --jq '.jobs[] | {name, databaseId, conclusion, url}'
  ```

- 使用 `gh run view` 返回的稳定 `databaseId` 进行定向重跑和失败作业检查。不要使用浏览器 URL 中的作业编号：

  ```sh
  gh run rerun RUN_ID --repo OWNER/REPO --job DATABASE_ID
  ```

- 推送前使用 `actionlint` 验证工作流变更。可以显式忽略自定义 runner 标签和有意的 ShellCheck 问题：

  ```sh
  actionlint \
    -ignore 'label "custom-runner-[^"]+" is unknown' \
    -ignore 'SC2046' \
    -ignore 'SC2086' \
    .github/workflows/build.yml
  ```

- 优先使用一个阻塞监控器，而不是反复手动轮询。不要为了加快迭代而取消活动运行；等待其完成，然后仅在适当时重跑失败或已取消的作业。

- 将 Build 和 Pages 等不同名称的工作流视为独立验证通道，而不是重复构建。在交接中记录运行 ID、head SHA 和监控日志路径，以便下一会话无需猜测即可继续。

## 日志模式

将命令输出保存在已加入 gitignore 的 `.tmp/` 目录中。对于重复或全局使用，让包装脚本为每次调用分配唯一文件：

```sh
GH_ACTIONS_MONITOR_LOG_DIR=.tmp/logs/gh-actions-monitor \
  gh-actions-monitor run RUN_ID --repo OWNER/REPO --timeout 1200
```

需要有意指定单命令文件名时，使用 `GH_ACTIONS_MONITOR_LOG`：

```sh
mkdir -p .tmp/logs/$(date +%Y%m%d_%H%M%S)
GH_ACTIONS_MONITOR_LOG=.tmp/logs/$(date +%Y%m%d_%H%M%S)/monitor_00.txt \
  gh-actions-monitor run RUN_ID --repo OWNER/REPO --timeout 1200
```

对于手动 `tee` 管道，请启用 `pipefail`，防止 `tee` 掩盖监控工具的状态。

zsh：

```zsh
setopt pipefail
gh-actions-monitor run RUN_ID --repo OWNER/REPO --timeout 1200 2>&1 \
  | tee .tmp/logs/monitor_00.txt
```

bash：

```bash
set -o pipefail
gh-actions-monitor run RUN_ID --repo OWNER/REPO --timeout 1200 2>&1 \
  | tee .tmp/logs/monitor_00.txt
```

每个 clobber 文件递增后缀（`monitor_00.txt`、`monitor_01.txt`，依此类推）。
