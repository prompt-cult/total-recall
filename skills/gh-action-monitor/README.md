# gh-action-monitor

Tiny GitHub CLI poller for GitHub Actions runs and PR checks, with a Lua implementation and an optional POSIX `sh` entry point.

Canonical skill/tool contents live in [`gh-actions-monitor/`](gh-actions-monitor/).

## Why

Sometimes `gh` watch flows are not good enough operationally. The failure mode is a long blind sleep, then a stale refresh after the job finished ages ago.

`gh-actions-monitor` fixes that by polling fresh `gh` state on a short interval and returning as soon as the run or PR checks change state.

## Requirements

Required:

- `gh`
- `jq`
- LuaJIT, or `lua` for the Lua 5.1 API (LuaJIT is preferred)

Optional:

- `timeout` or `gtimeout`, only when `GH_ACTIONS_MONITOR_TIMEOUT` is set
- `tee`, when `GH_ACTIONS_MONITOR_LOG` or `GH_ACTIONS_MONITOR_LOG_DIR` is set
- `mktemp`, only when `GH_ACTIONS_MONITOR_LOG_DIR` is set without `GH_ACTIONS_MONITOR_LOG`
- `actionlint`, for local workflow validation
- `shellcheck`, for linting the POSIX wrapper

`timeout` may be absent on macOS. Coreutils provides `gtimeout`, and may also expose `timeout` through its `libexec/gnubin` directory. Check with `command -v timeout` and `command -v gtimeout`; ask for approval before installing anything.

## Layout

Bundled in [`gh-actions-monitor/`](gh-actions-monitor/):

| File | Role |
|------|------|
| [`gh-actions-monitor/SKILL.md`](gh-actions-monitor/SKILL.md) | Skill instructions for agents |
| [`gh-actions-monitor/gh-actions-monitor`](gh-actions-monitor/gh-actions-monitor) | Optional POSIX `sh` entry point |
| [`gh-actions-monitor/gh-actions-monitor.lua`](gh-actions-monitor/gh-actions-monitor.lua) | Canonical Lua polling tool |

## Install

**Codex / Claude skill install:**

```bash
mkdir -p ~/.codex/skills
git clone https://github.com/prompt-cult/gh-action-monitor.git ~/.codex/skills/gh-actions-monitor
```

From the repository root:

```sh
chmod +x gh-actions-monitor/gh-actions-monitor gh-actions-monitor/gh-actions-monitor.lua
export PATH="$PWD/gh-actions-monitor:$PATH"
```

Then invoke the wrapper directly:

```sh
gh-actions-monitor --help
```

With none of the three optional controls set, the wrapper finds LuaJIT or Lua and `exec`s the Lua tool directly. It does not invoke `timeout`, `gtimeout`, `tee`, or `mktemp`.

### Raw Lua escape hatch

The wrapper is optional. To bypass runtime detection and wrapper controls, invoke the Lua tool explicitly:

```sh
luajit gh-actions-monitor/gh-actions-monitor.lua --help
```

The executable shebang also works when the file is executable:

```sh
./gh-actions-monitor/gh-actions-monitor.lua --help
```

## Usage

### Watch one run

```sh
gh-actions-monitor run 26059219391 \
  --repo livemorecapital/livemore-pricing-engine \
  --interval 15 \
  --soft-deadline 480 \
  --timeout 1200
```

### Watch PR checks

```sh
gh-actions-monitor pr-checks 389 \
  --repo livemorecapital/livemore-pricing-engine \
  --interval 15 \
  --soft-deadline 480 \
  --timeout 1200 \
  --fail-fast
```

### Optional wrapper controls

`GH_ACTIONS_MONITOR_TIMEOUT` adds an external timeout around the complete Lua process. It is independent of the tool's own `--timeout` option and is useful when a `gh` call hangs. The selected `timeout` or `gtimeout` exit status is passed through unchanged.

```sh
GH_ACTIONS_MONITOR_TIMEOUT=1200 gh-actions-monitor run RUN_ID --repo OWNER/REPO
```

`GH_ACTIONS_MONITOR_LOG` tees combined stdout/stderr to an explicit file while preserving the Lua tool's exit status:

```sh
GH_ACTIONS_MONITOR_LOG=.tmp/logs/monitor_00.txt \
  gh-actions-monitor run RUN_ID --repo OWNER/REPO
```

`GH_ACTIONS_MONITOR_LOG_DIR` is the safe global opt-in. When `GH_ACTIONS_MONITOR_LOG` is unset, the wrapper creates the directory and uses `mktemp` to allocate a unique file for each invocation, so concurrent runs never share a writer. An explicit `GH_ACTIONS_MONITOR_LOG` takes precedence over the directory.

```sh
GH_ACTIONS_MONITOR_LOG_DIR=.tmp/logs/gh-actions-monitor \
  gh-actions-monitor run RUN_ID --repo OWNER/REPO
```

The timeout control can be combined with either logging mode. If a requested optional tool is unavailable, the wrapper exits with status `5` and a clear error instead of silently dropping the requested behavior.

### Production logging pattern

Keep logs in the gitignored `.tmp/` directory. For a global or repeated workflow, point `GH_ACTIONS_MONITOR_LOG_DIR` at a directory and let the wrapper create a unique file per invocation:

```sh
GH_ACTIONS_MONITOR_LOG_DIR=.tmp/logs/gh-actions-monitor \
  gh-actions-monitor run RUN_ID --repo OWNER/REPO --timeout 1200
```

For a deliberate per-command filename, keep using `GH_ACTIONS_MONITOR_LOG`:

```sh
mkdir -p .tmp/logs/$(date +%Y%m%d_%H%M%S)
GH_ACTIONS_MONITOR_LOG=.tmp/logs/$(date +%Y%m%d_%H%M%S)/monitor_00.txt \
  gh-actions-monitor run RUN_ID --repo OWNER/REPO --timeout 1200
```

When using a manual `tee` pipeline, enable `pipefail` so the monitor's status is not replaced by `tee`'s status.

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

Increment the suffix for each clobber file (`monitor_00.txt`, `monitor_01.txt`, and so on); never give one file two writers.

### Progressive disclosure and shell profiles

Start without global defaults and opt in per command. Before enabling a global default:

1. Check availability with `command -v` for the runtime and any optional tools you plan to use.
2. Explain the benefit and risk: an external timeout bounds hung `gh` calls but can terminate a legitimately long run; logs improve handovers but may contain repository, branch, and run metadata.
3. Ask for approval before editing a shell profile or installing a missing tool.

After approval, these zsh lines enable the wrapper on `PATH`, a 30-minute external timeout, and private per-invocation logs:

```zsh
export PATH="$HOME/.config/opencode/skills/gh-actions-monitor/gh-actions-monitor:$PATH"
export GH_ACTIONS_MONITOR_TIMEOUT=1800
export GH_ACTIONS_MONITOR_LOG_DIR="$HOME/.local/state/gh-actions-monitor"
```

The wrapper creates the log directory as needed. `GH_ACTIONS_MONITOR_LOG` remains available as a per-command override.

## Semantics

- polls on a short fixed interval
- exits early on success
- exits early on failure
- supports a soft deadline for “something looks wrong; re-check now”
- supports a hard timeout so it never waits forever

## Operating tips

See [`gh-actions-monitor/SKILL.md`](gh-actions-monitor/SKILL.md#operating-tips) for practical guidance on `actionlint`, bounded `gh` calls, stable job IDs, targeted reruns, and monitor log hygiene.

## Exit codes

Lua tool and wrapper:

- `0` success
- `2` monitored run/checks failed
- `3` soft deadline exceeded while still pending
- `4` hard timeout exceeded while still pending
- `5` tool / `gh` error, missing required runtime, or unavailable requested wrapper dependency

When an external `timeout` or `gtimeout` expires, its own status is passed through unchanged (commonly `124`).

## Validation

Validated against:

- completed CI run
- completed PR checks
- live GitHub Actions workflow that failed fast
- live GitHub Actions scheduled-task deploy that ran ~6 minutes and completed successfully
