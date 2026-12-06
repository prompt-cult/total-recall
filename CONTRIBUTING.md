# Contributing

## Read `AGENTS.md` first

[`AGENTS.md`](AGENTS.md) defines the repository workflow, commands, scope
rules, and escalation policy. It takes precedence over this guide.

## Workflow

Follow issue → branch → pull request → squash-merge to `main` → pull. Use the
branch name specified for the issue. Merge or close every branch; do not leave
work parked on an unmerged branch.

The test suite is the review for routine changes. Tag `main` only after the
checks pass.

## Release process

1. Land changes on `main` through a pull request with a standard merge.
2. Use a short-lived release-line branch when grouping fixes, usually `0.X` for
   the current line or `0.(X+1).x` while the next line is still unknown.
3. Add the CHANGELOG entry on `main` before tagging.
4. Tag tested `main` as `vX.Y.Z` and push the tag. The release workflow builds
   artifacts and creates the GitHub release from the CHANGELOG entry.
5. Tags and releases are immutable. If a release build fails, use the next patch
   tag (`vX.Y.(Z+1)`) with its CHANGELOG entry; never move or reuse a tag.
6. Install the published release and smoke-test it before calling it done.

The product version is generated from the tag at build time; do not add a
release version to `Cargo.toml`. See [`docs/rust-build-version.md`](docs/rust-build-version.md).

## Docs site

Build and check the mdBook site locally:

```bash
mdbook build
python3 docs/gen-seo.py
```

The generator adds `llms.txt`, `robots.txt`, `sitemap.xml`, `plain.txt`, and
canonical/Open Graph head meta to `_book/`. The GitHub Pages workflow runs the
same two steps, then verifies internal links. For a container preview:

```bash
docker build -t total-recall-docs .
docker run --rm -p 8080:80 total-recall-docs
```

## Checks

```bash
cargo test --locked
cargo clippy --all-targets -- -D warnings
cargo fmt --check
cargo build --release
```

Run all four before proposing a change, including documentation-only changes.
CI runs the test, Clippy, and formatting checks on Linux, macOS, and Windows.

## Storage roots

Store-backed commands resolve the selected harness's root in this order:

1. the global `--root` option;
2. the harness environment override, when non-empty;
3. the built-in default under `$HOME`.

The environment overrides are:

| Harness | Variable |
|---------|----------|
| `vibe` | `TOTAL_RECALL_VIBE_ROOT`, then `TOTAL_RECALL_MISTRAL_VIBE_ROOT` |
| `opencode` | `TOTAL_RECALL_OPENCODE_ROOT` |
| `codex` | `TOTAL_RECALL_CODEX_ROOT` |
| `pi` | `TOTAL_RECALL_PI_ROOT` |

Use a fixture or scratch copy for development and tests. For example:

```bash
total-recall --root .tmp/opencode-copy --harness opencode list
```

Do not point a development or test run at a live session store.

## Commits and repository hygiene

Use a concise Conventional Commit prefix, such as
`fix: reject unreadable rollout data`. Use `wip:` only while a feature set is
still landing.

Do not commit `*.env`, `.env`, or anything under `.tmp/`. Rollout fixtures
under `rollouts/` must be sanitised of real prompts, keys, and paths while
remaining structurally faithful to the real formats.

## Licence and conduct

Dual-licensed under `MIT OR Apache-2.0`; see
[`LICENSE-MIT`](LICENSE-MIT) and [`LICENSE-APACHE`](LICENSE-APACHE). By
contributing, you agree that your work is available under those terms.

Behaviour expectations are in [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md).
Report security issues through the private channel in
[`SECURITY.md`](SECURITY.md), not a public issue.
