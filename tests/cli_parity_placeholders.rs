//! Failing placeholders that record the intended CLI/MCP parity contract
//! from GH #135. The `extract-messages` and `line-histogram` CLI subcommands
//! and the shared selector set (`--directory`, `--sessions`, `--hours`,
//! `--session` on every read command) are `todo!()` stubs in `src/main.rs`
//! until the parity work lands after the read-pipeline rewrite.
//!
//! The non-ignored tests below pin the placeholder surface itself (the
//! subcommands exist and accept the shared selectors) and must stay green.
//! The `#[ignore]`-marked tests state the intended end-state contract and are
//! expected to fail if unignored today — they are the failing contract
//! record, not documentation of working behaviour.

mod common;

#[allow(dead_code, unused_imports)]
mod cli {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/main.rs"));
}

use clap::Parser;
use cli::Cli;

/// Active: the placeholder subcommands parse, and `extract-messages` accepts
/// the shared selector set the parity work will declare once, inherited by
/// every read command.
#[test]
fn placeholder_subcommands_parse_with_shared_selectors() {
    let parsed = Cli::try_parse_from([
        "bin",
        "extract-messages",
        "--directory",
        "/repo",
        "--sessions",
        "ses_abc",
        "--hours",
        "24",
    ]);
    assert!(
        parsed.is_ok(),
        "extract-messages must accept the shared selector placeholders: {}",
        parsed.err().map(|e| e.to_string()).unwrap_or_default()
    );

    let parsed = Cli::try_parse_from(["bin", "line-histogram", "rollout.jsonl"]);
    assert!(
        parsed.is_ok(),
        "line-histogram must accept a file path placeholder: {}",
        parsed.err().map(|e| e.to_string()).unwrap_or_default()
    );
}

/// Active: `--session` and `--sessions` are mutually exclusive, mirroring
/// the existing `index` contract the shared selector set must keep.
#[test]
fn placeholder_selectors_keep_session_sessions_exclusive() {
    let parsed = Cli::try_parse_from([
        "bin",
        "extract-messages",
        "--session",
        "a",
        "--sessions",
        "b",
    ]);
    assert!(
        parsed.is_err(),
        "--session and --sessions must not combine on the placeholder"
    );
}

/// Failing contract (GH #135): `extract-messages` on the CLI must run and
/// emit the same normalized message record stream as the MCP
/// `extract_messages` tool. Today the subcommand is a `todo!()` placeholder, so
/// the child exits non-zero and this test fails if unignored.
#[test]
#[ignore = "GH #135 parity placeholder: expected to fail until the parity work lands after the read-pipeline rewrite"]
fn extract_messages_cli_matches_mcp_record_stream() {
    let cwd = common::scratch::child_cwd("gh135_extract_messages");
    let store = common::scratch::scratch("gh135_extract_messages_store");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_total-recall"))
        .args([
            "--harness",
            "opencode",
            "--root",
            store.to_str().unwrap(),
            "extract-messages",
        ])
        .current_dir(&cwd)
        .env_remove("INCEPTION_API_KEY")
        .env_remove("MISTRAL_API_KEY")
        .output()
        .expect("run the placeholder binary");
    assert!(
        output.status.success(),
        "GH #135: extract-messages must succeed once implemented; today it todo!()s: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("\"type\":\"message\"") || stdout.contains("type=message"),
        "GH #135: CLI extract-messages must emit the MCP record stream: {stdout}"
    );
}

/// Failing contract (GH #135): every read subcommand must accept the one
/// shared selector set (`--directory`, `--sessions`, `--hours`, `--session`).
/// Today `list` and friends lack `--directory`/`--sessions`, so this fails.
#[test]
#[ignore = "GH #135 parity placeholder: expected to fail until the shared selector set is declared once and inherited"]
fn every_read_subcommand_accepts_the_shared_selector_set() {
    for args in [
        vec!["bin", "list", "--directory", "/repo"],
        vec!["bin", "profile", "--sessions", "ses_abc"],
        vec!["bin", "extract-by-type", "--type", "user", "--hours", "24"],
        vec!["bin", "he-said-she-said-they-did", "--session", "ses_abc"],
    ] {
        assert!(
            Cli::try_parse_from(args.clone()).is_ok(),
            "GH #135: {args:?} must parse once the shared selectors are inherited"
        );
    }
}

/// Failing contract (GH #135): `line-histogram` on the CLI must mirror the
/// MCP `line_histogram` tool (histogram by default, line ranges on request)
/// over a named file. Today the subcommand is a `todo!()` placeholder, so the
/// child exits non-zero and this test fails if unignored.
#[test]
#[ignore = "GH #135 parity placeholder: expected to fail until the CLI line-histogram is implemented after the read-pipeline rewrite"]
fn line_histogram_cli_mirrors_mcp_tool() {
    let dir = common::scratch::scratch("gh135_line_histogram");
    let file = dir.join("rollout.jsonl");
    std::fs::write(&file, "{\"a\":1}\n{\"a\":2}\n").unwrap();
    let cwd = common::scratch::child_cwd("gh135_line_histogram_run");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_total-recall"))
        .arg("line-histogram")
        .arg(&file)
        .current_dir(&cwd)
        .env_remove("INCEPTION_API_KEY")
        .env_remove("MISTRAL_API_KEY")
        .output()
        .expect("run the placeholder binary");
    assert!(
        output.status.success(),
        "GH #135: line-histogram must succeed once implemented; today it todo!()s: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("line") || stdout.contains("histogram") || !stdout.trim().is_empty(),
        "GH #135: CLI line-histogram must emit the histogram table: {stdout}"
    );
}
