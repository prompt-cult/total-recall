mod common;

use std::io::{BufRead, Write};
use std::path::PathBuf;

use common::opencode_fixture::{SESSION, create_fixture};
use common::scratch::{child_cwd, scratch};
use total_recall::rollout::opencode::OpenCodeAdapter;
use total_recall::{RolloutAdapter, SessionSummary};

fn assert_session_model(summary: &SessionSummary) {
    let model = summary.model.as_ref().expect("session model");
    assert_eq!(model.id.as_deref(), Some("session-model"));
    assert_eq!(model.provider_id.as_deref(), Some("session-provider"));
    assert_eq!(model.variant.as_deref(), Some("default"));
}

#[test]
fn opencode_session_and_message_models_are_distinct_and_sparse() {
    let root = scratch("model_identity_opencode");
    let db = root.join("opencode.db");
    create_fixture(&db);
    let adapter = OpenCodeAdapter::with_root(&db);

    for summary in [
        adapter.list_sessions().into_iter().next().unwrap(),
        adapter
            .list_sessions_scoped(0, None)
            .sessions
            .into_iter()
            .next()
            .unwrap(),
    ] {
        assert_session_model(&summary);
    }
    let profile = adapter.profile_session(SESSION).unwrap();
    let session_model = profile.model.as_ref().expect("profile session model");
    assert_eq!(session_model.id.as_deref(), Some("session-model"));
    assert_eq!(
        session_model.provider_id.as_deref(),
        Some("session-provider")
    );
    assert_eq!(session_model.variant.as_deref(), Some("default"));

    let messages = adapter.read_session(SESSION).unwrap();
    let assistants: Vec<_> = messages
        .iter()
        .filter(|message| message.role == "assistant")
        .collect();
    assert_eq!(assistants.len(), 3, "{messages:?}");
    let first = assistants[0].model.as_ref().expect("first assistant model");
    assert_eq!(first.id.as_deref(), Some("fixture-model"));
    assert_eq!(first.provider_id.as_deref(), Some("fixture"));
    assert_eq!(first.variant.as_deref(), Some("high"));
    let second = assistants[1]
        .model
        .as_ref()
        .expect("second assistant model");
    assert_eq!(second.id.as_deref(), Some("legacy-model"));
    assert_eq!(second.provider_id.as_deref(), Some("legacy-provider"));
    assert_eq!(second.variant, None);
    assert!(
        assistants[2].model.is_none(),
        "missing message model must not be backfilled from the session model"
    );

    let entries = adapter.read_session_entries(SESSION, true, false).unwrap();
    let assistant_entries: Vec<_> = entries
        .iter()
        .filter(|entry| entry.entry_type == "assistant")
        .collect();
    assert_eq!(assistant_entries.len(), 3);
    assert_eq!(assistant_entries[0].record["model"]["id"], "fixture-model");
    assert_eq!(assistant_entries[1].record["model"]["id"], "legacy-model");
    assert!(assistant_entries[1].record["model"]["variant"].is_null());
    assert!(assistant_entries[2].record.get("model").is_none());

    let changes = adapter.read_model_changes(SESSION, true).unwrap();
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(changes[0].model.id.as_deref(), Some("switched-model"));
    assert_eq!(
        changes[0].model.provider_id.as_deref(),
        Some("switched-provider")
    );
    assert_eq!(changes[0].model.variant.as_deref(), Some("default"));
    let previous = changes[0].previous.as_ref().expect("previous model");
    assert_eq!(previous.id.as_deref(), Some("legacy-model"));
    assert_eq!(previous.provider_id.as_deref(), Some("legacy-provider"));
}

fn spawn_mcp(
    db: &std::path::Path,
) -> (
    std::process::Child,
    std::io::BufReader<std::process::ChildStdout>,
    std::process::ChildStdin,
    PathBuf,
) {
    let cwd = child_cwd("model-identity-mcp");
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
            "MCP stdout closed"
        );
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(line.trim())
            && value.get("id").and_then(|value| value.as_i64()) == Some(id)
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
        &serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"model-identity","version":"1"}}}),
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

/// The tool's TEXT payload (laws 4-5), with the error asserted off.
fn result_text(response: &serde_json::Value) -> String {
    assert!(
        response
            .pointer("/result/isError")
            .and_then(|value| value.as_bool())
            != Some(true),
        "tool error: {response}"
    );
    response
        .pointer("/result/content")
        .and_then(|value| value.as_array())
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|block| block.get("text").and_then(|value| value.as_str()))
                .collect::<String>()
        })
        .expect("text result")
}

#[test]
fn mcp_surfaces_expose_session_message_and_model_change_identity() {
    let root = scratch("model_identity_mcp");
    let db = root.join("opencode.db");
    create_fixture(&db);
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&db);
    init(&mut reader, &mut stdin);

    let listing_text = result_text(&call_tool(
        &mut reader,
        &mut stdin,
        2,
        "list_sessions",
        serde_json::json!({"all": true}),
    ));
    let row = common::text::bullets(&listing_text)
        .into_iter()
        .find(|l| l.contains(SESSION))
        .unwrap();
    let model_json = row
        .split("model: ")
        .nth(1)
        .and_then(|rest| rest.split(" | ").next())
        .unwrap_or("");
    let model: serde_json::Value = serde_json::from_str(model_json).expect("model JSON in the row");
    assert_eq!(model["id"], "session-model");
    assert_eq!(model["providerID"], "session-provider");
    assert_eq!(model["variant"], "default");

    let profile_text = result_text(&call_tool(
        &mut reader,
        &mut stdin,
        3,
        "profile_session",
        serde_json::json!({"session_id": SESSION}),
    ));
    let model_line = profile_text
        .lines()
        .find(|l| l.starts_with("model: "))
        .expect("profile header carries the model");
    let model: serde_json::Value =
        serde_json::from_str(model_line.trim_start_matches("model: ")).expect("model JSON");
    assert_eq!(model["id"], "session-model");
    assert_eq!(model["providerID"], "session-provider");

    let messages_text = result_text(&call_tool(
        &mut reader,
        &mut stdin,
        4,
        "extract_messages",
        serde_json::json!({"session_id": SESSION, "full": true, "offset": 0, "limit": 100}),
    ));
    let messages = common::text::blocks(&messages_text);
    let assistants: Vec<_> = messages
        .iter()
        .filter(|b| b.kind == "[ASSISTANT]")
        .collect();
    assert_eq!(assistants.len(), 3, "{messages_text}");
    let model_of = |b: &common::text::Block| -> Option<serde_json::Value> {
        b.body
            .lines()
            .find(|l| l.starts_with("model: "))
            .and_then(|l| serde_json::from_str(l.trim_start_matches("model: ")).ok())
    };
    assert_eq!(
        model_of(assistants[0])
            .as_ref()
            .and_then(|m| m["id"].as_str()),
        Some("fixture-model")
    );
    assert_eq!(
        model_of(assistants[0])
            .as_ref()
            .and_then(|m| m["variant"].as_str()),
        Some("high")
    );
    assert_eq!(
        model_of(assistants[1])
            .as_ref()
            .and_then(|m| m["id"].as_str()),
        Some("legacy-model")
    );
    assert!(
        model_of(assistants[1])
            .as_ref()
            .and_then(|m| m["variant"].as_str())
            .is_none()
    );
    assert!(model_of(assistants[2]).is_none());

    let changes_text = result_text(&call_tool(
        &mut reader,
        &mut stdin,
        5,
        "extract_by_type",
        serde_json::json!({
            "session_id": SESSION,
            "full": true,
            "types": ["model_change"],
            "offset": 0,
            "limit": 100
        }),
    ));
    let changes = common::text::blocks(&changes_text);
    assert_eq!(changes.len(), 1, "{changes_text}");
    assert_eq!(changes[0].kind, "type=model_change");
    let rec: serde_json::Value = serde_json::from_str(changes[0].body.trim()).unwrap();
    assert_eq!(rec["model"]["id"], "switched-model");
    assert_eq!(rec["previous"]["id"], "legacy-model");
    reap(&mut child, &cwd);
}
