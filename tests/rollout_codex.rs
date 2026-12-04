mod common;

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use total_recall::{CodexAdapter, EventType, RolloutAdapter};

fn codex_test_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("rollouts/codex_sessions")
}

fn adapter() -> CodexAdapter {
    CodexAdapter::with_root(codex_test_root())
}

const SESSION_A: &str = "01aa1111-2222-3333-4444-555566667777";
const SESSION_B: &str = "02bb2222-3333-4444-5555-666677778888";

/// Pin the two fixture files' mtimes so "most recent" and window tests are
/// deterministic: session A is newer than session B.
fn pin_mtimes() {
    let set = |rel: &str, secs_since_epoch: u64| {
        let path = codex_test_root().join(rel);
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(secs_since_epoch))
            .unwrap();
    };
    set(
        "2026/11/12/rollout-2026-11-12T08-00-00-01aa1111-2222-3333-4444-555566667777.jsonl",
        1_800_000_000,
    );
    set(
        "2026/11/12/rollout-2026-11-12T09-00-00-01aa1111-2222-3333-4444-555566667777_aaaa2222-3333-4444-5555-666677778888.jsonl",
        1_800_000_100,
    );
    set(
        "2026/11/11/rollout-2026-11-11T09-00-00-02bb2222-3333-4444-5555-666677778888.jsonl",
        1_700_000_000,
    );
}

#[test]
fn test_codex_adapter_name() {
    assert_eq!(adapter().name(), "codex");
}

#[test]
fn test_read_codex_session() {
    let messages = adapter()
        .read_session(SESSION_A)
        .expect("healthy fixture read");
    // user, assistant, assistant (tool-call summary), tool (custom output),
    // tool (function output), injected compaction marker, user, assistant
    assert_eq!(messages.len(), 8, "should read 8 normalized messages");

    let roles: Vec<&str> = messages.iter().map(|m| m.role.as_str()).collect();
    assert_eq!(
        roles,
        vec![
            "user",
            "assistant",
            "assistant",
            "tool",
            "tool",
            "user",
            "user",
            "assistant",
        ]
    );

    assert_eq!(messages[0].content, "Summarise this repo.");
    assert_eq!(messages[1].content, "I'll look at the tree first.");
    assert_eq!(messages[6].content, "Now write the summary.");
    assert_eq!(messages[7].content, "Done.");
}

#[test]
fn test_codex_model_changes_use_turn_context_without_message_backfill() {
    let root = common::scratch::scratch("codex_model_identity");
    let session_id = "01aa1111-2222-3333-4444-555566667777";
    let dir = root.join("2026/11/12");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("rollout-2026-11-12T08-00-00-{session_id}.jsonl"));
    let rows = [
        r#"{"timestamp":"2026-11-12T08:00:00Z","type":"session_meta","payload":{"cwd":"/fixture"}}"#,
        r#"{"timestamp":"2026-11-12T08:00:01Z","type":"turn_context","payload":{"model":"model-a"}}"#,
        r#"{"timestamp":"2026-11-12T08:00:02Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"first"}]}}"#,
        r#"{"timestamp":"2026-11-12T08:00:03Z","type":"turn_context","payload":{"model":"model-a2"}}"#,
        r#"{"timestamp":"2026-11-12T08:01:00Z","type":"compacted","payload":{"message":"","replacement_history":[]}}"#,
        r#"{"timestamp":"2026-11-12T08:01:01Z","type":"turn_context","payload":{"model":"model-b"}}"#,
        r#"{"timestamp":"2026-11-12T08:01:02Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"second"}]}}"#,
    ];
    std::fs::write(&path, rows.join("\n") + "\n").unwrap();
    let adapter = CodexAdapter::with_root(root.to_path_buf());

    let summary = adapter
        .list_sessions()
        .into_iter()
        .find(|summary| summary.session_id == session_id)
        .unwrap();
    let model = summary.model.as_ref().expect("Codex session model");
    assert_eq!(model.id.as_deref(), Some("model-b"));
    assert_eq!(model.provider_id, None);
    assert_eq!(model.variant, None);

    let profile = adapter.profile_session(session_id).unwrap();
    assert_eq!(profile.model, summary.model);
    let messages = adapter.read_session(session_id).unwrap();
    assert!(
        messages
            .iter()
            .filter(|message| message.role == "assistant")
            .all(|message| message.model.is_none()),
        "turn context must not be backfilled onto messages"
    );

    let full = adapter.read_model_changes(session_id, true).unwrap();
    assert_eq!(full.len(), 2, "{full:?}");
    assert_eq!(full[0].model.id.as_deref(), Some("model-a2"));
    assert_eq!(
        full[0].previous.as_ref().unwrap().id.as_deref(),
        Some("model-a")
    );
    assert_eq!(full[1].model.id.as_deref(), Some("model-b"));
    assert_eq!(
        full[1].previous.as_ref().unwrap().id.as_deref(),
        Some("model-a2")
    );

    let sliced = adapter.read_model_changes(session_id, false).unwrap();
    assert_eq!(sliced.len(), 1, "{sliced:?}");
    assert_eq!(sliced[0].model.id.as_deref(), Some("model-b"));
    assert_eq!(
        sliced[0].previous.as_ref().unwrap().id.as_deref(),
        Some("model-a2")
    );
}

#[test]
fn test_codex_tool_call_summary_attached_to_assistant() {
    let messages = adapter().read_session(SESSION_A).unwrap();
    let call = &messages[2];
    assert_eq!(call.role, "assistant");
    assert_eq!(call.tool_calls_summary.len(), 1);
    assert!(call.tool_calls_summary[0].contains("exec("));
    let result = &messages[3];
    assert_eq!(result.role, "tool");
    assert_eq!(result.content, "On branch main nothing to commit");
    let function_result = &messages[4];
    assert_eq!(function_result.role, "tool");
    assert_eq!(function_result.content, "{\"page_id\":null}");
}

#[test]
fn test_codex_encrypted_reasoning_is_not_a_message() {
    let messages = adapter().read_session(SESSION_A).unwrap();
    let has_reasoning = messages
        .iter()
        .any(|m| m.thinking.is_some() || m.content.contains("encrypted"));
    assert!(
        !has_reasoning,
        "encrypted reasoning records must not surface as messages"
    );
}

#[test]
fn test_codex_developer_message_is_skipped() {
    let messages = adapter().read_session(SESSION_A).unwrap();
    assert!(
        messages.iter().all(|m| m.role != "developer"),
        "developer scaffolding records must be skipped"
    );
}

#[test]
fn test_read_codex_session_mmap() {
    let messages = adapter().read_session_mmap(SESSION_A).expect("mmap read");
    assert_eq!(messages.len(), 8);
}

#[test]
fn test_codex_list_sessions() {
    pin_mtimes();
    let sessions = adapter().list_sessions();
    assert_eq!(
        sessions.len(),
        3,
        "both fixture sessions plus the resumed segment"
    );

    // Sorted by start_time descending: the segment (newest mtime), then
    // session A (Nov 12) then B (Nov 11).
    let segment = &sessions[0];
    assert_eq!(
        segment.session_id,
        format!("{SESSION_A}_aaaa2222-3333-4444-5555-666677778888")
    );
    assert_eq!(segment.user_count, 1);
    assert_eq!(segment.assistant_count, 1);
    let a = &sessions[1];
    assert_eq!(a.user_count, 2);
    assert_eq!(a.assistant_count, 3);
    assert_eq!(a.tool_count, 2);
    assert!(
        a.has_compaction,
        "session A carries a typed compacted record"
    );
    assert!(a.line_count >= 15);
    assert!(a.file_size > 0);
    assert!(a.title.contains("codex-fixture-project"), "title from cwd");
    assert_eq!(
        a.directory.as_deref(),
        Some("/Users/sample/codex-fixture-project")
    );

    let b = &sessions[2];
    assert_eq!(b.user_count, 1);
    assert_eq!(b.assistant_count, 1);
    assert_eq!(b.tool_count, 0);
    assert!(!b.has_compaction);
}

#[test]
fn test_codex_list_sessions_scoped_directory_filter() {
    let listing = adapter().list_sessions_scoped(0, Some("codex-fixture-project"));
    assert_eq!(listing.sessions.len(), 2);
    assert_eq!(
        listing.sessions[0].session_id,
        format!("{SESSION_A}_aaaa2222-3333-4444-5555-666677778888")
    );
    assert_eq!(listing.sessions[1].session_id, SESSION_A);
    assert_eq!(listing.window_count, 2);

    let listing = adapter().list_sessions_scoped(0, Some("nothing-matches"));
    assert!(listing.sessions.is_empty());
    assert_eq!(listing.window_count, 0);
}

#[test]
fn test_codex_most_recent_session_id() {
    pin_mtimes();
    // The resumed segment's pinned mtime is newest.
    assert_eq!(
        adapter().most_recent_session_id().as_deref(),
        Some("01aa1111-2222-3333-4444-555566667777_aaaa2222-3333-4444-5555-666677778888")
    );
}

#[test]
fn test_codex_resolve_canonical_id_partial() {
    let adapter = adapter();
    let composite = "01aa1111-2222-3333-4444-555566667777_aaaa2222-3333-4444-5555-666677778888";
    // A shared prefix resolves to the most recent match — the segment.
    assert_eq!(
        adapter.resolve_canonical_id("01aa1111").as_deref(),
        Some(composite)
    );
    // The full composite id exact-matches itself.
    assert_eq!(
        adapter.resolve_canonical_id(composite).as_deref(),
        Some(composite)
    );
    // The original rollout's full id exact-matches through the segment.
    assert_eq!(
        adapter.resolve_canonical_id(SESSION_A).as_deref(),
        Some(SESSION_A)
    );
    assert_eq!(
        adapter.resolve_canonical_id("02bb2222").as_deref(),
        Some(SESSION_B)
    );
    assert_eq!(adapter.resolve_canonical_id("zzzz"), None);
    assert_eq!(adapter.resolve_canonical_id("").as_deref(), Some(composite));
}

#[test]
fn test_codex_profile_session() {
    let profile = adapter()
        .profile_session(SESSION_A)
        .expect("healthy fixture profile");

    assert_eq!(profile.session_id, SESSION_A);
    assert!(profile.file_size > 0);
    assert_eq!(profile.line_count, 15);
    assert_eq!(
        profile.first_ts.as_deref(),
        Some("2026-11-12T08:00:00.000Z")
    );
    assert_eq!(profile.last_ts.as_deref(), Some("2026-11-12T08:03:00.000Z"));
    assert_eq!(profile.role_counts.get("user"), Some(&2));
    assert_eq!(profile.role_counts.get("assistant"), Some(&3));
    assert_eq!(profile.role_counts.get("tool"), Some(&2));

    let compaction_events: Vec<_> = profile
        .interesting_events
        .iter()
        .filter(|e| e.event_type == EventType::Compaction)
        .collect();
    assert_eq!(compaction_events.len(), 1);
    assert_eq!(compaction_events[0].line_number, 12);

    let user_events: Vec<_> = profile
        .interesting_events
        .iter()
        .filter(|e| e.event_type == EventType::UserMessage)
        .collect();
    assert_eq!(user_events.len(), 2);
    assert_eq!(user_events[0].line_number, 5);
    assert_eq!(user_events[1].line_number, 13);
    assert!(user_events[0].summary.starts_with("Summarise this repo"));
}

#[test]
fn test_codex_read_from_compaction_slices_after_marker() {
    let messages = adapter()
        .read_session_from_compaction(SESSION_A)
        .expect("healthy fixture compaction read");
    // The slice keeps the injected marker and everything after it.
    assert_eq!(messages.len(), 3);
    assert!(messages[0].injected && messages[0].content.contains("context compaction"));
    assert_eq!(messages[1].role, "user");
    assert_eq!(messages[2].role, "assistant");
}

#[test]
fn test_codex_compaction_markers_only_injected() {
    let messages = adapter().read_session(SESSION_A).unwrap();
    let markers = adapter().compaction_markers(&messages);
    assert_eq!(markers, vec![5]);
}

#[test]
fn test_codex_extract_user_messages() {
    let users = adapter()
        .extract_user_messages(SESSION_A)
        .expect("healthy fixture user messages");
    assert_eq!(
        users,
        vec![
            "Summarise this repo.".to_string(),
            "Now write the summary.".to_string()
        ]
    );
}

#[test]
fn test_codex_read_session_entries_default() {
    let entries = adapter()
        .read_session_entries(SESSION_A, true, false)
        .expect("healthy fixture entries");
    // user x2, assistant x3 (one is the tool-call summary), tool x2; the
    // injected compaction marker is filtered by the default.
    assert_eq!(entries.len(), 7);
    let types: Vec<&str> = entries.iter().map(|e| e.entry_type.as_str()).collect();
    assert_eq!(
        types,
        vec![
            "user",
            "assistant",
            "assistant",
            "tool",
            "tool",
            "user",
            "assistant",
        ]
    );

    // From the last compaction point: only the post-compaction turns.
    let tail = adapter()
        .read_session_entries(SESSION_A, false, false)
        .expect("healthy fixture tail entries");
    assert_eq!(tail.len(), 2);
    assert_eq!(tail[0].entry_type, "user");
    assert_eq!(tail[1].entry_type, "assistant");
}

#[test]
fn test_codex_no_session_error() {
    let err = adapter().read_session("nope").unwrap_err();
    assert!(err.contains("no session matching 'nope'"), "{err}");
    assert!(err.contains("codex_sessions"), "{err}");
}

/// Resumed-segment rollouts (`rollout-<ts>-<conv-uuid>_<segment-uuid>.jsonl`)
/// carry the conversation uuid and a segment uuid; the composite
/// `<conv-uuid>_<segment-uuid>` id must list, resolve by prefix and read —
/// never silently dropped.
#[test]
fn test_codex_resumed_segment_is_listed() {
    pin_mtimes();
    let ad = adapter();
    let names: Vec<String> = ad
        .list_sessions()
        .into_iter()
        .map(|s| s.session_id)
        .collect();
    let composite = format!("{SESSION_A}_aaaa2222-3333-4444-5555-666677778888");
    assert!(
        names.contains(&composite),
        "resumed segment missing from listing; got: {names:?}"
    );
}

#[test]
fn test_codex_resumed_segment_reads_and_resolves() {
    pin_mtimes();
    let ad = adapter();
    let composite = "01aa1111-2222-3333-4444-555566667777_aaaa2222-3333-4444-5555-666677778888";
    let stamp = ad
        .resolve_canonical_id(composite)
        .expect("resolve composite");
    assert_eq!(
        stamp, composite,
        "canonical resolution returns the full composite id"
    );
    let messages = ad.read_session(composite).expect("resumed segment read");
    let roles: Vec<&str> = messages.iter().map(|m| m.role.as_str()).collect();
    assert_eq!(roles, vec!["user", "assistant"]);
    assert_eq!(messages[1].content, "Resumed and done.");
    // A prefix of the conversation uuid still resolves (to the original
    // rollout or a segment — most recent mtime wins either way).
    assert!(ad.most_recent_session_id().is_some());
}

/// File-backed harnesses carry backend_kind=file and the payload file's
/// ctime/mtime on every summary row.
#[test]
fn test_codex_summary_backend_kind_and_file_times() {
    pin_mtimes();
    let sessions = adapter().list_sessions();
    let seg = sessions
        .iter()
        .find(|s| s.backend_kind.is_some())
        .expect("file-backed rows carry backend_kind");
    assert_eq!(
        seg.backend_kind,
        Some(total_recall::rollout::BackendKind::File)
    );
    assert_eq!(
        seg.mtime,
        Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_100))
    );
    assert!(seg.ctime.is_some(), "ctime present on a real file");
    // Serialized JSON: fields omitted for None-carrying rows.
    let json = serde_json::to_string(&seg).unwrap();
    assert!(
        json.contains("\"backend_kind\""),
        "backend_kind serialized: {json}"
    );
    assert!(json.contains("\"mtime\""));
}
