---
name: opencode-db-vacuum
description: Reclaim space in and safely swap the OpenCode SQLite session store. Use this skill when the OpenCode database has grown large or you need a backup, prune, vacuum, swap, and reconciliation procedure with before-and-after counts.
---

# OpenCode DB vacuum

The OpenCode session store at `~/.local/share/opencode/opencode.db` grows as
message and part updates append full JSON snapshots to the `event` table.
Prune old events before vacuuming when the event log dominates file size.

Use the
[helper script](https://github.com/prompt-cult/total-recall/blob/main/scripts/opencode-db-vacuum.sh).
It reads its store path from `OPENCODE_DB`, defaulting to
`~/.local/share/opencode/opencode.db`.

## Cold-store requirement

The store is cold only when every OpenCode process is quit, including any agent
TUI. Run the procedure from a separate terminal. The script's `check` command
exits with status 2 if an OpenCode process is running.

## Workflow

```sh
SCRIPT=<path-to-total-recall-repo>/scripts/opencode-db-vacuum.sh

"$SCRIPT" check
"$SCRIPT" counts
"$SCRIPT" verify
"$SCRIPT" prune-events . 50
"$SCRIPT" vacuum-into "$HOME/.local/share/opencode/opencode.db.new"
"$SCRIPT" swap "$HOME/.local/share/opencode/opencode.db.new"
"$SCRIPT" counts
"$SCRIPT" verify
```

`prune-events` keeps the newest 50 events per aggregate by default. `swap`
moves the old database and its `-wal`/`-shm` files aside as
`opencode.db.pre-vacuum-<stamp>`; that timestamped copy is the rollback.

## Reconciliation

Compare the before-and-after counts:

- `integrity` is `ok` and all three `orphan_*` counts are zero;
- `sessions` is unchanged;
- `messages` and `parts` are unchanged for a cold-store swap;
- `events` changes only by the prune predicate;
- `message_bytes` and `part_bytes` are unchanged.

Use `length(CAST(data AS BLOB))` for byte counts; `length()` on `TEXT` counts
characters.

## Rollback

With OpenCode still stopped:

```sh
cd ~/.local/share/opencode
mv opencode.db opencode.db.vacuumed
mv opencode.db.pre-vacuum-<stamp> opencode.db
mv opencode.db.pre-vacuum-<stamp>-wal opencode.db-wal 2>/dev/null || true
mv opencode.db.pre-vacuum-<stamp>-shm opencode.db-shm 2>/dev/null || true
```
