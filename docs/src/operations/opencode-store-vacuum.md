# OpenCode store vacuum

The safe prune/vacuum/swap procedure is implemented by
[`scripts/opencode-db-vacuum.sh`](https://github.com/prompt-cult/total-recall/blob/main/scripts/opencode-db-vacuum.sh),
with subcommands `check`, `counts`, `backup`, `vacuum-into`, `prune-events`,
`swap`, and `verify`. Its store path comes from `OPENCODE_DB`, defaulting to
`$HOME/.local/share/opencode/opencode.db`.
