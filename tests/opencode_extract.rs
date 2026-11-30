mod common;

use std::io::{BufRead, Write};
use std::path::PathBuf;

use common::opencode_fixture::{
    SESSION, create_fixture, expected_current_content, legacy_input, native_input,
};
use common::scratch::{child_cwd, scratch};

fn spawn_mcp(
    db: &std::path::Path,
) -> (
    std::process::Child,
    std::io::BufReader<std::process::ChildStdout>,
    std::process::ChildStdin,
    PathBuf,
) {
    let cwd = child_cwd("opencode-extract");
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_total-recall"))
        .args(["--harness", "opencode", "mcp"])
        .current_dir(&cwd)
        .env("TOTAL_RECALL_OPENCODE_ROOT", db)
        .env("TOTAL_RECALL_SANDBOX", "1")
        .env_remove("INCEPTION_API_KEY")
        .env_remove("MISTRAL_API_KEY")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn opencode mcp");
    let stdout = child.stdout.take().unwrap();
    let stdin = child.stdin.take().unwrap();
    (child, std::io::BufReader::new(stdout), stdin, cwd)
}

fn reap(child: &mut std::process::Child, cwd: &PathBuf) {
    child.kill().ok();
    child.wait().ok();
    let _ = std::fs::remove_dir_all(cwd);
}

fn send(stdin: &mut std::process::ChildStdin, value: &serde_json::Value) {
    writeln!(stdin, "{}", serde_json::to_string(value).unwrap()).unwrap();
    stdin.flush().unwrap();
}

fn read_id(
    reader: &mut std::io::BufReader<std::process::ChildStdout>,
    id: i64,
) -> serde_json::Value {
    let mut line = String::new();
    loop {
        line.clear();
        assert!(
            reader.read_line(&mut line).unwrap() > 0,
            "server closed stdout before id {id}"
        );
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(line.trim())
            && value.get("id").and_then(|v| v.as_i64()) == Some(id)
        {
            return value;
        }
    }
}

fn init(
    reader: &mut std::io::BufReader<std::process::ChildStdout>,
    stdin: &mut std::process::ChildStdin,
) {
    send(
        stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"issue99","version":"1"}}}),
    );
    assert!(read_id(reader, 1).get("result").is_some());
    send(
        stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    );
}

fn call_tool(
    reader: &mut std::io::BufReader<std::process::ChildStdout>,
    stdin: &mut std::process::ChildStdin,
    id: i64,
    name: &str,
    arguments: serde_json::Value,
) -> serde_json::Value {
    send(
        stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":arguments}}),
    );
    read_id(reader, id)
}

fn result_text(response: &serde_json::Value) -> String {
    assert!(
        response
            .pointer("/result/isError")
            .and_then(|v| v.as_bool())
            != Some(true),
        "tool error: {response}"
    );
    response
        .pointer("/result/content")
        .and_then(|v| v.as_array())
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|block| block.get("text").and_then(|v| v.as_str()))
                .collect()
        })
        .expect("text result")
}

fn records(text: &str) -> Vec<serde_json::Value> {
    serde_json::from_str::<serde_json::Value>(text)
        .expect("bare record array")
        .as_array()
        .expect("record array")
        .to_vec()
}

fn overflow_path(text: &str) -> PathBuf {
    assert!(text.contains("--- [EOF-TRUNCATED] ---"), "{text}");
    PathBuf::from(
        text.lines()
            .find(|line| line.starts_with("full_report: "))
            .expect("overflow path")
            .trim_start_matches("full_report: ")
            .trim(),
    )
}

fn assert_current_tool(record: &serde_json::Value) {
    assert_eq!(record["content"], expected_current_content(), "{record}");
    assert_eq!(record["tool_call_input"], native_input(), "{record}");
    assert_eq!(record["tool_call_name"], "bash", "{record}");
    assert!(record.get("tool_calls_summary").is_none(), "{record}");
}

#[test]
fn mcp_extract_messages_and_by_type_preserve_current_opencode_tool_payload() {
    let root = scratch("issue99_mcp");
    let db = root.join("opencode.db");
    create_fixture(&db);
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&db);
    init(&mut reader, &mut stdin);

    let messages = result_text(&call_tool(
        &mut reader,
        &mut stdin,
        2,
        "extract_messages",
        serde_json::json!({
            "session_id": SESSION,
            "full": true,
            "offset": 0,
            "limit": 100,
            "max_record_bytes": 0
        }),
    ));
    let messages = records(&messages);
    for message in &messages {
        assert!(message.get("tool_calls_summary").is_none(), "{message}");
    }
    let assistant_call = messages
        .iter()
        .find(|message| {
            message["type"] == "message"
                && message["role"] == "assistant"
                && message["tool_calls"]
                    .as_array()
                    .is_some_and(|calls| !calls.is_empty())
        })
        .expect("assistant call identity in extract_messages");
    assert!(
        assistant_call["tool_calls"][0]
            .as_str()
            .is_some_and(|call| call.starts_with("bash:")),
        "{assistant_call}"
    );
    let current = messages
        .iter()
        .find(|message| message["type"] == "message" && message["role"] == "tool")
        .expect("current tool message");
    assert_eq!(current["content"], expected_current_content(), "{current}");
    assert_eq!(current["tool_call_input"], native_input(), "{current}");
    let legacy = messages
        .iter()
        .filter(|message| message["type"] == "message" && message["role"] == "tool")
        .nth(1)
        .expect("legacy tool message");
    assert_eq!(legacy["content"], "legacy ok");
    assert_eq!(legacy["tool_call_input"], legacy_input());

    let entries = result_text(&call_tool(
        &mut reader,
        &mut stdin,
        3,
        "extract_by_type",
        serde_json::json!({
            "session_id": SESSION,
            "full": true,
            "types": ["tool"],
            "offset": 0,
            "limit": 100,
            "max_record_bytes": 0
        }),
    ));
    let entries = records(&entries);
    let tool_entries: Vec<_> = entries
        .iter()
        .filter(|entry| entry["type"] == "entry" && entry["entry_type"] == "tool")
        .collect();
    assert_eq!(tool_entries.len(), 2, "{entries:?}");
    assert_current_tool(&tool_entries[0]["record"]);
    assert_eq!(tool_entries[1]["record"]["content"], "legacy ok");
    assert_eq!(tool_entries[1]["record"]["tool_call_input"], legacy_input());
    reap(&mut child, &cwd);
}

#[test]
fn cli_extract_by_type_preserves_current_opencode_tool_payload() {
    let root = scratch("issue99_cli");
    let db = root.join("opencode.db");
    create_fixture(&db);
    let cwd = child_cwd("opencode-extract-cli");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_total-recall"))
        .args([
            "--harness",
            "opencode",
            "--session",
            SESSION,
            "--full",
            "--max-record-bytes",
            "0",
            "extract-by-type",
            "--type",
            "tool",
        ])
        .current_dir(&cwd)
        .env("TOTAL_RECALL_OPENCODE_ROOT", &db)
        .env("TOTAL_RECALL_SANDBOX", "1")
        .env_remove("INCEPTION_API_KEY")
        .env_remove("MISTRAL_API_KEY")
        .output()
        .expect("run cli extraction");
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).expect("utf8 stdout");
    let mut tools = stdout
        .lines()
        .map(|line| {
            let mut parts = line.splitn(3, ',');
            let kind = parts.next().expect("entry type");
            let _timestamp = parts.next().expect("timestamp");
            let json = parts.next().expect("record json");
            assert_eq!(kind, "tool", "{line}");
            serde_json::from_str::<serde_json::Value>(json).expect("tool record json")
        })
        .collect::<Vec<_>>();
    assert_eq!(tools.len(), 2, "{stdout}");
    assert_current_tool(&tools.remove(0));
    assert_eq!(tools[0]["content"], "legacy ok");
    assert_eq!(tools[0]["tool_call_input"], legacy_input());
    let _ = std::fs::remove_dir_all(cwd);
}

#[test]
fn byte_cap_overflow_keeps_exact_opencode_tool_payload() {
    let root = scratch("issue99_overflow");
    let db = root.join("opencode.db");
    create_fixture(&db);
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&db);
    init(&mut reader, &mut stdin);

    for (id, tool) in [(2, "extract_messages"), (3, "extract_by_type")] {
        let arguments = if tool == "extract_messages" {
            serde_json::json!({
                "session_id": SESSION,
                "full": true,
                "offset": 0,
                "limit": 100,
                "max_bytes": 50,
                "max_record_bytes": 0
            })
        } else {
            serde_json::json!({
                "session_id": SESSION,
                "full": true,
                "types": ["tool"],
                "offset": 0,
                "limit": 100,
                "max_bytes": 50,
                "max_record_bytes": 0
            })
        };
        let text = result_text(&call_tool(&mut reader, &mut stdin, id, tool, arguments));
        let path = overflow_path(&text);
        let written = std::fs::read_to_string(&path).expect("read overflow file");
        let current = written
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .find(|record| {
                if tool == "extract_messages" {
                    record["type"] == "message" && record["role"] == "tool"
                } else {
                    record["type"] == "entry"
                        && record["entry_type"] == "tool"
                        && record["record"]["content"] == expected_current_content()
                }
            })
            .expect("current tool in overflow file");
        let record = if tool == "extract_messages" {
            &current
        } else {
            &current["record"]
        };
        assert_eq!(record["content"], expected_current_content(), "{record}");
        assert_eq!(record["tool_call_input"], native_input(), "{record}");
        assert!(record.get("tool_calls_summary").is_none(), "{record}");
        let _ = std::fs::remove_file(path);
    }
    reap(&mut child, &cwd);
}
