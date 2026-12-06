# Build version

`total-recall` reports the release that produced the binary. The package
version is intentionally omitted from `Cargo.toml` (`publish = false`), so
there is no second release number to keep in sync.

[`build.rs`](../build.rs) generates `version.rs` in Cargo's `OUT_DIR`, and
[`src/version.rs`](../src/version.rs) includes it. The version is selected as
follows:

1. a non-empty `TOTAL_RECALL_VERSION` environment variable;
2. otherwise, `git describe --tags --always`;
3. otherwise, `0.0.0-dev` for a source archive without Git metadata.

A leading `v` is removed, so a `v0.29.0` tag reports `0.29.0`. Values containing
characters outside ASCII letters, digits, `-`, `.`, `_`, and `+` fail the build.

The generated constant supplies both `--version` and the first line of every
help form. The release workflow sets `TOTAL_RECALL_VERSION` from the tag and
verifies the compiled value before publishing artifacts. Release tags are
immutable: a failed release build is followed by the next patch tag, never by
moving or reusing the failed tag.

```bash
test "$(./target/release/total-recall --version)" = "total-recall 0.29.0"
test "$(./target/release/total-recall --help | sed -n '1p')" = "total-recall 0.29.0"
```

See [`src/version.rs`](../src/version.rs) and the
[release workflow](../.github/workflows/release.yml).
