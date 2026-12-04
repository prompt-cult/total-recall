mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rusqlite::Connection;
use serde_json::{Value, json};
use total_recall::RolloutAdapter;
use total_recall::harness;
use total_recall::index;
use total_recall::rollout::{SessionMapScope, derived_entries};
use total_recall::summary_cache;
use total_recall::todo_history::diff_todo_states;

use common::scratch::ScratchRoot;

const BASE_MS: i64 = 1_800_000_000_000;
const BASE_ISO: &str = "2027-01-15T08:00:00Z";
const DIRECTORY: &str = "/fixture/100%_project";
const TITLE: &str = "conformance";

#[derive(Clone)]
enum Step {
    User(Vec<&'static str>),
    Assistant(&'static str),
    Tool {
        id: &'static str,
        name: &'static str,
        input: Value,
        output: &'static str,
    },
    Marker,
}

fn steps() -> Vec<Step> {
    let todo_input = |status: &str, second: bool| {
        let mut todos = vec![json!({"content":"item00: shared task","status":status})];
        if second {
            todos.push(json!({"content":"item01: after task","status":"pending"}));
        }
        json!({"todos":todos})
    };
    let question_input = || {
        json!({"questions":[{
            "question":"Which mode?",
            "header":"Mode",
            "options":[{"label":"alpha","description":"First mode"}]
        }]})
    };
    vec![
        Step::User(vec!["first line", "second line"]),
        Step::Assistant("I will inspect the fixture."),
        Step::Tool {
            id: "call-read",
            name: "read_file",
            input: json!({"path":"/fixture/input.txt"}),
            output: "read result",
        },
        Step::Tool {
            id: "call-todo-pre",
            name: "todowrite",
            input: todo_input("pending", false),
            output: "todo saved",
        },
        Step::Tool {
            id: "call-question-pre",
            name: "question",
            input: question_input(),
            output: "answers: [{'question': 'Which mode?', 'answer': 'alpha'}]\ncancelled: False",
        },
        Step::User(vec!["please explain context compaction prose"]),
        Step::Marker,
        Step::User(vec!["after compaction"]),
        Step::Tool {
            id: "call-todo-post",
            name: "todowrite",
            input: todo_input("completed", true),
            output: "todo saved",
        },
        Step::Tool {
            id: "call-question-post",
            name: "question",
            input: question_input(),
            output: "answers: [{'question': 'Which mode?', 'answer': 'beta'}]\ncancelled: False",
        },
        Step::Assistant("done"),
    ]
}

fn ts(step: usize) -> String {
    total_recall::rollout::entry_timestamp(Some(&format!(
        "2027-01-15T08:{:02}:{:02}Z",
        step / 60,
        step % 60
    )))
}

fn ms(step: usize) -> i64 {
    BASE_MS + step as i64 * 1000
}

fn set_mtime(path: &Path, mtime: SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
}

fn write_jsonl(path: &Path, records: impl IntoIterator<Item = Value>) {
    let mut body = String::new();
    for record in records {
        body.push_str(&serde_json::to_string(&record).unwrap());
        body.push('\n');
    }
    std::fs::write(path, body).unwrap();
}

fn write_json_array(path: &Path, records: impl IntoIterator<Item = Value>) {
    let records: Vec<Value> = records.into_iter().collect();
    std::fs::write(path, serde_json::to_string(&records).unwrap()).unwrap();
}

fn user_content(parts: &[&str]) -> Value {
    Value::Array(
        parts
            .iter()
            .map(|text| json!({"type":"text","text":text}))
            .collect(),
    )
}

fn question_answer(output: &str) -> &str {
    if output.contains("'beta'") {
        "beta"
    } else {
        "alpha"
    }
}

fn entry_content(record: &Value) -> String {
    match record.get("content") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(|text| text.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

enum Payload {
    File { path: PathBuf, appended: Value },
    OpenCode { db: PathBuf },
}

struct Fixture {
    _root: ScratchRoot,
    adapter: Box<dyn RolloutAdapter>,
    id: String,
    partial: String,
    payload: Payload,
}

impl Fixture {
    fn age_target(&self) {
        let old = SystemTime::now() - Duration::from_secs(48 * 3600);
        match &self.payload {
            Payload::File { path, .. } => set_mtime(path, old),
            Payload::OpenCode { db } => {
                let conn = Connection::open(db).unwrap();
                let old_ms = old
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap()
                    .as_millis() as i64;
                conn.execute(
                    "UPDATE session SET time_updated = ?2 WHERE id = ?1",
                    rusqlite::params![self.id, old_ms],
                )
                .unwrap();
            }
        }
    }

    fn touch_with_new_content(&self) {
        match &self.payload {
            Payload::File { path, appended } => {
                use std::io::Write;
                let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
                writeln!(file, "{}", serde_json::to_string(appended).unwrap()).unwrap();
            }
            Payload::OpenCode { db } => {
                let conn = Connection::open(db).unwrap();
                let now = now_ms();
                conn.execute(
                    "INSERT INTO message (id, session_id, time_created, time_updated, data)
                     VALUES ('msg_fresh', ?1, ?2, ?2, ?3)",
                    rusqlite::params![
                        self.id,
                        now,
                        json!({"role":"user","time":{"created":now}}).to_string()
                    ],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO part (id, message_id, session_id, time_created, time_updated, data)
                     VALUES ('part_fresh', 'msg_fresh', ?1, ?2, ?2, ?3)",
                    rusqlite::params![self.id, now, json!({"type":"text","text":"freshsearchprobe"}).to_string()],
                )
                .unwrap();
                conn.execute(
                    "UPDATE session SET time_updated = ?2 WHERE id = ?1",
                    rusqlite::params![self.id, now],
                )
                .unwrap();
            }
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn vibe_fixture() -> Fixture {
    let root = common::scratch::scratch("conformance_vibe");
    let store = root.join("vibe_sessions");
    std::fs::create_dir_all(&store).unwrap();
    let id = "session_20270115_080000_c0de0001";
    let dir = store.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("meta.json"),
        json!({
            "title":TITLE,
            "start_time":BASE_ISO,
            "end_time":ts(steps().len() - 1),
            "environment":{"working_directory":DIRECTORY}
        })
        .to_string(),
    )
    .unwrap();

    let mut records = Vec::new();
    for (i, step) in steps().into_iter().enumerate() {
        let timestamp = ts(i);
        match step {
            Step::User(parts) => records.push(json!({
                "role":"user","content":user_content(&parts),"timestamp":timestamp,"injected":false
            })),
            Step::Assistant(text) => records.push(json!({
                "role":"assistant","content":text,"timestamp":timestamp,"injected":false
            })),
            Step::Tool {
                id,
                name,
                input,
                output,
            } => {
                records.push(json!({
                    "role":"assistant","content":"","timestamp":timestamp,"injected":false,
                    "tool_calls":[{
                        "id":id,"type":"function",
                        "function":{"name":name,"arguments":serde_json::to_string(&input).unwrap()}
                    }]
                }));
                let mut result = json!({
                    "role":"tool","content":output,"timestamp":timestamp,"injected":false,
                    "tool_call_id":id,"tool_name":name
                });
                if name == "question" {
                    result["tool_result"] = json!({"output":{"answers":[{
                        "question":"Which mode?","answer":question_answer(output)
                    }]}});
                }
                records.push(result);
            }
            Step::Marker => records.push(json!({
                "role":"user","content":"context compaction","timestamp":timestamp,"injected":true
            })),
        }
    }
    let payload = dir.join("messages.jsonl");
    write_jsonl(&payload, records);

    for (suffix, start, text, directory) in [
        (
            "decoy0002",
            "2027-01-16T08:00:00Z",
            "decoy",
            Some("/fixture/100XXproject"),
        ),
        ("nu11o0003", "2027-01-17T08:00:00Z", "null directory", None),
    ] {
        let other = store.join(format!("session_20270115_080000_{suffix}"));
        std::fs::create_dir_all(&other).unwrap();
        let mut meta = json!({"title":suffix,"start_time":start,"end_time":start});
        if let Some(directory) = directory {
            meta["environment"] = json!({"working_directory":directory});
        }
        std::fs::write(other.join("meta.json"), meta.to_string()).unwrap();
        write_jsonl(
            &other.join("messages.jsonl"),
            [json!({"role":"user","content":text,"injected":false})],
        );
    }

    let now = SystemTime::now();
    set_mtime(&payload, now - Duration::from_secs(3600));
    set_mtime(
        &store.join("session_20270115_080000_decoy0002/messages.jsonl"),
        now - Duration::from_secs(7200),
    );
    set_mtime(
        &store.join("session_20270115_080000_nu11o0003/messages.jsonl"),
        now - Duration::from_secs(10800),
    );

    Fixture {
        adapter: Box::new(total_recall::VibeAdapter::with_root(&*store)),
        id: id.to_string(),
        partial: "c0de0001".to_string(),
        payload: Payload::File {
            path: payload,
            appended: json!({"role":"user","content":"freshsearchprobe","injected":false}),
        },
        _root: root,
    }
}

fn opencode_fixture() -> Fixture {
    let root = common::scratch::scratch("conformance_opencode");
    let db = root.join("opencode.db");
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE session (
            id text PRIMARY KEY, parent_id text, directory text, title text,
            time_created integer NOT NULL, time_updated integer NOT NULL);
         CREATE TABLE message (
            id text PRIMARY KEY, session_id text NOT NULL, time_created integer NOT NULL,
            time_updated integer NOT NULL, data text NOT NULL);
         CREATE TABLE part (
            id text PRIMARY KEY, message_id text NOT NULL, session_id text NOT NULL,
            time_created integer NOT NULL, time_updated integer NOT NULL, data text NOT NULL);",
    )
    .unwrap();
    let id = "ses_conformance0001";
    let now = now_ms();
    conn.execute(
        "INSERT INTO session (id, parent_id, directory, title, time_created, time_updated)
         VALUES (?1, NULL, ?2, ?3, ?4, ?5)",
        rusqlite::params![id, DIRECTORY, TITLE, BASE_MS, now - 3_600_000],
    )
    .unwrap();
    for (suffix, directory, start, updated) in [
        (
            "decoy0002",
            Some("/fixture/100XXproject"),
            BASE_MS + 86_400_000,
            now - 7_200_000,
        ),
        ("nu11o0003", None, BASE_MS + 172_800_000, now - 10_800_000),
    ] {
        conn.execute(
            "INSERT INTO session (id, parent_id, directory, title, time_created, time_updated)
             VALUES (?1, NULL, ?2, ?3, ?4, ?5)",
            rusqlite::params![format!("ses_{suffix}"), directory, suffix, start, updated],
        )
        .unwrap();
    }

    let mut message_no = 0usize;
    for (i, step) in steps().into_iter().enumerate() {
        message_no += 1;
        let mid = format!("msg_{message_no}");
        let time = ms(i);
        let (role, parts) = match step {
            Step::User(texts) => (
                "user",
                texts
                    .into_iter()
                    .map(|text| json!({"type":"text","text":text}))
                    .collect::<Vec<_>>(),
            ),
            Step::Assistant(text) => ("assistant", vec![json!({"type":"text","text":text})]),
            Step::Tool {
                id,
                name,
                input,
                output,
            } => {
                let mut state = json!({"status":"completed","input":input,"output":output});
                if name == "question" {
                    state["metadata"] = json!({"answers":[[question_answer(output)]]});
                }
                (
                    "assistant",
                    vec![json!({
                        "type":"tool","tool":name,"callID":id,"state":state
                    })],
                )
            }
            Step::Marker => ("user", vec![json!({"type":"compaction"})]),
        };
        conn.execute(
            "INSERT INTO message (id, session_id, time_created, time_updated, data)
             VALUES (?1, ?2, ?3, ?3, ?4)",
            rusqlite::params![
                mid,
                id,
                time,
                json!({"role":role,"time":{"created":time}}).to_string()
            ],
        )
        .unwrap();
        for (part_no, part) in parts.into_iter().enumerate() {
            conn.execute(
                "INSERT INTO part (id, message_id, session_id, time_created, time_updated, data)
                 VALUES (?1, ?2, ?3, ?4, ?4, ?5)",
                rusqlite::params![
                    format!("part_{message_no}_{part_no}"),
                    mid,
                    id,
                    time,
                    serde_json::to_string(&part).unwrap()
                ],
            )
            .unwrap();
        }
    }
    drop(conn);

    Fixture {
        adapter: Box::new(total_recall::rollout::opencode::OpenCodeAdapter::with_root(
            &db,
        )),
        id: id.to_string(),
        partial: "conformance0001".to_string(),
        payload: Payload::OpenCode { db },
        _root: root,
    }
}

fn codex_fixture() -> Fixture {
    let root = common::scratch::scratch("conformance_codex");
    let store = root.join("codex_sessions");
    let day = store.join("2027/01/15");
    std::fs::create_dir_all(&day).unwrap();
    let id = "11111111-2222-3333-4444-555555555555";
    let path = day.join(format!("rollout-2027-01-15T08-00-00-{id}.jsonl"));
    let mut records = vec![json!({
        "type":"session_meta","timestamp":BASE_ISO,
        "payload":{"cwd":DIRECTORY,"session_id":id,"title":TITLE}
    })];
    for (i, step) in steps().into_iter().enumerate() {
        let timestamp = ts(i);
        match step {
            Step::User(texts) => records.push(json!({
                "type":"response_item","timestamp":timestamp,
                "payload":{"type":"message","role":"user","content":user_content(&texts)}
            })),
            Step::Assistant(text) => records.push(json!({
                "type":"response_item","timestamp":timestamp,
                "payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":text}]}
            })),
            Step::Tool { id, name, input, output } => {
                records.push(json!({
                    "type":"response_item","timestamp":timestamp,
                    "payload":{"type":"function_call","call_id":id,"name":name,
                        "arguments":serde_json::to_string(&input).unwrap()}
                }));
                records.push(json!({
                    "type":"response_item","timestamp":timestamp,
                    "payload":{"type":"function_call_output","call_id":id,"output":output}
                }));
            }
            Step::Marker => records.push(json!({
                "type":"compacted","timestamp":timestamp,"payload":{"message":"","replacement_history":[]}
            })),
        }
    }
    write_jsonl(&path, records);

    for (suffix, start, cwd) in [
        (
            "22222222-2222-3333-4444-555555555555",
            "2027-01-16T08:00:00Z",
            Some("/fixture/100XXproject"),
        ),
        (
            "33333333-2222-3333-4444-555555555555",
            "2027-01-17T08:00:00Z",
            None,
        ),
    ] {
        let other = day.join(format!("rollout-2027-01-15T08-00-00-{suffix}.jsonl"));
        let mut meta =
            json!({"type":"session_meta","timestamp":start,"payload":{"session_id":suffix}});
        if let Some(cwd) = cwd {
            meta["payload"]["cwd"] = json!(cwd);
        }
        write_jsonl(&other, [meta]);
    }

    let now = SystemTime::now();
    set_mtime(&path, now - Duration::from_secs(3600));
    set_mtime(
        &day.join("rollout-2027-01-15T08-00-00-22222222-2222-3333-4444-555555555555.jsonl"),
        now - Duration::from_secs(7200),
    );
    set_mtime(
        &day.join("rollout-2027-01-15T08-00-00-33333333-2222-3333-4444-555555555555.jsonl"),
        now - Duration::from_secs(10800),
    );

    Fixture {
        adapter: Box::new(total_recall::CodexAdapter::with_root(&*store)),
        id: id.to_string(),
        partial: "11111111".to_string(),
        payload: Payload::File {
            path,
            appended: json!({
                "type":"response_item","timestamp":"2027-01-15T08:20:00Z",
                "payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"freshsearchprobe"}]}
            }),
        },
        _root: root,
    }
}

fn pi_fixture() -> Fixture {
    let root = common::scratch::scratch("conformance_pi");
    let store = root.join("pi_sessions");
    let project = store.join("--fixture-100%_project--");
    std::fs::create_dir_all(&project).unwrap();
    let id = "44444444-2222-3333-4444-555555555555";
    let path = project.join(format!("2027-01-15T08-00-00-000Z_{id}.jsonl"));
    let mut records = vec![json!({
        "type":"session","version":3,"id":id,"timestamp":BASE_ISO,"cwd":DIRECTORY,"title":TITLE
    })];
    for (i, step) in steps().into_iter().enumerate() {
        let timestamp = ts(i);
        match step {
            Step::User(texts) => records.push(json!({
                "type":"message","timestamp":timestamp,
                "message":{"role":"user","content":user_content(&texts)}
            })),
            Step::Assistant(text) => records.push(json!({
                "type":"message","timestamp":timestamp,
                "message":{"role":"assistant","content":[{"type":"text","text":text}]}
            })),
            Step::Tool {
                id,
                name,
                input,
                output,
            } => {
                records.push(json!({
                    "type":"message","timestamp":timestamp,
                    "message":{"role":"assistant","content":[{
                        "type":"toolCall","id":id,"name":name,"arguments":input
                    }]}
                }));
                records.push(json!({
                    "type":"message","timestamp":timestamp,
                    "message":{"role":"toolResult","toolCallId":id,"toolName":name,
                        "content":[{"type":"text","text":output}]}
                }));
            }
            Step::Marker => records.push(json!({
                "type":"message","timestamp":timestamp,
                "message":{"role":"user","injected":true,"content":"context compaction"}
            })),
        }
    }
    write_jsonl(&path, records);

    for (suffix, start, cwd) in [
        (
            "55555555-2222-3333-4444-555555555555",
            "2027-01-16T08:00:00Z",
            Some("/fixture/100XXproject"),
        ),
        (
            "66666666-2222-3333-4444-555555555555",
            "2027-01-17T08:00:00Z",
            None,
        ),
    ] {
        let other = project.join(format!("2027-01-15T08-00-00-000Z_{suffix}.jsonl"));
        let mut meta = json!({"type":"session","version":3,"id":suffix,"timestamp":start});
        if let Some(cwd) = cwd {
            meta["cwd"] = json!(cwd);
        }
        write_jsonl(&other, [meta]);
    }

    let now = SystemTime::now();
    set_mtime(&path, now - Duration::from_secs(3600));
    set_mtime(
        &project.join("2027-01-15T08-00-00-000Z_55555555-2222-3333-4444-555555555555.jsonl"),
        now - Duration::from_secs(7200),
    );
    set_mtime(
        &project.join("2027-01-15T08-00-00-000Z_66666666-2222-3333-4444-555555555555.jsonl"),
        now - Duration::from_secs(10800),
    );

    Fixture {
        adapter: Box::new(total_recall::PiAdapter::with_root(&*store)),
        id: id.to_string(),
        partial: "44444444".to_string(),
        payload: Payload::File {
            path,
            appended: json!({
                "type":"message","timestamp":"2027-01-15T08:20:00Z",
                "message":{"role":"user","content":[{"type":"text","text":"freshsearchprobe"}]}
            }),
        },
        _root: root,
    }
}

type FixtureFactory = (&'static str, fn() -> Fixture);

fn factories() -> [FixtureFactory; 4] {
    [
        ("vibe", vibe_fixture),
        ("opencode", opencode_fixture),
        ("codex", codex_fixture),
        ("pi", pi_fixture),
    ]
}

#[test]
fn listing_profile_and_extraction_conform() {
    for (name, factory) in factories() {
        let fixture = factory();
        let adapter = fixture.adapter.as_ref();
        let listing = adapter.list_sessions_scoped(0, None);
        assert_eq!(listing.window_count, 3, "{name}: {listing:?}");
        assert_eq!(listing.sessions[0].session_id, fixture.id, "{name}");
        assert_eq!(adapter.list_sessions()[0].session_id, fixture.id, "{name}");
        assert_eq!(
            adapter.most_recent_session_id().as_deref(),
            Some(fixture.id.as_str()),
            "{name}"
        );
        let summary = &listing.sessions[0];
        assert_eq!(summary.title, TITLE, "{name}");
        assert_eq!(summary.directory.as_deref(), Some(DIRECTORY), "{name}");
        assert_eq!(
            (
                summary.user_count,
                summary.assistant_count,
                summary.tool_count
            ),
            (3, 7, 5),
            "{name}: {summary:?}"
        );
        assert!(summary.has_compaction, "{name}: {summary:?}");

        let profile = adapter.profile_session(&fixture.partial).unwrap();
        assert_eq!(profile.session_id, fixture.id, "{name}: {profile:?}");
        assert_eq!(
            profile.role_counts.get("user"),
            Some(&3),
            "{name}: {profile:?}"
        );
        assert_eq!(
            profile.role_counts.get("assistant"),
            Some(&7),
            "{name}: {profile:?}"
        );
        assert_eq!(
            profile.role_counts.get("tool"),
            Some(&5),
            "{name}: {profile:?}"
        );
        assert_eq!(
            profile.role_counts.get("system"),
            None,
            "{name}: {profile:?}"
        );
        assert_eq!(
            profile.first_ts.as_deref(),
            Some(BASE_ISO),
            "{name}: {profile:?}"
        );
        assert_eq!(
            profile.last_ts.as_deref(),
            Some(ts(steps().len() - 1).as_str()),
            "{name}: {profile:?}"
        );

        assert_eq!(
            adapter.extract_user_messages(&fixture.partial).unwrap(),
            vec![
                "first line\nsecond line".to_string(),
                "please explain context compaction prose".to_string(),
                "after compaction".to_string(),
            ],
            "{name}"
        );
    }
}

#[test]
fn typed_entries_and_tool_identity_conform() {
    for (name, factory) in factories() {
        let fixture = factory();
        let adapter = fixture.adapter.as_ref();
        let entries = adapter
            .read_session_entries(&fixture.partial, true, false)
            .unwrap();
        let types: Vec<&str> = entries.iter().map(|e| e.entry_type.as_str()).collect();
        assert_eq!(
            types,
            vec![
                "user",
                "assistant",
                "assistant",
                "tool",
                "assistant",
                "tool",
                "assistant",
                "tool",
                "user",
                "user",
                "assistant",
                "tool",
                "assistant",
                "tool",
                "assistant",
            ],
            "{name}: {entries:?}"
        );
        let read = entries
            .iter()
            .find(|e| e.entry_type == "tool" && e.record["content"] == "read result")
            .unwrap();
        assert_eq!(read.record["tool_call_id"], "call-read", "{name}: {read:?}");
        assert_eq!(
            read.record["tool_call_name"], "read_file",
            "{name}: {read:?}"
        );
        assert_eq!(
            read.record["tool_call_input"],
            json!({"path":"/fixture/input.txt"}),
            "{name}: {read:?}"
        );
        assert!(
            entries
                .iter()
                .all(|e| e.record.get("tool_calls_summary").is_none()),
            "{name}"
        );
        let with_injected = adapter
            .read_session_entries(&fixture.partial, true, true)
            .unwrap();
        assert_eq!(
            with_injected.len(),
            entries.len() + 1,
            "{name}: {with_injected:?}"
        );
        assert!(
            with_injected.iter().any(|e| {
                e.record.get("injected").and_then(Value::as_bool) == Some(true)
                    && entry_content(&e.record) == "context compaction"
            }),
            "{name}: {with_injected:?}"
        );

        let tail = adapter
            .read_session_entries(&fixture.partial, false, false)
            .unwrap();
        assert_eq!(tail.len(), 6, "{name}: {tail:?}");
        assert_eq!(
            entry_content(&tail[0].record),
            "after compaction",
            "{name}: {tail:?}"
        );
        assert!(
            tail.iter()
                .all(|e| entry_content(&e.record) != "please explain context compaction prose"),
            "{name}"
        );
    }
}

#[test]
fn todo_and_questions_respect_compaction() {
    for (name, factory) in factories() {
        let fixture = factory();
        let adapter = fixture.adapter.as_ref();
        let full = adapter.read_todo_writes(&fixture.partial, true).unwrap();
        assert_eq!(full.len(), 2, "{name}: {full:?}");
        assert_eq!(diff_todo_states(&full).len(), 3, "{name}: {full:?}");
        let tail = adapter.read_todo_writes(&fixture.partial, false).unwrap();
        assert_eq!(tail.len(), 1, "{name}: {tail:?}");
        assert_eq!(tail[0].todos.len(), 2, "{name}: {tail:?}");

        let questions = derived_entries(adapter, &fixture.partial, false, &["questions"]);
        assert!(
            questions.notices.is_empty(),
            "{name}: {:?}",
            questions.notices
        );
        assert_eq!(
            questions.entries.len(),
            1,
            "{name}: {:?}",
            questions.entries
        );
        assert_eq!(
            questions.entries[0].record["answers"],
            json!(["beta"]),
            "{name}: {:?}",
            questions.entries
        );
        let todos = derived_entries(adapter, &fixture.partial, false, &["todo"]);
        assert!(todos.notices.is_empty(), "{name}: {:?}", todos.notices);
        assert_eq!(todos.entries.len(), 2, "{name}: {:?}", todos.entries);
    }
}

#[tokio::test]
async fn cache_identity_is_canonical() {
    for (name, factory) in factories() {
        let fixture = factory();
        let adapter = fixture.adapter.as_ref();
        let canonical = harness::canonical_session_id(adapter, &fixture.partial);
        assert_eq!(canonical, fixture.id, "{name}");
        let messages = adapter.read_session_mmap(&canonical).unwrap();
        let root = adapter.shadow_index_root();
        summary_cache::append_block(&root, &canonical, 1, &messages, "CACHED shared summary")
            .unwrap();
        let outcome = summary_cache::summarise_from_sections(
            adapter,
            &fixture.partial,
            messages.len() as u64 + 1,
            None,
        )
        .await
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(
            outcome
                .sections
                .iter()
                .any(|s| s.text.contains("CACHED shared summary")),
            "{name}"
        );
    }
}

#[test]
fn untimestamped_summary_blocks_are_allowed() {
    let fixture = vibe_fixture();
    let adapter = fixture.adapter.as_ref();
    let mut messages = adapter.read_session_mmap(&fixture.id).unwrap();
    for message in &mut messages {
        message.timestamp = None;
    }
    let root = adapter.shadow_index_root();
    let block =
        summary_cache::append_block(&root, &fixture.id, 1, &messages, "untimestamped").unwrap();
    assert_eq!(block.from_ts, "");
    assert_eq!(block.to_ts, "");
    let status = summary_cache::status(&root, &fixture.id, &messages);
    assert!(status.tail.is_none(), "{status:?}");
}

#[test]
fn search_freshness_uses_payload_stamp() {
    for (name, factory) in factories() {
        let fixture = factory();
        let adapter = fixture.adapter.as_ref();
        assert!(adapter.payload_stamp(&fixture.partial).is_some(), "{name}");
        let stats = index::index_session(adapter, &fixture.partial).unwrap();
        assert_eq!(stats.session_id, fixture.id, "{name}");
        assert_eq!(
            index::index_session_fresh(adapter, &fixture.id).unwrap(),
            index::ReindexDecision::Fresh,
            "{name}"
        );
        fixture.touch_with_new_content();
        assert_eq!(
            index::index_session_fresh(adapter, &fixture.id).unwrap(),
            index::ReindexDecision::Stale,
            "{name}"
        );
        let outcome = index::search(
            adapter,
            std::slice::from_ref(&fixture.partial),
            "freshsearchprobe",
            0,
            None,
        )
        .unwrap();
        assert!(
            outcome.hits.iter().any(|h| h.session_id == fixture.id),
            "{name}: {:?}",
            outcome.hits
        );
    }
}

#[test]
fn directory_filter_is_literal_and_null_passes() {
    for (name, factory) in factories() {
        let fixture = factory();
        let adapter = fixture.adapter.as_ref();
        let listing = adapter.list_sessions_scoped(0, Some("100%_"));
        let ids: Vec<&str> = listing
            .sessions
            .iter()
            .map(|s| s.session_id.as_str())
            .collect();
        let null_id = match name {
            "vibe" => "session_20270115_080000_nu11o0003",
            "opencode" => "ses_nu11o0003",
            "codex" => "33333333-2222-3333-4444-555555555555",
            "pi" => "66666666-2222-3333-4444-555555555555",
            _ => unreachable!(),
        };
        assert_eq!(
            ids,
            vec![fixture.id.as_str(), null_id],
            "{name}: {listing:?}"
        );
        let selected = index::select_sessions(adapter, &[], 0, Some("100%_"));
        assert_eq!(selected.0.len(), 2, "{name}: {:?}", selected.0);
        assert_eq!(selected.0[0].session_id, fixture.id, "{name}");
        let decoy = adapter.list_sessions_scoped(0, Some("100XX"));
        assert_eq!(decoy.sessions.len(), 2, "{name}: {decoy:?}");
        assert_ne!(decoy.sessions[0].session_id, fixture.id, "{name}");
        assert!(
            decoy.sessions[0].directory.as_deref() == Some("/fixture/100XXproject"),
            "{name}: {decoy:?}"
        );
        assert_eq!(
            adapter
                .session_map(&SessionMapScope {
                    hours_back: None,
                    directory: Some("100%_".to_string()),
                })
                .len(),
            2,
            "{name}"
        );
    }
}

#[test]
fn scoped_window_selection_uses_payload_recency() {
    for (name, factory) in factories() {
        let fixture = factory();
        fixture.age_target();
        let (selected, unmatched) = index::select_sessions(fixture.adapter.as_ref(), &[], 24, None);
        assert!(unmatched.is_empty(), "{name}: {unmatched:?}");
        assert_eq!(selected.len(), 2, "{name}: {selected:?}");
        assert!(
            selected
                .iter()
                .all(|summary| summary.session_id != fixture.id),
            "{name}: {selected:?}"
        );
    }
}

#[test]
fn parallel_tool_results_pair_by_stable_id() {
    let root = common::scratch::scratch("conformance_parallel_ids");
    let store = root.join("pi_sessions");
    let project = store.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let id = "77777777-2222-3333-4444-555555555555";
    let path = project.join(format!("2027-01-15T08-00-00-000Z_{id}.jsonl"));
    write_jsonl(
        &path,
        [
            json!({"type":"session","version":3,"id":id,"timestamp":BASE_ISO,"cwd":"/fixture"}),
            json!({"type":"message","timestamp":BASE_ISO,"message":{"role":"assistant","content":[
                {"type":"toolCall","id":"call-a","name":"read_file","arguments":{"path":"a"}},
                {"type":"toolCall","id":"call-b","name":"read_file","arguments":{"path":"b"}}
            ]}}),
            json!({"type":"message","timestamp":BASE_ISO,"message":{"role":"toolResult","toolCallId":"call-b","toolName":"read_file","content":[{"type":"text","text":"result b"}]}}),
            json!({"type":"message","timestamp":BASE_ISO,"message":{"role":"toolResult","toolCallId":"call-a","toolName":"read_file","content":[{"type":"text","text":"result a"}]}}),
        ],
    );
    let adapter = total_recall::PiAdapter::with_root(&*store);
    let entries = adapter.read_session_entries(id, true, false).unwrap();
    let tools: Vec<_> = entries
        .iter()
        .filter(|entry| entry.entry_type == "tool")
        .collect();
    assert_eq!(tools.len(), 2, "{tools:?}");
    assert_eq!(tools[0].record["tool_call_id"], "call-b");
    assert_eq!(tools[0].record["tool_call_input"], json!({"path":"b"}));
    assert_eq!(tools[1].record["tool_call_id"], "call-a");
    assert_eq!(tools[1].record["tool_call_input"], json!({"path":"a"}));
}

#[test]
fn mismatched_tool_result_id_does_not_borrow_another_calls_input() {
    let root = common::scratch::scratch("conformance_mismatched_tool_id");
    let store = root.join("pi_sessions");
    let project = store.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let id = "77777777-2222-3333-4444-555555555556";
    let path = project.join(format!("2027-01-15T08-00-00-000Z_{id}.jsonl"));
    write_jsonl(
        &path,
        [
            json!({"type":"session","version":3,"id":id,"timestamp":BASE_ISO,"cwd":"/fixture"}),
            json!({"type":"message","timestamp":BASE_ISO,"message":{"role":"assistant","content":[
                {"type":"toolCall","id":"call-a","name":"read_file","arguments":{"path":"a"}}
            ]}}),
            json!({"type":"message","timestamp":BASE_ISO,"message":{"role":"toolResult","toolCallId":"call-x","toolName":"read_file","content":[{"type":"text","text":"unmatched result"}]}}),
        ],
    );
    let adapter = total_recall::PiAdapter::with_root(&*store);
    let messages = adapter.read_session(id).unwrap();
    assert_eq!(messages[1].tool_call_id.as_deref(), Some("call-x"));
    assert_eq!(messages[1].tool_call_input, None, "{messages:?}");

    let entries = adapter.read_session_entries(id, true, false).unwrap();
    let tool = entries
        .iter()
        .find(|entry| entry.entry_type == "tool")
        .unwrap();
    assert_eq!(tool.record["tool_call_id"], "call-x");
    assert!(tool.record.get("tool_call_input").is_none(), "{tool:?}");
}

#[test]
fn opencode_source_message_aggregation_matches_listing_profile_and_extraction() {
    let root = common::scratch::scratch("conformance_opencode_multipart");
    let db = root.join("opencode.db");
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE session (
            id TEXT PRIMARY KEY, title TEXT, parent_id TEXT, directory TEXT,
            time_created INTEGER, time_updated INTEGER
         );
         CREATE TABLE message (
            id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER,
            time_updated INTEGER, data TEXT
         );
         CREATE TABLE part (
            id TEXT PRIMARY KEY, message_id TEXT, session_id TEXT,
            time_created INTEGER, time_updated INTEGER, data TEXT
         );",
    )
    .unwrap();
    let session_id = "ses_multipart";
    conn.execute(
        "INSERT INTO session VALUES (?1, 'multipart', NULL, ?2, ?3, ?3)",
        rusqlite::params![session_id, DIRECTORY, BASE_MS],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO message VALUES ('msg_user', ?1, ?2, ?2, ?3)",
        rusqlite::params![
            session_id,
            BASE_MS,
            json!({"role":"user","time":{"created":BASE_MS}}).to_string()
        ],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO message VALUES ('msg_assistant', ?1, ?2, ?2, ?3)",
        rusqlite::params![
            session_id,
            BASE_MS + 1000,
            json!({"role":"assistant","time":{"created":BASE_MS + 1000}}).to_string()
        ],
    )
    .unwrap();
    let parts = [
        (
            "part_user_a",
            "msg_user",
            BASE_MS,
            json!({"type":"text","text":"first"}),
        ),
        (
            "part_user_b",
            "msg_user",
            BASE_MS + 1,
            json!({"type":"text","text":"second"}),
        ),
        (
            "part_asst_text",
            "msg_assistant",
            BASE_MS + 1000,
            json!({"type":"text","text":"answer"}),
        ),
        (
            "part_asst_reasoning",
            "msg_assistant",
            BASE_MS + 1001,
            json!({"type":"reasoning","text":"reason"}),
        ),
        (
            "part_asst_tool_a",
            "msg_assistant",
            BASE_MS + 1002,
            json!({"type":"tool","tool":"read_file","callID":"call-a","state":{"input":{"path":"a"},"output":"result a"}}),
        ),
        (
            "part_asst_tool_b",
            "msg_assistant",
            BASE_MS + 1003,
            json!({"type":"tool","tool":"read_file","callID":"call-b","state":{"input":{"path":"b"},"output":"result b"}}),
        ),
    ];
    for (id, message_id, time, data) in parts {
        conn.execute(
            "INSERT INTO part VALUES (?1, ?2, ?3, ?4, ?4, ?5)",
            rusqlite::params![id, message_id, session_id, time, data.to_string()],
        )
        .unwrap();
    }
    drop(conn);

    let adapter = total_recall::rollout::opencode::OpenCodeAdapter::with_root(&db);
    let messages = adapter.read_session(session_id).unwrap();
    assert_eq!(messages.len(), 4, "{messages:?}");
    assert_eq!(messages[0].content, "first\nsecond");
    assert_eq!(messages[1].role, "assistant");
    assert_eq!(messages[1].content, "answer");
    assert_eq!(messages[1].thinking.as_deref(), Some("reason"));
    assert_eq!(messages[1].tool_call_details.len(), 2, "{messages:?}");
    assert_eq!(
        messages[1].timestamp.as_deref(),
        Some("2027-01-15T08:00:01Z")
    );
    assert_eq!(messages[2].tool_call_id.as_deref(), Some("call-a"));
    assert_eq!(messages[2].tool_call_input, Some(json!({"path":"a"})));
    assert_eq!(messages[3].tool_call_id.as_deref(), Some("call-b"));
    assert_eq!(messages[3].tool_call_input, Some(json!({"path":"b"})));
    assert!(messages.iter().all(|message| {
        message.timestamp.as_deref() == Some(BASE_ISO)
            || message.timestamp.as_deref() == Some("2027-01-15T08:00:01Z")
    }));

    for summary in [
        adapter.list_sessions().into_iter().next().unwrap(),
        adapter
            .list_sessions_scoped(0, None)
            .sessions
            .into_iter()
            .next()
            .unwrap(),
    ] {
        assert_eq!(
            (
                summary.user_count,
                summary.assistant_count,
                summary.tool_count
            ),
            (1, 1, 2),
            "{summary:?}"
        );
    }
    let profile = adapter.profile_session(session_id).unwrap();
    assert_eq!(profile.role_counts.get("user"), Some(&1), "{profile:?}");
    assert_eq!(
        profile.role_counts.get("assistant"),
        Some(&1),
        "{profile:?}"
    );
    assert_eq!(profile.role_counts.get("tool"), Some(&2), "{profile:?}");

    let entries = adapter
        .read_session_entries(session_id, true, false)
        .unwrap();
    let types: Vec<&str> = entries
        .iter()
        .map(|entry| entry.entry_type.as_str())
        .collect();
    assert_eq!(
        types,
        ["user", "assistant", "thinking", "tool", "tool"],
        "{entries:?}"
    );
    assert_eq!(entries[3].record["tool_call_id"], "call-a");
    assert_eq!(entries[4].record["tool_call_id"], "call-b");
}

#[test]
fn vibe_legacy_preserves_thinking_and_native_call_identity() {
    let root = common::scratch::scratch("conformance_vibe_thinking");
    let store = root.join("vibe_sessions");
    let dir = store.join("session_20270115_080000_abc12345");
    std::fs::create_dir_all(&dir).unwrap();
    write_jsonl(
        &dir.join("messages.jsonl"),
        [
            json!({"role":"assistant","reasoning_content":"legacy reasoning","injected":false,
                "tool_calls":[{"id":"call-a","function":{"name":"read_file","arguments":"{\"path\":\"a\"}"}}]}),
            json!({"role":"tool","tool_call_id":"call-a","tool_name":"read_file","content":"result a","injected":false}),
        ],
    );
    let adapter = total_recall::VibeAdapter::with_root(&*store);
    let messages = adapter.read_session("abc12345").unwrap();
    assert_eq!(messages[0].thinking.as_deref(), Some("legacy reasoning"));
    let entries = adapter
        .read_session_entries("abc12345", true, false)
        .unwrap();
    assert!(
        entries.iter().any(|entry| entry.entry_type == "thinking"
            && entry.record["thinking"] == "legacy reasoning"),
        "{entries:?}"
    );
    let tool = entries
        .iter()
        .find(|entry| entry.entry_type == "tool")
        .unwrap();
    assert_eq!(tool.record["tool_call_id"], "call-a");
    assert_eq!(tool.record["tool_call_input"], json!({"path":"a"}));
}

#[test]
fn unified_vibe_preserves_thinking_qa_todos_and_chunk_freshness() {
    let root = common::scratch::scratch("conformance_vibe_unified_contract");
    let store = root.join("vibe_sessions");
    let id = "88888888-2222-3333-4444-555555555555";
    let dir = store.join("unified").join(id);
    std::fs::create_dir_all(dir.join("chunks")).unwrap();
    std::fs::write(
        dir.join("meta.json"),
        json!({"title":TITLE,"start_time":BASE_ISO,"end_time":BASE_ISO,
            "environment":{"working_directory":DIRECTORY}})
        .to_string(),
    )
    .unwrap();
    let question_input = json!({"questions":[{"question":"Which mode?","header":"Mode",
        "options":[{"label":"alpha","description":"First mode"}]}]});
    let todo_input = json!({"todos":[{"content":"item00: unified task","status":"pending"}]});
    let old_chunk = dir.join("chunks").join("aaa.json");
    let new_chunk = dir.join("chunks").join("bbb.json");
    let live_ms = now_ms() - 10_800_000;
    write_json_array(
        &old_chunk,
        [
            json!({"type":"message","role":"user","source":"turn_start","id":"u1",
            "createdAt":live_ms,"content":[{"type":"text","text":"unified question"}]}),
        ],
    );
    write_json_array(
        &new_chunk,
        [
            json!({"type":"message","role":"assistant","source":"harness","id":"a1",
            "createdAt":live_ms + 1000,"content":[
                {"type":"reasoning","text":"unified reasoning"},
                {"type":"tool_call","id":"q1","name":"question","arguments":question_input}
            ]}),
            json!({"type":"effect","id":"e1","createdAt":live_ms + 2000,
                "detail":{"toolName":"question","toolCallId":"q1","input":question_input},
                "state":{"output":{"answers":[{"question":"Which mode?","answer":"alpha"}]}}}),
            json!({"type":"message","role":"assistant","source":"harness","id":"a2",
            "createdAt":live_ms + 3000,"content":[
                {"type":"tool_call","id":"t1","name":"todowrite","arguments":todo_input}
            ]}),
            json!({"type":"effect","id":"e2","createdAt":live_ms + 4000,
                "detail":{"toolName":"todowrite","toolCallId":"t1","input":todo_input},
                "state":{"output":{"content":[{"type":"text","text":"saved"}]}}}),
            json!({"source":"injection","message":{"role":"user","content":"context compaction"}}),
        ],
    );
    let now = SystemTime::now();
    set_mtime(&old_chunk, now - Duration::from_secs(7200));
    set_mtime(&new_chunk, now - Duration::from_secs(3600));
    let adapter = total_recall::VibeAdapter::with_root(&*store);
    let expected_stamp = (now - Duration::from_secs(3600))
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    assert_eq!(adapter.payload_stamp(id), Some(expected_stamp));
    let entries = adapter.read_session_entries(id, true, false).unwrap();
    assert!(
        entries.iter().any(|entry| entry.entry_type == "thinking"
            && entry.record["thinking"] == "unified reasoning"),
        "{entries:?}"
    );
    let pairs = adapter.read_qa_pairs(id).unwrap();
    assert_eq!(pairs.len(), 1, "{pairs:?}");
    assert_eq!(pairs[0].answers, vec!["alpha".to_string()]);
    assert!(adapter.read_qa_pairs_window(id, false).unwrap().is_empty());
    let writes = adapter.read_todo_writes(id, true).unwrap();
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert_eq!(writes[0].todos[0].content, "item00: unified task");
    index::index_session(&adapter, id).unwrap();
    assert_eq!(
        index::index_session_fresh(&adapter, id).unwrap(),
        index::ReindexDecision::Fresh
    );
    set_mtime(&new_chunk, now);
    assert_eq!(
        index::index_session_fresh(&adapter, id).unwrap(),
        index::ReindexDecision::Stale
    );
}

#[test]
fn vibe_canonical_resolution_follows_dedupe_aliases() {
    let root = common::scratch::scratch("conformance_vibe_alias");
    let store = root.join("vibe_sessions");
    std::fs::create_dir_all(&store).unwrap();
    let body = "{\"role\":\"user\",\"content\":\"same payload\",\"injected\":false}\n";
    for (name, start) in [
        ("session_20270115_080000_aaa11111", BASE_ISO),
        ("session_20270116_080000_bbb22222", "2027-01-16T08:00:00Z"),
    ] {
        let dir = store.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("messages.jsonl"), body).unwrap();
        std::fs::write(
            dir.join("meta.json"),
            json!({"title":name,"start_time":start,"end_time":start}).to_string(),
        )
        .unwrap();
    }
    let adapter = total_recall::VibeAdapter::with_root(&*store);
    let canonical = adapter.resolve_canonical_id("aaa11111").unwrap();
    assert_eq!(canonical, "session_20270115_080000_aaa11111");
    assert_eq!(
        adapter.resolve_canonical_id("bbb22222").as_deref(),
        Some(canonical.as_str())
    );
    assert_eq!(
        harness::canonical_session_id(&adapter, "bbb22222"),
        canonical
    );
}

#[tokio::test]
async fn untimestamped_covered_cache_is_served_without_an_llm_call() {
    let fixture = vibe_fixture();
    let adapter = fixture.adapter.as_ref();
    let mut messages = adapter.read_session_mmap(&fixture.id).unwrap();
    for message in &mut messages {
        message.timestamp = None;
    }
    let root = adapter.shadow_index_root();
    summary_cache::append_block(&root, &fixture.id, 1, &messages, "untimestamped cached").unwrap();
    let outcome = summary_cache::summarise_from_sections(
        adapter,
        &fixture.partial,
        messages.len() as u64 + 1,
        None,
    )
    .await
    .unwrap();
    assert!(
        outcome
            .sections
            .iter()
            .any(|section| section.text.contains("untimestamped cached"))
    );
}
