mod common;

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use total_recall::{EventType, PiAdapter, RolloutAdapter};

fn pi_test_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("rollouts/pi_sessions")
}

fn adapter() -> PiAdapter {
    PiAdapter::with_root(pi_test_root())
}

const SESSION_A: &str = "01aa1111-2222-3333-4444-555566667777";
const SESSION_B: &str = "02bb2222-3333-4444-5555-666677778888";

fn pin_mtimes() {
    let set = |rel: &str, secs_since_epoch: u64| {
        let path = pi_test_root().join(rel);
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(secs_since_epoch))
            .unwrap();
    };
    set(
        "--Users-sample-pi-fixture-project--/2026-11-12T08-35-30-123Z_01aa1111-2222-3333-4444-555566667777.jsonl",
        1_800_000_000,
    );
    set(
        "--Users-sample-other-project--/2026-11-11T09-00-00-000Z_02bb2222-3333-4444-5555-666677778888.jsonl",
        1_700_000_000,
    );
}

#[test]
fn test_pi_adapter_name() {
    assert_eq!(adapter().name(), "pi");
}

#[test]
fn test_read_pi_session() {
    let messages = adapter()
        .read_session(SESSION_A)
        .expect("healthy fixture read");
    assert_eq!(messages.len(), 6, "should read 6 normalized messages");

    let roles: Vec<&str> = messages.iter().map(|m| m.role.as_str()).collect();
    assert_eq!(
        roles,
        vec![
            "user",
            "assistant",
            "tool",
            "assistant",
            "user",
            "assistant",
        ]
    );

    assert_eq!(messages[0].content, "Set up the demo project.");
    assert_eq!(
        messages[1].content,
        "I'll take a look at the current directory."
    );
    assert_eq!(
        messages[3].content,
        "Found a demo folder — setting it up now."
    );
    assert_eq!(messages[4].content, "Now add a README.");
    assert_eq!(messages[5].content, "README added.");
}

#[test]
fn test_pi_model_identity_comes_from_message_and_model_change_records() {
    let adapter = adapter();
    let messages = adapter.read_session(SESSION_A).unwrap();
    let assistants: Vec<_> = messages
        .iter()
        .filter(|message| message.role == "assistant")
        .collect();
    assert_eq!(assistants.len(), 3);
    for assistant in assistants {
        let model = assistant.model.as_ref().expect("Pi assistant model");
        assert_eq!(model.id.as_deref(), Some("gemma4:12b"));
        assert_eq!(model.provider_id.as_deref(), Some("ollama"));
        assert_eq!(model.variant, None);
    }

    let summary = adapter
        .list_sessions()
        .into_iter()
        .find(|summary| summary.session_id == SESSION_A)
        .unwrap();
    let session_model = summary.model.as_ref().expect("Pi session model");
    assert_eq!(session_model.id.as_deref(), Some("gemma4:12b"));
    assert_eq!(session_model.provider_id.as_deref(), Some("ollama"));
    assert_eq!(session_model.variant, None);

    let profile = adapter.profile_session(SESSION_A).unwrap();
    assert_eq!(profile.model, summary.model);

    let changes = adapter.read_model_changes(SESSION_A, true).unwrap();
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(changes[0].model.id.as_deref(), Some("gemma4:12b"));
    assert_eq!(changes[0].model.provider_id.as_deref(), Some("ollama"));
    assert!(changes[0].previous.is_none());
}

#[test]
fn test_pi_selected_model_changes_and_native_compaction_stay_separate() {
    let root = common::scratch::scratch("pi_selected_model");
    let session_id = "01aa1111-2222-3333-4444-555566667777";
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let path = project.join(format!("2026-11-12T08-35-30-123Z_{session_id}.jsonl"));
    let rows = [
        r#"{"type":"session","id":"01aa1111-2222-3333-4444-555566667777","timestamp":"2026-11-12T08:35:30Z","cwd":"/fixture"}"#,
        r#"{"type":"model_change","timestamp":"2026-11-12T08:35:31Z","provider":"selected-provider","modelId":"selected-a"}"#,
        r#"{"type":"message","timestamp":"2026-11-12T08:35:32Z","message":{"role":"assistant","provider":"physical-provider","model":"physical-x","content":[{"type":"text","text":"first"}]}}"#,
        r#"{"type":"model_change","timestamp":"2026-11-12T08:35:33Z","provider":"selected-provider","modelId":"selected-b"}"#,
        r#"{"type":"compaction","timestamp":"2026-11-12T08:35:34Z"}"#,
        r#"{"type":"model_change","timestamp":"2026-11-12T08:35:35Z","provider":"selected-provider","modelId":"selected-c"}"#,
        r#"{"type":"message","timestamp":"2026-11-12T08:35:36Z","message":{"role":"assistant","provider":"physical-provider","model":"physical-y","content":[{"type":"text","text":"second"}]}}"#,
    ];
    std::fs::write(&path, rows.join("\n") + "\n").unwrap();
    let adapter = PiAdapter::with_root(root.to_path_buf());

    let summary = adapter
        .list_sessions()
        .into_iter()
        .find(|summary| summary.session_id == session_id)
        .unwrap();
    let selected = summary.model.as_ref().expect("selected session model");
    assert_eq!(selected.id.as_deref(), Some("selected-c"));
    assert_eq!(selected.provider_id.as_deref(), Some("selected-provider"));
    assert_eq!(
        adapter.profile_session(session_id).unwrap().model,
        summary.model
    );

    let messages = adapter.read_session(session_id).unwrap();
    let physical: Vec<_> = messages
        .iter()
        .filter(|message| message.role == "assistant")
        .map(|message| message.model.as_ref().unwrap().id.as_deref().unwrap())
        .collect();
    assert_eq!(physical, vec!["physical-x", "physical-y"]);

    let full = adapter.read_model_changes(session_id, true).unwrap();
    assert_eq!(full.len(), 3, "{full:?}");
    assert_eq!(full[0].model.id.as_deref(), Some("selected-a"));
    assert!(full[0].previous.is_none());
    assert_eq!(full[1].model.id.as_deref(), Some("selected-b"));
    assert_eq!(
        full[1].previous.as_ref().unwrap().id.as_deref(),
        Some("selected-a")
    );
    assert_eq!(full[2].model.id.as_deref(), Some("selected-c"));
    assert_eq!(
        full[2].previous.as_ref().unwrap().id.as_deref(),
        Some("selected-b")
    );

    let sliced = adapter.read_model_changes(session_id, false).unwrap();
    assert_eq!(sliced.len(), 1, "{sliced:?}");
    assert_eq!(sliced[0].model.id.as_deref(), Some("selected-c"));
    assert_eq!(
        sliced[0].previous.as_ref().unwrap().id.as_deref(),
        Some("selected-b")
    );
    assert!(adapter.read_session_from_compaction(session_id).is_ok());
}

#[test]
fn test_pi_assistant_thinking_and_tool_call() {
    let messages = adapter().read_session(SESSION_A).unwrap();
    let assistant = &messages[1];
    let thinking = assistant
        .thinking
        .as_deref()
        .expect("assistant carries thinking");
    assert!(thinking.contains("demo project"), "{thinking}");
    assert_eq!(assistant.tool_calls_summary.len(), 1);
    assert!(assistant.tool_calls_summary[0].contains("bash:"));

    let tool = &messages[2];
    assert_eq!(tool.role, "tool");
    assert!(tool.content.contains("total 8"));
    assert!(tool.thinking.is_none());
}

#[test]
fn test_pi_system_message_is_skipped() {
    let messages = adapter().read_session(SESSION_A).unwrap();
    assert!(
        messages.iter().all(|m| m.role != "system"),
        "system scaffolding records must be skipped"
    );
}

#[test]
fn test_read_pi_session_mmap() {
    let messages = adapter().read_session_mmap(SESSION_A).expect("mmap read");
    assert_eq!(messages.len(), 6);
}

#[test]
fn test_pi_list_sessions() {
    pin_mtimes();
    let sessions = adapter().list_sessions();
    assert_eq!(sessions.len(), 2, "should find both fixture sessions");

    assert_eq!(sessions[0].session_id, SESSION_A);
    assert_eq!(sessions[1].session_id, SESSION_B);

    let a = &sessions[0];
    assert_eq!(a.user_count, 2);
    assert_eq!(a.assistant_count, 3);
    assert_eq!(a.tool_count, 1);
    assert!(a.line_count >= 10);
    assert!(a.file_size > 0);
    assert!(
        a.title.contains("pi-fixture-project"),
        "title from cwd, got: {}",
        a.title
    );
    assert_eq!(
        a.directory.as_deref(),
        Some("/Users/sample/pi-fixture-project")
    );

    let b = &sessions[1];
    assert_eq!(b.user_count, 1);
    assert_eq!(b.assistant_count, 1);
    assert_eq!(b.tool_count, 1);
}

#[test]
fn test_pi_list_sessions_scoped_directory_filter() {
    let listing = adapter().list_sessions_scoped(0, Some("pi-fixture-project"));
    assert_eq!(listing.sessions.len(), 1);
    assert_eq!(listing.sessions[0].session_id, SESSION_A);
    assert_eq!(listing.window_count, 1);

    let listing = adapter().list_sessions_scoped(0, Some("nothing-matches"));
    assert!(listing.sessions.is_empty());
    assert_eq!(listing.window_count, 0);
}

#[test]
fn test_pi_most_recent_session_id() {
    pin_mtimes();
    assert_eq!(
        adapter().most_recent_session_id().as_deref(),
        Some(SESSION_A)
    );
}

#[test]
fn test_pi_resolve_canonical_id_partial() {
    let adapter = adapter();
    assert_eq!(
        adapter.resolve_canonical_id("01aa1111").as_deref(),
        Some(SESSION_A)
    );
    assert_eq!(
        adapter.resolve_canonical_id("02bb2222").as_deref(),
        Some(SESSION_B)
    );
    assert_eq!(adapter.resolve_canonical_id("zzzz"), None);
    assert_eq!(adapter.resolve_canonical_id("").as_deref(), Some(SESSION_A));
}

#[test]
fn test_pi_profile_session() {
    let profile = adapter()
        .profile_session(SESSION_A)
        .expect("healthy fixture profile");

    assert_eq!(profile.session_id, SESSION_A);
    assert!(profile.file_size > 0);
    assert_eq!(profile.line_count, 10);
    assert_eq!(
        profile.first_ts.as_deref(),
        Some("2026-11-12T08:35:30.123Z")
    );
    assert_eq!(profile.last_ts.as_deref(), Some("2026-11-12T08:35:52.000Z"));
    assert_eq!(profile.role_counts.get("user"), Some(&2));
    assert_eq!(profile.role_counts.get("assistant"), Some(&3));
    assert_eq!(profile.role_counts.get("tool"), Some(&1));

    let user_events: Vec<_> = profile
        .interesting_events
        .iter()
        .filter(|e| e.event_type == EventType::UserMessage)
        .collect();
    assert_eq!(user_events.len(), 2);
    assert_eq!(user_events[0].line_number, 5);
    assert_eq!(user_events[1].line_number, 9);
    assert!(
        user_events[0]
            .summary
            .starts_with("Set up the demo project")
    );
}

#[test]
fn test_pi_read_from_compaction_no_marker_returns_all() {
    let messages = adapter().read_session_from_compaction(SESSION_A).unwrap();
    assert_eq!(messages.len(), 6, "no compaction marker → all messages");
}

#[test]
fn test_pi_extract_user_messages() {
    let users = adapter()
        .extract_user_messages(SESSION_A)
        .expect("healthy fixture user messages");
    assert_eq!(
        users,
        vec![
            "Set up the demo project.".to_string(),
            "Now add a README.".to_string()
        ]
    );
}

#[test]
fn test_pi_read_session_entries_default() {
    let entries = adapter()
        .read_session_entries(SESSION_A, true, false)
        .expect("healthy fixture entries");
    // 6 messages + 1 thinking entry (the assistant's reasoning part).
    assert_eq!(entries.len(), 7);
    let types: Vec<&str> = entries.iter().map(|e| e.entry_type.as_str()).collect();
    assert_eq!(
        types,
        vec![
            "user",
            "assistant",
            "thinking",
            "tool",
            "assistant",
            "user",
            "assistant",
        ]
    );
}

#[test]
fn test_pi_no_session_error() {
    let err = adapter().read_session("nope").unwrap_err();
    assert!(err.contains("no session matching 'nope'"), "{err}");
    assert!(err.contains("pi_sessions"), "{err}");
}
