use rusqlite::Connection;
use serde_json::{Value, json};
use std::path::Path;

pub const SESSION: &str = "ses_issue99_current_schema";

pub fn native_input() -> Value {
    json!({
        "command": format!("{}; printf TAIL_SENTINEL", "x".repeat(700)),
        "timeout": 120000,
        "env": {"KEEP": "yes"}
    })
}

pub fn file_item() -> Value {
    json!({
        "type": "file",
        "uri": "file:///fixture/artifact.txt",
        "mime": "text/plain",
        "name": "artifact.txt"
    })
}

pub fn expected_current_content() -> String {
    format!(
        "first line\n{}\nlast line",
        serde_json::to_string(&file_item()).expect("serialize file item")
    )
}

pub fn legacy_input() -> Value {
    json!({"command": "echo legacy"})
}

pub fn create_fixture(path: &Path) {
    let conn = Connection::open(path).expect("open fixture db");
    conn.execute_batch(
        "CREATE TABLE session_v2 (
             id text PRIMARY KEY,
             project_id text,
             parent_id text,
             slug text,
             directory text,
             title text,
             time_created integer NOT NULL,
             time_updated integer NOT NULL,
             model text
         );
         CREATE TABLE session_message (
             id text PRIMARY KEY,
             session_id text NOT NULL,
             type text NOT NULL,
             seq integer NOT NULL,
             time_created integer NOT NULL,
             data text NOT NULL
         );",
    )
    .expect("create current OpenCode schema subset");
    conn.execute(
        "INSERT INTO session_v2 (id, project_id, slug, directory, title, time_created, time_updated, model)
         VALUES (?1, 'project', 'fixture', '/fixture', 'model fixture', 1000, 3000, ?2)",
        rusqlite::params![
            SESSION,
            r#"{"id":"session-model","providerID":"session-provider","variant":"default"}"#
        ],
    )
    .expect("insert session");

    let user = json!({
        "text": "inspect the tool payload",
        "time": {"created": 1000},
        "files": [],
        "agents": []
    });
    let current = json!({
        "type": "assistant",
        "agent": "build",
        "model": {"id": "fixture-model", "providerID": "fixture", "variant": "high"},
        "time": {"created": 2000},
        "content": [{
            "type": "tool",
            "id": "call_issue99_current",
            "name": "bash",
            "time": {"created": 2000},
            "state": {
                "status": "completed",
                "input": native_input(),
                "content": [
                    {"type": "text", "text": "first line"},
                    file_item(),
                    {"type": "text", "text": "last line"}
                ]
            }
        }]
    });
    let legacy = json!({
        "type": "assistant",
        "agent": "build",
        "model": {"id": "legacy-model", "providerID": "legacy-provider"},
        "time": {"created": 3000},
        "content": [{
            "type": "tool",
            "id": "call_issue99_legacy",
            "name": "bash",
            "time": {"created": 3000},
            "state": {
                "status": "completed",
                "input": legacy_input(),
                "output": "legacy ok"
            }
        }]
    });
    let missing_model = json!({
        "type": "assistant",
        "agent": "build",
        "time": {"created": 3500},
        "content": [{"type": "text", "text": "assistant without model metadata"}]
    });
    let model_switch = json!({
        "model": {"id": "switched-model", "providerID": "switched-provider", "variant": "default"},
        "previous": {"id": "legacy-model", "providerID": "legacy-provider"}
    });
    for (seq, kind, data) in [
        (1, "user", user),
        (2, "assistant", current),
        (3, "assistant", legacy),
        (4, "assistant", missing_model),
        (5, "model-switched", model_switch),
    ] {
        conn.execute(
            "INSERT INTO session_message (id, session_id, type, seq, time_created, data)
             VALUES (?1, ?2, ?3, ?4, ?4, ?5)",
            rusqlite::params![
                format!("smo_issue99_{seq}"),
                SESSION,
                kind,
                seq,
                serde_json::to_string(&data).expect("serialize fixture row")
            ],
        )
        .expect("insert message row");
    }
}
