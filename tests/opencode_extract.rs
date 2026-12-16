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

/// The slice-4 TEXT view: one delimited block per record.
fn records(text: &str) -> Vec<common::text::Block> {
    common::text::blocks(text)
}

fn overflow_path(text: &str) -> PathBuf {
    let (_, _, _, _, _, path, _) =
        common::text::marker(text).expect("the EOF marker with its file:// pointer");
    PathBuf::from(path)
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
        assert!(
            !message.body.contains("tool_calls_summary"),
            "internal field stripped: {message:?}"
        );
    }
    let assistant_call = messages
        .iter()
        .find(|message| message.kind == "[ASSISTANT]" && message.body.contains("call -> bash:"))
        .expect("assistant call identity in extract_messages");
    assert!(
        assistant_call.body.contains("call bash"),
        "{assistant_call:?}"
    );
    let current = messages
        .iter()
        .find(|message| {
            message.kind == "[TOOL]" && message.body.contains(&expected_current_content())
        })
        .expect("current tool message");
    assert!(
        current.body.contains(&format!(
            "tool_call_input={}",
            serde_json::to_string(&native_input()).unwrap()
        )),
        "{current:?}"
    );
    let legacy = messages
        .iter()
        .filter(|message| message.kind == "[TOOL]")
        .nth(1)
        .expect("legacy tool message");
    assert!(legacy.body.contains("legacy ok"), "{legacy:?}");
    assert!(
        legacy.body.contains(&format!(
            "tool_call_input={}",
            serde_json::to_string(&legacy_input()).unwrap()
        )),
        "{legacy:?}"
    );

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
        .filter(|entry| entry.kind == "type=tool")
        .collect();
    assert_eq!(tool_entries.len(), 2, "{entries:?}");
    let rec0: serde_json::Value = serde_json::from_str(tool_entries[0].body.trim()).unwrap();
    assert_current_tool(&rec0);
    let rec1: serde_json::Value = serde_json::from_str(tool_entries[1].body.trim()).unwrap();
    assert_eq!(rec1["content"], "legacy ok");
    assert_eq!(rec1["tool_call_input"], legacy_input());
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
        .env_remove("INCEPTION_API_KEY")
        .env_remove("MISTRAL_API_KEY")
        .output()
        .expect("run cli extraction");
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).expect("utf8 stdout");
    let tools: Vec<common::text::Block> = records(&stdout)
        .into_iter()
        .filter(|b| b.kind == "type=tool")
        .collect();
    assert_eq!(tools.len(), 2, "{stdout}");
    let mut it = tools.into_iter();
    let first: serde_json::Value = serde_json::from_str(it.next().unwrap().body.trim()).unwrap();
    assert_current_tool(&first);
    let second: serde_json::Value = serde_json::from_str(it.next().unwrap().body.trim()).unwrap();
    assert_eq!(second["content"], "legacy ok");
    assert_eq!(second["tool_call_input"], legacy_input());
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

        // The overflow file is the full TEXT view: the current tool's block
        // carries the exact content and native input.
        let blocks = records(&written);
        if tool == "extract_messages" {
            let current = blocks
                .iter()
                .find(|b| b.kind == "[TOOL]" && b.body.contains("first line"))
                .expect("current tool block in overflow file");
            assert!(
                current.body.contains(&format!(
                    "tool_call_input={}",
                    serde_json::to_string(&native_input()).unwrap()
                )),
                "{current:?}"
            );
        } else {
            let record = blocks
                .iter()
                .filter(|b| b.kind == "type=tool")
                .find_map(|b| serde_json::from_str::<serde_json::Value>(b.body.trim()).ok())
                .filter(|r| r["content"] == expected_current_content())
                .expect("current tool entry in overflow file");
            assert_eq!(record["tool_call_input"], native_input(), "{record}");
            assert!(record.get("tool_calls_summary").is_none(), "{record}");
        }
        let _ = std::fs::remove_file(path);
    }
    reap(&mut child, &cwd);
}
