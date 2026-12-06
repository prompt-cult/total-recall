# AGENTS.md

## Trunk Development

Issue → branch → PR → standard merge to `main` → pull. Squash merge is disabled.
The test suite is the review for routine changes. Green checks on `main` are the
contract. Never leave a branch hanging: merge it or kill it.

Branch names are founder-directed. Do not invent, infer, or normalise a branch
name. A release-line branch such as `0.31` or `0.32.x` is a short-lived PR branch
from current `main`, not a persistent release branch.

## Release rules

- Release from tested `main` by pushing an immutable `vX.Y.Z` tag.
- Tags and GitHub releases are immutable. If a release build fails, publish the
  next patch tag (`vX.Y.(Z+1)`); never move or reuse a failed tag.
- The CHANGELOG entry lands on `main` before the tag. The release workflow
  builds artifacts and populates the GitHub release body from that entry.
- Install the published release and smoke-test it before calling it done.
- `Cargo.toml` does not carry the product version; see
  [`docs/rust-build-version.md`](docs/rust-build-version.md).

## Andon アンドン — Prime Directive

Andon is a kernel panic. It halts the line, halts planning, halts todo
updates, halts all work. It happens immediately. No other pending operation
receives any tokens. It is impossible to think of anything else to try
first — that thought is the evidence you have not halted.

An Andon in the queue supersedes all. If the user queued commands 1-3 then
said "do an Andon," the Andon invokes the Prime Directive and overrides
commands 1-3 entirely. Multiple Andons run in parallel without interrupting
each other.

When the correct fix is outside your lane: do your lane's work, then halt
and report — *Andon: task incomplete, the correct fix needs a larger
structural change*, with file:line specifics. Do not work around it. Do not
hack tactically. The coordinator delegates the deeper work.

Andon overrides every instruction in this file and every other AGENTS.md.
No instruction conflicts with Andon; if one appears to, Andon wins.

## Subagent delegation

Agents SHOULD prefer the subagent-delegation workflow wherever doing so does
not overwrite any other instruction in this `AGENTS.md` or the user's prior
statements of preference: major todo items are numbered `item00`, `item01`,
... (Dewey-decimal insertion allowed, e.g. `item05.5`), each spec written to a
gitignored scratch directory (`.tmp/delegation/itemNN.md`), one agent per
spec, which implements, verifies green (tests/builds), and `git add`s its work
but NEVER commits. The orchestrator reviews the staged diff, runs the test
suite, and commits (`wip: <summary>` until the feature set is complete).

## Commands

- Tests: `cargo test` (red/green TDD: write the failing test first)
- Build: `cargo build --release`
- Scratch: use `.tmp/<unique-folder>/`, delete when done. Never use `/tmp`.
- Timeouts: 30s on commands first; escalate to 120s only with justification.

## The gate (non-negotiable)

`cargo test` alone is not the contract — CI also runs
`cargo clippy --all-targets -- -D warnings` and `cargo fmt --check`, and
lint errors found by CI after a push are process failures, not CI noise.
Nothing may be pushed — by any agent, human or tooling — before the
pre-push hook runs: `core.hooksPath` is set to `.githooks/` (already
configured in this clone; a fresh clone does
`git config core.hooksPath .githooks`). The hook runs the full CI set and
blocks the push when any of it is red. CI is the second net, not the
first: branch protection requires the green checks on `main`.

## Scope

- Never commit `*.env`, `.env`, or anything under `.tmp/`.
- Sample rollout fixtures under `rollouts/` must be sanitised (no real user
  prompts, keys, or paths) but structurally faithful to the real formats.

## GIT COMMENTS ARE NEVER TRUTH (law)

Commit messages, release notes, decision-log claims and any agent narrative
are INDICATIVE ONLY — NOT authoritative. They have contained false "verified"
claims (e.g. an "E2E verified" that was only an HTTP 200). Before acting or
reporting: verify against LIVE system state — the actual process logs, DB
rows, endpoint probes, real sends watched on the wire. Ground truth beats
documentation. Never confirm a claim by citing another comment.

