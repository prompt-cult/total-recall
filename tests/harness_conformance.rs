mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rusqlite::Connection;
use serde_json::{Value, json};
use total_recall::RolloutAdapter;
use total_recall::harness;
use total_recall::rollout::{SessionMapScope, SessionProfile, SessionSummary, derived_entries};
use total_recall::summary_cache;
use total_recall::todo_history::diff_todo_states;

use common::scratch::ScratchRoot;

const BASE_MS: i64 = 1_800_000_000_000;
const BASE_ISO: &str = "2027-01-15T08:00:00Z";
const DIRECTORY: &str = "/fixture/100%_project";
const TITLE: &str = "conformance";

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

impl Step {
    fn tool(id: &'static str, name: &'static str, input: Value, output: &'static str) -> Self {
        Self::Tool {
            id,
            name,
            input,
            output,
        }
    }
}

fn todo_input(status: &str, second: bool) -> Value {
    let mut todos = vec![json!({"content":"item00: shared task","status":status})];
    if second {
        todos.push(json!({"content":"item01: after task","status":"pending"}));
    }
    json!({"todos":todos})
}

fn question_input() -> Value {
    json!({"questions":[{
        "question":"Which mode?","header":"Mode",
        "options":[{"label":"alpha","description":"First mode"}]
    }]})
}

fn steps() -> Vec<Step> {
    vec![
        Step::User(vec!["first line", "second line"]),
        Step::Assistant("I will inspect the fixture."),
        Step::tool(
            "call-read",
            "read_file",
            json!({"path":"/fixture/input.txt"}),
            "read result",
        ),
        Step::tool(
            "call-todo-pre",
            "todowrite",
            todo_input("pending", false),
            "todo saved",
        ),
        Step::tool(
            "call-question-pre",
            "question",
            question_input(),
            "answers: [{'question': 'Which mode?', 'answer': 'alpha'}]\ncancelled: False",
        ),
        Step::User(vec!["please explain context compaction prose"]),
        Step::Marker,
        Step::User(vec!["after compaction"]),
        Step::tool(
            "call-todo-post",
            "todowrite",
            todo_input("completed", true),
            "todo saved",
        ),
        Step::tool(
            "call-question-post",
            "question",
            question_input(),
            "answers: [{'question': 'Which mode?', 'answer': 'beta'}]\ncancelled: False",
        ),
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

fn assert_counts(summary: &SessionSummary, expected: (u64, u64, u64), name: &str) {
    assert_eq!(
        (
            summary.user_count,
            summary.assistant_count,
            summary.tool_count
        ),
        expected,
        "{name}: {summary:?}"
    );
}

fn assert_profile_counts(profile: &SessionProfile, expected: (u64, u64, u64), name: &str) {
    assert_eq!(
        (
            profile.role_counts.get("user"),
            profile.role_counts.get("assistant"),
            profile.role_counts.get("tool"),
            profile.role_counts.get("system"),
        ),
        (
            Some(&expected.0),
            Some(&expected.1),
            Some(&expected.2),
            None
        ),
        "{name}: {profile:?}"
    );
}

fn entry_types(entries: &[total_recall::rollout::RolloutEntry]) -> Vec<&str> {
    entries
        .iter()
        .map(|entry| entry.entry_type.as_str())
        .collect()
}

fn write_json(path: &Path, value: &Value) {
    std::fs::write(path, value.to_string()).unwrap();
}

fn set_age(path: &Path, seconds: u64) {
    set_mtime(path, SystemTime::now() - Duration::from_secs(seconds));
}

#[derive(Clone, Copy)]
struct Decoy {
    ids: [&'static str; 4],
    start: &'static str,
    directory: Option<&'static str>,
    text: &'static str,
    age: u64,
}

fn decoys() -> [Decoy; 2] {
    [
        Decoy {
            ids: [
                "decoy0002",
                "decoy0002",
                "22222222-2222-3333-4444-555555555555",
                "55555555-2222-3333-4444-555555555555",
            ],
            start: "2027-01-16T08:00:00Z",
            directory: Some("/fixture/100XXproject"),
            text: "decoy",
            age: 7200,
        },
        Decoy {
            ids: [
                "nu11o0003",
                "nu11o0003",
                "33333333-2222-3333-4444-555555555555",
                "66666666-2222-3333-4444-555555555555",
            ],
            start: "2027-01-17T08:00:00Z",
            directory: None,
            text: "null directory",
            age: 10800,
        },
    ]
}

const OPENCODE_SCHEMA: &str = "CREATE TABLE session (
    id text PRIMARY KEY, parent_id text, directory text, title text,
    time_created integer NOT NULL, time_updated integer NOT NULL);
CREATE TABLE message (
    id text PRIMARY KEY, session_id text NOT NULL, time_created integer NOT NULL,
    time_updated integer NOT NULL, data text NOT NULL);
CREATE TABLE part (
    id text PRIMARY KEY, message_id text NOT NULL, session_id text NOT NULL,
    time_created integer NOT NULL, time_updated integer NOT NULL, data text NOT NULL);";

fn opencode_db(path: &Path) -> Connection {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(OPENCODE_SCHEMA).unwrap();
    conn
}

fn insert_message(
    conn: &Connection,
    session_id: &str,
    message_id: &str,
    time: i64,
    role: &str,
    parts: &[Value],
) {
    conn.execute(
        "INSERT INTO message (id, session_id, time_created, time_updated, data)
         VALUES (?1, ?2, ?3, ?3, ?4)",
        rusqlite::params![
            message_id,
            session_id,
            time,
            json!({"role":role,"time":{"created":time}}).to_string()
        ],
    )
    .unwrap();
    for (part_no, part) in parts.iter().enumerate() {
        conn.execute(
            "INSERT INTO part (id, message_id, session_id, time_created, time_updated, data)
             VALUES (?1, ?2, ?3, ?4, ?4, ?5)",
            rusqlite::params![
                format!("part_{message_id}_{part_no}"),
                message_id,
                session_id,
                time,
                serde_json::to_string(part).unwrap()
            ],
        )
        .unwrap();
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
    fn file(
        root: ScratchRoot,
        adapter: Box<dyn RolloutAdapter>,
        id: &str,
        partial: &str,
        path: PathBuf,
        appended: Value,
    ) -> Self {
        Self {
            _root: root,
            adapter,
            id: id.to_string(),
            partial: partial.to_string(),
            payload: Payload::File { path, appended },
        }
    }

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
                insert_message(
                    &conn,
                    &self.id,
                    "msg_fresh",
                    now,
                    "user",
                    &[json!({"type":"text","text":"freshsearchprobe"})],
                );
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

fn pi_adapter(
    scratch_name: &str,
    id: &str,
    records: impl IntoIterator<Item = Value>,
) -> (ScratchRoot, total_recall::PiAdapter) {
    let root = common::scratch::scratch(scratch_name);
    let store = root.join("pi_sessions");
    let project = store.join("project");
    std::fs::create_dir_all(&project).unwrap();
    write_jsonl(
        &project.join(format!("2027-01-15T08-00-00-000Z_{id}.jsonl")),
        records,
    );
    let adapter = total_recall::PiAdapter::with_root(&*store);
    (root, adapter)
}

fn vibe_fixture() -> Fixture {
    let root = common::scratch::scratch("conformance_vibe");
    let store = root.join("vibe_sessions");
    let id = "session_20270115_080000_c0de0001";
    let dir = store.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    write_json(
        &dir.join("meta.json"),
        &json!({
            "title":TITLE,"start_time":BASE_ISO,"end_time":ts(steps().len() - 1),
            "environment":{"working_directory":DIRECTORY}
        }),
    );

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
                    "tool_calls":[{"id":id,"type":"function",
                        "function":{"name":name,"arguments":serde_json::to_string(&input).unwrap()}}]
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
    set_age(&payload, 3600);

    for decoy in decoys() {
        let other = store.join(format!("session_20270115_080000_{}", decoy.ids[0]));
        std::fs::create_dir_all(&other).unwrap();
        let mut meta =
            json!({"title":decoy.ids[0],"start_time":decoy.start,"end_time":decoy.start});
        if let Some(directory) = decoy.directory {
            meta["environment"] = json!({"working_directory":directory});
        }
        write_json(&other.join("meta.json"), &meta);
        let path = other.join("messages.jsonl");
        write_jsonl(
            &path,
            [json!({"role":"user","content":decoy.text,"injected":false})],
        );
        set_age(&path, decoy.age);
    }

    Fixture::file(
        root,
        Box::new(total_recall::VibeAdapter::with_root(&*store)),
        id,
        "c0de0001",
        payload,
        json!({"role":"user","content":"freshsearchprobe","injected":false}),
    )
}

fn opencode_fixture() -> Fixture {
    let root = common::scratch::scratch("conformance_opencode");
    let db = root.join("opencode.db");
    let conn = opencode_db(&db);
    let id = "ses_conformance0001";
    let now = now_ms();
    conn.execute(
        "INSERT INTO session (id, parent_id, directory, title, time_created, time_updated)
         VALUES (?1, NULL, ?2, ?3, ?4, ?5)",
        rusqlite::params![id, DIRECTORY, TITLE, BASE_MS, now - 3_600_000],
    )
    .unwrap();
    for (index, decoy) in decoys().into_iter().enumerate() {
        conn.execute(
            "INSERT INTO session (id, parent_id, directory, title, time_created, time_updated)
             VALUES (?1, NULL, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                format!("ses_{}", decoy.ids[1]),
                decoy.directory,
                decoy.ids[1],
                BASE_MS + (index as i64 + 1) * 86_400_000,
                now - (decoy.age * 1000) as i64
            ],
        )
        .unwrap();
    }

    for (i, step) in steps().into_iter().enumerate() {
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
                    vec![json!({"type":"tool","tool":name,"callID":id,"state":state})],
                )
            }
            Step::Marker => ("user", vec![json!({"type":"compaction"})]),
        };
        insert_message(&conn, id, &format!("msg_{i}"), time, role, &parts);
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

    set_age(&path, 3600);
    for decoy in decoys() {
        let id = decoy.ids[2];
        let other = day.join(format!("rollout-2027-01-15T08-00-00-{id}.jsonl"));
        let mut meta =
            json!({"type":"session_meta","timestamp":decoy.start,"payload":{"session_id":id}});
        if let Some(cwd) = decoy.directory {
            meta["payload"]["cwd"] = json!(cwd);
        }
        write_jsonl(&other, [meta]);
        set_age(&other, decoy.age);
    }

    Fixture::file(
        root,
        Box::new(total_recall::CodexAdapter::with_root(&*store)),
        id,
        "11111111",
        path,
        json!({
            "type":"response_item","timestamp":"2027-01-15T08:20:00Z",
            "payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"freshsearchprobe"}]}
        }),
    )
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

    set_age(&path, 3600);
    for decoy in decoys() {
        let id = decoy.ids[3];
        let other = project.join(format!("2027-01-15T08-00-00-000Z_{id}.jsonl"));
        let mut meta = json!({"type":"session","version":3,"id":id,"timestamp":decoy.start});
        if let Some(cwd) = decoy.directory {
            meta["cwd"] = json!(cwd);
        }
        write_jsonl(&other, [meta]);
        set_age(&other, decoy.age);
    }

    Fixture::file(
        root,
        Box::new(total_recall::PiAdapter::with_root(&*store)),
        id,
        "44444444",
        path,
        json!({
            "type":"message","timestamp":"2027-01-15T08:20:00Z",
            "message":{"role":"user","content":[{"type":"text","text":"freshsearchprobe"}]}
        }),
    )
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
        assert_counts(summary, (3, 7, 5), name);
        assert!(summary.has_compaction, "{name}: {summary:?}");

        let profile = adapter.profile_session(&fixture.partial).unwrap();
        assert_eq!(profile.session_id, fixture.id, "{name}: {profile:?}");
        assert_profile_counts(&profile, (3, 7, 5), name);
        assert_eq!(
            (profile.first_ts.as_deref(), profile.last_ts.as_deref()),
            (Some(BASE_ISO), Some(ts(steps().len() - 1).as_str())),
            "{name}: {profile:?}"
        );

        assert_eq!(
            adapter.extract_user_messages(&fixture.partial).unwrap(),
            [
                "first line\nsecond line",
                "please explain context compaction prose",
                "after compaction",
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
        assert_eq!(
            entry_types(&entries),
            "user assistant assistant tool assistant tool assistant tool user user assistant tool assistant tool assistant"
                .split_whitespace()
                .collect::<Vec<_>>(),
            "{name}: {entries:?}"
        );
        let read = entries
            .iter()
            .find(|e| e.entry_type == "tool" && e.record["content"] == "read result")
            .unwrap();
        assert_eq!(
            (
                &read.record["tool_call_id"],
                &read.record["tool_call_name"],
                &read.record["tool_call_input"],
            ),
            (
                &json!("call-read"),
                &json!("read_file"),
                &json!({"path":"/fixture/input.txt"})
            ),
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
        let root = adapter.cache_root();
        let stamp = adapter.payload_stamp(&canonical).unwrap_or(0).max(0) as u64;
        summary_cache::append_block(
            &root,
            &canonical,
            stamp,
            1,
            &messages,
            "CACHED shared summary",
            None,
        )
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

fn untimestamped_messages(fixture: &Fixture) -> Vec<total_recall::RolloutMessage> {
    let mut messages = fixture.adapter.read_session_mmap(&fixture.id).unwrap();
    for message in &mut messages {
        message.timestamp = None;
    }
    messages
}

#[test]
fn untimestamped_summary_blocks_are_allowed() {
    let fixture = vibe_fixture();
    let adapter = fixture.adapter.as_ref();
    let messages = untimestamped_messages(&fixture);
    let root = adapter.cache_root();
    let stamp = adapter.payload_stamp(&fixture.id).unwrap_or(0).max(0) as u64;
    let block = summary_cache::append_block(
        &root,
        &fixture.id,
        stamp,
        1,
        &messages,
        "untimestamped",
        None,
    )
    .unwrap();
    assert_eq!(block.from_ts, "");
    assert_eq!(block.to_ts, "");
    let stamp = adapter.payload_stamp(&fixture.id).unwrap_or(0).max(0) as u64;
    let status = summary_cache::status(&root, &fixture.id, &messages, stamp);
    assert!(status.tail.is_none(), "{status:?}");
}

/// Black-box search contract per harness: `search` reads only the indexed
/// store. A session whose per-harness columnar intermediate is absent or
/// stale fails with the house `unindexed session` error naming fast-check —
/// never empty results. The indexed session searches as ever; a fresh
/// read-through index (whole rebuild under the law-2 clock check) makes new
/// content findable with no rebuild command and no
/// not_indexed/stale/corrupt vocabulary in the outcome.
#[test]
fn search_requires_the_indexed_store_and_points_at_fast_check() {
    for (name, factory) in factories() {
        let fixture = factory();
        let adapter = fixture.adapter.as_ref();
        assert!(adapter.payload_stamp(&fixture.partial).is_some(), "{name}");
        let pipeline = total_recall::read_pipeline::ReadPipeline::new(adapter);
        pipeline.read_through(&fixture.partial).unwrap();
        let outcome = total_recall::search::search(
            adapter,
            std::slice::from_ref(&fixture.partial),
            "freshsearchprobe",
            0,
            None,
        )
        .unwrap();
        assert_eq!(outcome.sessions_searched, 1, "{name}: {:?}", outcome);
        assert!(
            outcome.unreadable.is_empty(),
            "{name}: {:?}",
            outcome.unreadable
        );
        assert!(
            outcome.unindexed.is_empty(),
            "{name}: {:?}",
            outcome.unindexed
        );

        // The session grows past the intermediate's written time: the index
        // is stale, i.e. absent, and search fails with the unindexed error.
        std::thread::sleep(Duration::from_millis(25));
        fixture.touch_with_new_content();
        let err = total_recall::search::search(
            adapter,
            std::slice::from_ref(&fixture.partial),
            "freshsearchprobe",
            0,
            None,
        )
        .expect_err("a stale index must not search as empty");
        assert!(
            err.contains("unindexed session") && err.contains("fast-check"),
            "{name}: {err}"
        );

        // "(or index it)": a fresh read-through index (whole rebuild) finds
        // the content added after the first search.
        let through = pipeline.read_through(&fixture.partial).unwrap();
        assert!(
            through.rebuilt,
            "{name}: the stale intermediate must rebuild whole"
        );
        let outcome = total_recall::search::search(
            adapter,
            std::slice::from_ref(&fixture.partial),
            "freshsearchprobe",
            0,
            None,
        )
        .unwrap();
        assert!(
            outcome.hits.iter().any(|h| h.session_id == fixture.id),
            "content added after the stale error is found after reindex: {name}: {:?}",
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
        assert_eq!(ids, [fixture.id.as_str(), null_id], "{name}: {listing:?}");
        let selected = total_recall::search::select_sessions(adapter, &[], 0, Some("100%_"));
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
        let (selected, unmatched) =
            total_recall::search::select_sessions(fixture.adapter.as_ref(), &[], 24, None);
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
    let id = "77777777-2222-3333-4444-555555555555";
    let (_root, adapter) = pi_adapter(
        "conformance_parallel_ids",
        id,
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
    let id = "77777777-2222-3333-4444-555555555556";
    let (_root, adapter) = pi_adapter(
        "conformance_mismatched_tool_id",
        id,
        [
            json!({"type":"session","version":3,"id":id,"timestamp":BASE_ISO,"cwd":"/fixture"}),
            json!({"type":"message","timestamp":BASE_ISO,"message":{"role":"assistant","content":[
                {"type":"toolCall","id":"call-a","name":"read_file","arguments":{"path":"a"}}
            ]}}),
            json!({"type":"message","timestamp":BASE_ISO,"message":{"role":"toolResult","toolCallId":"call-x","toolName":"read_file","content":[{"type":"text","text":"unmatched result"}]}}),
        ],
    );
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
    let conn = opencode_db(&db);
    let session_id = "ses_multipart";
    conn.execute(
        "INSERT INTO session (id, parent_id, directory, title, time_created, time_updated)
         VALUES (?1, NULL, ?2, 'multipart', ?3, ?3)",
        rusqlite::params![session_id, DIRECTORY, BASE_MS],
    )
    .unwrap();
    insert_message(
        &conn,
        session_id,
        "msg_user",
        BASE_MS,
        "user",
        &[
            json!({"type":"text","text":"first"}),
            json!({"type":"text","text":"second"}),
        ],
    );
    insert_message(
        &conn,
        session_id,
        "msg_assistant",
        BASE_MS + 1000,
        "assistant",
        &[
            json!({"type":"text","text":"answer"}),
            json!({"type":"reasoning","text":"reason"}),
            json!({"type":"tool","tool":"read_file","callID":"call-a","state":{"input":{"path":"a"},"output":"result a"}}),
            json!({"type":"tool","tool":"read_file","callID":"call-b","state":{"input":{"path":"b"},"output":"result b"}}),
        ],
    );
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
        assert_counts(&summary, (1, 1, 2), "opencode multipart");
    }
    let profile = adapter.profile_session(session_id).unwrap();
    assert_profile_counts(&profile, (1, 1, 2), "opencode multipart");

    let entries = adapter
        .read_session_entries(session_id, true, false)
        .unwrap();
    assert_eq!(
        entry_types(&entries),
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
    write_json(
        &dir.join("meta.json"),
        &json!({"title":TITLE,"start_time":BASE_ISO,"end_time":BASE_ISO,
            "environment":{"working_directory":DIRECTORY}}),
    );
    let question = question_input();
    let todo = json!({"todos":[{"content":"item00: unified task","status":"pending"}]});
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
                {"type":"tool_call","id":"q1","name":"question","arguments":question}
            ]}),
            json!({"type":"effect","id":"e1","createdAt":live_ms + 2000,
                "detail":{"toolName":"question","toolCallId":"q1","input":question},
                "state":{"output":{"answers":[{"question":"Which mode?","answer":"alpha"}]}}}),
            json!({"type":"message","role":"assistant","source":"harness","id":"a2",
            "createdAt":live_ms + 3000,"content":[
                {"type":"tool_call","id":"t1","name":"todowrite","arguments":todo}
            ]}),
            json!({"type":"effect","id":"e2","createdAt":live_ms + 4000,
                "detail":{"toolName":"todowrite","toolCallId":"t1","input":todo},
                "state":{"output":{"content":[{"type":"text","text":"saved"}]}}}),
            json!({"source":"injection","message":{"role":"user","content":"context compaction"}}),
        ],
    );
    let now = SystemTime::now();
    set_age(&old_chunk, 7200);
    set_age(&new_chunk, 3600);
    let adapter = total_recall::VibeAdapter::with_root(&*store);
    // The stamp is the newest payload file's mtime in MILLIS (#142) — read
    // it back off the file rather than recomputing from a captured `now`
    // (a 1 ms drift between the two clocks is not a defect).
    let expected_stamp = std::fs::metadata(&new_chunk)
        .and_then(|m| m.modified())
        .unwrap()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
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
    // Law 2 on the unified store: the first read-through materializes the
    // per-harness intermediate, a second one reuses it (one stat call), and
    // moving the source clock past the write time forces a whole rebuild.
    let pipeline = total_recall::read_pipeline::ReadPipeline::new(&adapter);
    assert!(
        pipeline.read_through(id).unwrap().rebuilt,
        "first pass builds"
    );
    assert!(
        !pipeline.read_through(id).unwrap().rebuilt,
        "a fresh intermediate is reused untouched"
    );
    set_mtime(&new_chunk, now + Duration::from_secs(3600));
    assert!(
        pipeline.read_through(id).unwrap().rebuilt,
        "a source clock past written_at invalidates: whole rebuild, no doubles"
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
        write_json(
            &dir.join("meta.json"),
            &json!({"title":name,"start_time":start,"end_time":start}),
        );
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
    let messages = untimestamped_messages(&fixture);
    let root = adapter.cache_root();
    let stamp = adapter.payload_stamp(&fixture.id).unwrap_or(0).max(0) as u64;
    summary_cache::append_block(
        &root,
        &fixture.id,
        stamp,
        1,
        &messages,
        "untimestamped cached",
        None,
    )
    .unwrap();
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
