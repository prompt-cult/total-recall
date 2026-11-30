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
             time_updated integer NOT NULL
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
        "INSERT INTO session_v2 (id, time_updated) VALUES (?1, 3000)",
        [SESSION],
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
        "model": {"id": "fixture-model", "providerID": "fixture"},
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
        "model": {"id": "fixture-model", "providerID": "fixture"},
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
    for (seq, kind, data) in [
        (1, "user", user),
        (2, "assistant", current),
        (3, "assistant", legacy),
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
