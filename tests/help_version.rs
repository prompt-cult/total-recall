mod common;

use common::scratch::child_cwd;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

fn run_cli(args: &[&str]) -> String {
    let cwd = child_cwd("help_version_cli");
    let output = Command::new(env!("CARGO_BIN_EXE_total-recall"))
        .args(args)
        .current_dir(&cwd)
        .env_remove("INCEPTION_API_KEY")
        .env_remove("MISTRAL_API_KEY")
        .output()
        .expect("failed to run total-recall");
    let _ = std::fs::remove_dir_all(&cwd);
    assert!(
        output.status.success(),
        "{args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("stdout is UTF-8")
}

fn send_json(stdin: &mut std::process::ChildStdin, value: Value) {
    let line = serde_json::to_string(&value).expect("valid JSON");
    writeln!(stdin, "{line}").expect("write JSON-RPC request");
    stdin.flush().expect("flush JSON-RPC request");
}

fn read_response(reader: &mut BufReader<std::process::ChildStdout>, id: i64) -> Value {
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line).expect("read JSON-RPC response");
        assert!(read > 0, "server closed stdout before response {id}");
        let Ok(value) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if value.get("id").and_then(Value::as_i64) == Some(id) {
            return value;
        }
    }
}

#[test]
fn every_cli_help_form_starts_with_the_built_version() {
    let version = run_cli(&["--version"]);
    let version = version.trim_end();
    assert!(
        version.starts_with("total-recall "),
        "unexpected version line: {version:?}"
    );

    for args in [&["-h"][..], &["--help"][..], &["help"][..]] {
        let help = run_cli(args);
        let first = help.lines().next().unwrap_or_default();
        assert_eq!(first, version, "{args:?} must start with the built version");
        for needle in ["Usage:", "mcp", "skill"] {
            assert!(
                help.contains(needle),
                "{args:?} must retain the help page's {needle:?} text"
            );
        }
    }
}

#[test]
fn mcp_help_returns_the_same_version_and_help_text() {
    let version = run_cli(&["--version"]);
    let version = version.trim_end();
    let cwd = child_cwd("help_version_mcp");
    let mut child = Command::new(env!("CARGO_BIN_EXE_total-recall"))
        .args(["--harness", "vibe", "mcp"])
        .current_dir(&cwd)
        .env_remove("INCEPTION_API_KEY")
        .env_remove("MISTRAL_API_KEY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn MCP server");
    let mut reader = BufReader::new(child.stdout.take().expect("stdout pipe"));
    let mut stdin = child.stdin.take().expect("stdin pipe");

    send_json(
        &mut stdin,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "help-version-test", "version": "1"}
            }
        }),
    );
    let init = read_response(&mut reader, 1);
    assert!(init.get("result").is_some(), "initialize failed: {init}");
    send_json(
        &mut stdin,
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    );
    send_json(
        &mut stdin,
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    );
    let list = read_response(&mut reader, 2);
    let help_tool = list
        .pointer("/result/tools")
        .and_then(Value::as_array)
        .and_then(|tools| {
            tools
                .iter()
                .find(|tool| tool.get("name").and_then(Value::as_str) == Some("help"))
        })
        .expect("help tool is advertised");
    let description = help_tool
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        description.contains("help and version details"),
        "help tool description must name the combined contract: {description}"
    );
    send_json(
        &mut stdin,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {"name": "help", "arguments": {}}
        }),
    );
    let call = read_response(&mut reader, 3);
    let result = call.pointer("/result").expect("help result");
    assert_ne!(
        result.get("isError").and_then(Value::as_bool),
        Some(true),
        "help returned an error: {call}"
    );
    let text = result
        .pointer("/content")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect::<String>()
        })
        .expect("help text content");
    assert_eq!(
        text.lines().next().unwrap_or_default(),
        version,
        "MCP help must start with the same built version as --version"
    );
    assert!(
        text.contains("Usage:"),
        "MCP help must retain the CLI help page"
    );

    child.kill().ok();
    child.wait().ok();
    let _ = std::fs::remove_dir_all(&cwd);
}
