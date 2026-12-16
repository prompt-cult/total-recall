# Codex plugin

This directory packages total-recall as a local Codex plugin. Total-recall is a
single CLI and MCP tool with the same feature surface across OpenCode, Vibe,
Codex, and Pi; this directory only provides Codex-specific installation
metadata.

- [`plugin.json`](plugin.json) is the Agent Plugins manifest.
- [`marketplace.json`](marketplace.json) is the local marketplace catalog.

## Install from this marketplace

Put the `total-recall` binary on `PATH`, then run:

```bash
codex plugin marketplace add /path/to/total-recall/codex
codex plugin list --marketplace total-recall
codex plugin add total-recall@total-recall
```

Uninstall with:

```bash
codex plugin remove total-recall@total-recall
```

## Repository-scoped installation

For a project with a total-recall checkout, add this to `.codex/config.toml`:

```toml
[plugins."total-recall@total-recall"]
enabled = true
```

## Plugin behaviour

The plugin manifest (`plugin.json`) declares commands/extensions only — no
MCP server wiring — so it does not start `total-recall mcp` by itself. Run
`total-recall mcp --harness codex` manually for the MCP server (see the
[documentation site](https://prompt-cult.github.io/total-recall/)); the
generic CLI and MCP instructions live there too.

The manifest's `onboardingSkill` names `skills/total-recall/SKILL.md`. Keep the
referenced [skill](../skills/total-recall/SKILL.md) available to the plugin
loader; a standalone plugin package must bundle it.

Keep the manifest version aligned with the release tag and the latest
[`CHANGELOG.md`](../CHANGELOG.md) entry when tagging.
