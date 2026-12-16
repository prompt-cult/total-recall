---
name: gh-actions-monitor
description: GitHub Actions run / PR-jobs monitoring and polling. Blocking poll loop over fresh `gh` state; use when `gh --watch` is not trustworthy and you must not miss state changes.
---

# GH Actions Monitor

Use this when `gh ... --watch` is not trustworthy enough and you need a blocking poll loop that notices state changes quickly instead of sleeping through them.

## Tools

Preferred entry point:

`gh-actions-monitor/gh-actions-monitor`

Canonical implementation and raw-Lua escape hatch:

`gh-actions-monitor/gh-actions-monitor.lua`

Examples:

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

Exit codes:

- `0` success
- `2` monitored thing failed
- `3` soft deadline exceeded while still pending
- `4` hard timeout exceeded while still pending
- `5` tool or `gh` error, missing required runtime, or unavailable requested wrapper dependency

An external `timeout` or `gtimeout` passes through its own exit status, commonly `124` on expiry.

## Dependencies

Required:

- `gh`
- `jq`
- LuaJIT, or `lua` for the Lua 5.1 API (LuaJIT is preferred)

Optional:

- `timeout` or `gtimeout`, only when `GH_ACTIONS_MONITOR_TIMEOUT` is set
- `tee`, when `GH_ACTIONS_MONITOR_LOG` or `GH_ACTIONS_MONITOR_LOG_DIR` is set
- `mktemp`, only when `GH_ACTIONS_MONITOR_LOG_DIR` is set without `GH_ACTIONS_MONITOR_LOG`
- `actionlint`, for workflow validation
- `shellcheck`, for wrapper linting

The wrapper prefers `luajit`, falls back to `lua`, and otherwise exits with status `5`. With none of the three optional controls set, it `exec`s the Lua tool directly without invoking `timeout`, `gtimeout`, `tee`, or `mktemp`.

`timeout` may be absent on macOS. Coreutils provides `gtimeout`, and may expose `timeout` through `libexec/gnubin`. Check `command -v timeout` and `command -v gtimeout`; obtain approval before installing anything.

## Wrapper controls

Use an external timeout when a `gh` call may hang. This is separate from the tool's own `--timeout`:

```sh
GH_ACTIONS_MONITOR_TIMEOUT=1200 \
  gh-actions-monitor run RUN_ID --repo OWNER/REPO
```

Use built-in logging to capture combined stdout/stderr while preserving the Lua tool's exit status:

```sh
GH_ACTIONS_MONITOR_LOG=.tmp/logs/monitor_00.txt \
  gh-actions-monitor run RUN_ID --repo OWNER/REPO --timeout 1200
```

For a safe global opt-in, set `GH_ACTIONS_MONITOR_LOG_DIR`. When `GH_ACTIONS_MONITOR_LOG` is unset, the wrapper creates the directory and uses `mktemp` to allocate a unique file per invocation, so concurrent runs never share a writer. An explicit `GH_ACTIONS_MONITOR_LOG` takes precedence.

```sh
GH_ACTIONS_MONITOR_LOG_DIR=.tmp/logs/gh-actions-monitor \
  gh-actions-monitor run RUN_ID --repo OWNER/REPO --timeout 1200
```

The timeout control can be combined with either logging mode. A requested but unavailable optional tool is an error; the wrapper does not silently ignore the request.

## Progressive disclosure

Start with per-command opt-in. Before proposing global defaults, check tool availability with `command -v`, explain that external timeouts can terminate long legitimate runs and that logs may contain repository or run metadata, and ask for approval before editing a shell profile or installing anything.

After approval, the zsh defaults are:

```zsh
export PATH="$HOME/.config/opencode/skills/gh-actions-monitor/gh-actions-monitor:$PATH"
export GH_ACTIONS_MONITOR_TIMEOUT=1800
export GH_ACTIONS_MONITOR_LOG_DIR="$HOME/.local/state/gh-actions-monitor"
```

## Raw Lua escape hatch

Bypass wrapper detection and controls by invoking the canonical tool explicitly:

```sh
luajit gh-actions-monitor/gh-actions-monitor.lua run RUN_ID --repo OWNER/REPO
```

If the file is executable, this also works:

```sh
./gh-actions-monitor/gh-actions-monitor.lua run RUN_ID --repo OWNER/REPO
```

## Operating tips

- After pushing a branch or opening a PR, allow a short bounded delay before listing runs so GitHub has time to register the workflow event:

  ```sh
  sleep 5
  timeout 15 gh run list --repo OWNER/REPO --branch BRANCH --limit 4
  ```

- Wrap `gh` calls in `timeout` and capture output to a repo-local log when the result matters:

  ```sh
  timeout 30 gh run view RUN_ID --repo OWNER/REPO --json jobs \
    --jq '.jobs[] | {name, databaseId, conclusion, url}'
  ```

- Use the stable `databaseId` from `gh run view` for targeted reruns and failed-job inspection. Do not use the job number from the browser URL:

  ```sh
  gh run rerun RUN_ID --repo OWNER/REPO --job DATABASE_ID
  ```

- Validate workflow changes with `actionlint` before pushing. Custom runner labels and intentional ShellCheck findings can be ignored explicitly:

  ```sh
  actionlint \
    -ignore 'label "custom-runner-[^"]+" is unknown' \
    -ignore 'SC2046' \
    -ignore 'SC2086' \
    .github/workflows/build.yml
  ```

- Prefer one blocking monitor over repeated manual polling. Do not cancel an active run just to speed up iteration; wait for it to finish, then rerun only failed or cancelled jobs when appropriate.

- Treat separately named workflows such as Build and Pages as separate validation lanes, not duplicate builds. Record the run ID, head SHA, and monitor log path in handovers so the next session can resume without guessing.

## Logging pattern

Keep command output in the gitignored `.tmp/` directory. For repeated or global use, let the wrapper allocate a unique file per invocation:

```sh
GH_ACTIONS_MONITOR_LOG_DIR=.tmp/logs/gh-actions-monitor \
  gh-actions-monitor run RUN_ID --repo OWNER/REPO --timeout 1200
```

For a deliberate per-command filename, use `GH_ACTIONS_MONITOR_LOG`:

```sh
mkdir -p .tmp/logs/$(date +%Y%m%d_%H%M%S)
GH_ACTIONS_MONITOR_LOG=.tmp/logs/$(date +%Y%m%d_%H%M%S)/monitor_00.txt \
  gh-actions-monitor run RUN_ID --repo OWNER/REPO --timeout 1200
```

For a manual `tee` pipeline, enable `pipefail` so `tee` cannot mask the monitor's status.

zsh:

```zsh
setopt pipefail
gh-actions-monitor run RUN_ID --repo OWNER/REPO --timeout 1200 2>&1 \
  | tee .tmp/logs/monitor_00.txt
```

bash:

```bash
set -o pipefail
gh-actions-monitor run RUN_ID --repo OWNER/REPO --timeout 1200 2>&1 \
  | tee .tmp/logs/monitor_00.txt
```

Increment the suffix for each clobber file (`monitor_00.txt`, `monitor_01.txt`, and so on).
