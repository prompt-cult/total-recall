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

fn normalise_version(value: &str) -> String {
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
    let git_dir = PathBuf::from(git_dir);
    for path in ["HEAD", "packed-refs", "refs/heads", "refs/tags"] {
        let path = git_dir.join(path);
        if path.exists() {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=TOTAL_RECALL_VERSION");
    println!("cargo:rerun-if-changed=build.rs");

    #[cfg(windows)]
    {
        let resource = PathBuf::from("windows/installer/total-recall.rc");
        println!("cargo:rerun-if-changed={}", resource.display());
        println!("cargo:rerun-if-changed=windows/installer/total-recall.ico");
        embed_resource::compile(&resource, embed_resource::NONE)
            .manifest_required()
            .unwrap_or_else(|error| {
                panic!(
                    "failed to compile required Windows resource {}: {error}",
                    resource.display()
                )
            });
    }

    let explicit = env::var("TOTAL_RECALL_VERSION").ok();
    let version = if let Some(value) = explicit.filter(|value| !value.trim().is_empty()) {
        normalise_version(&value)
    } else {
        track_git_state();
        git_output(&["describe", "--tags", "--always"])
            .map(|value| normalise_version(&value))
            .unwrap_or_else(|| "0.0.0-dev".to_string())
    };

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR is set by Cargo"));
    fs::write(
        out_dir.join("version.rs"),
        format!("pub const VERSION: &str = {version:?};\n"),
    )
    .expect("write generated version source");
}
