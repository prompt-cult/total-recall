# Compile the release version into Rust without maintaining it in `Cargo.toml`

A released binary should report the release that produced it. A Cargo package
version serves a different purpose: dependency resolution and registry
publication. Keeping the product release number in both places creates a manual
synchronisation step, and the first forgotten bump ships a binary that reports
the wrong release.

Cargo only requires the package `name`. A package that is not published to a
registry can omit `version` and set `publish = false`:

```toml
[package]
name = "example"
publish = false
```

The binary version then comes from build-time input. Rewriting a tracked source
file during release is brittle: the rewrite tool couples itself to formatting,
can conflict with parallel builds, and makes the released tree dirty. A build
script instead writes a small Rust source file into Cargo's `OUT_DIR`, and the
crate includes that generated file:

```rust
// build.rs
use std::{env, fs, path::PathBuf, process::Command};

fn git_output(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn normalise(value: &str) -> String {
    let value = value.trim();
    let version = value.strip_prefix('v').unwrap_or(value);
    assert!(!version.is_empty(), "build version must not be empty");
    assert!(
        version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '+')),
        "build version contains unsupported characters: {value:?}"
    );
    version.to_string()
}

fn track_git_state() {
    let Some(git_dir) = git_output(&["rev-parse", "--absolute-git-dir"]) else {
        return;
    };
    let git_dir = std::path::PathBuf::from(git_dir);
    for path in ["HEAD", "packed-refs", "refs/heads", "refs/tags"] {
        let path = git_dir.join(path);
        if path.exists() {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=EXAMPLE_VERSION");
    println!("cargo:rerun-if-changed=build.rs");

    let explicit = env::var("EXAMPLE_VERSION").ok();
    let version = if let Some(value) = explicit.filter(|value| !value.trim().is_empty()) {
        normalise(&value)
    } else {
        track_git_state();
        git_output(&["describe", "--tags", "--always"])
            .map(|value| normalise(&value))
            .unwrap_or_else(|| "0.0.0-dev".to_string())
    };

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR is set by Cargo"));
    fs::write(
        out_dir.join("version.rs"),
        format!("pub const VERSION: &str = {version:?};\n"),
    )
    .expect("write generated version source");
}
```

```rust
// src/version.rs
include!(concat!(env!("OUT_DIR"), "/version.rs"));
```

The release automation supplies the tag explicitly, so every release artifact
reports the same value regardless of checkout depth or Git configuration:

```yaml
env:
  EXAMPLE_VERSION: ${{ github.ref_name }}
```

The build script removes the conventional `v` prefix, yielding `0.1.2` from
`v0.1.2`. The CLI uses that one constant for `--version` and for the first line
of every help form:

```rust
#[command(name = "example", version = crate::VERSION)]
#[command(help_template = "{name} {version}\n\n{about-with-newline}\n\n{usage-heading} {usage}\n\n{all-args}{after-help}")]
```

Development builds fall back to `git describe --tags --always`, so a local
binary identifies the nearest tag or commit. A source archive without Git
metadata reports `0.0.0-dev` rather than inventing a release number.

The release job should verify the compiled value instead of trusting the
workflow input:

```bash
test "$(./target/release/example --version)" = "example 0.1.2"
test "$(./target/release/example --help | sed -n '1p')" = "example 0.1.2"
```

This keeps release versioning out of `Cargo.toml`, makes the binary
self-identifying, and turns a missed manual bump into a failing build rather
than a misleading artifact.

If the crate is published to crates.io, keep its Cargo package version as the
registry identity and make this build metadata binary-only. The omitted-version
form is for repositories that ship executables and deliberately disable
registry publication.
