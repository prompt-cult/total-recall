//! RED-first fixtures and tests for `transfer_ticket` (GH #173): novate or
//! adopt a ticket between sessions in the shared ticket store.
//!
//! One synthetic fixture per harness (vibe, opencode, codex, pi): a BEFORE and
//! an AFTER synthetic session in the harness's native store format (the pair
//! the tickets novate between) plus a fixture ticket DB whose tickets are
//! owned by the BEFORE session. The fixture ticket schema is the live store's
//! own (read-only discovery of the sqlite DB behind the ticket tools).
//!
//! DB SAFETY: every test builds its own fixture ticket database under a
//! scratch directory and passes its path explicitly (or via TICKET_DB_HOME to
//! a child process). The live ticket DB is never opened. Written RED.

mod common;

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use common::scratch::{child_cwd, scratch};
use rusqlite::Connection;
use total_recall::harness::make_adapter;
use total_recall::ticket_store::Novation;
use total_recall::ticket_store::transfer_ticket;

/// The live ticket store's schema (ground truth from the sqlite DB behind the
/// ticket tools): `ticket` rows are namespaced to their owning session id by
/// `rollout_id`, `ticket_comment` is the append-only comment stream. Fixtures
/// recreate exactly this — never the live database itself.
const TICKET_SCHEMA: &str = "CREATE TABLE ticket (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        todo TEXT NOT NULL,
        status TEXT NOT NULL DEFAULT 'pending',
        rollout_id TEXT NOT NULL,
        observed_session TEXT,
        last_actor TEXT,
        md_content TEXT, type TEXT NOT NULL DEFAULT 'unknown', deleted INTEGER NOT NULL DEFAULT 0);
CREATE TABLE ticket_comment (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        ticket_id INTEGER NOT NULL,
        created_at TEXT NOT NULL,
        content TEXT NOT NULL,
        author_rollout_id TEXT,
        author_session_id TEXT,
        FOREIGN KEY (ticket_id) REFERENCES ticket(id)
      );";

/// Synthetic session ids in each harness's own id shape.
fn session_ids(harness: &str) -> (String, String) {
    match harness {
        "vibe" => (
            "session_20260601_081500_4a0051b6".to_string(),
            "session_20260602_093000_2a421f21".to_string(),
        ),
        "opencode" => (
            "ses_transfer_before".to_string(),
            "ses_transfer_after".to_string(),
        ),
        "codex" => (
            "03cc3333-3333-4333-8333-333333333333".to_string(),
            "04dd4444-4444-4444-8444-444444444444".to_string(),
        ),
        "pi" => (
            "05ee5555-5555-4555-8555-555555555555".to_string(),
            "06ff6666-6666-4666-8666-666666666666".to_string(),
        ),
        _ => unreachable!("known harness"),
    }
}

/// One synthetic BEFORE/AFTER session pair per harness, written in the
/// harness's native store format (the per-harness fixture-builder pattern of
/// `tests/env_root.rs`). Returns (before, after) session ids.
fn write_sessions(harness: &str, root: &Path) -> (String, String) {
    let (before, after) = session_ids(harness);
    match harness {
        "vibe" => {
            for (session_id, title) in [(&before, "before"), (&after, "after")] {
                let dir = root.join(session_id);
                std::fs::create_dir_all(&dir).unwrap();
                // Distinct payloads per session: the vibe listing merges
                // byte-identical session bodies into one dedupe group.
                std::fs::write(
                    dir.join("messages.jsonl"),
                    format!(
                        "{{\"role\":\"user\",\"content\":\"hello from {title}\",\"timestamp\":\"2026-06-01T08:15:00Z\",\"injected\":false}}\n"
                    ),
                )
                .unwrap();
                std::fs::write(
                    dir.join("meta.json"),
                    format!(
                        "{{\"session_id\":\"{session_id}\",\"start_time\":\"2026-06-01T08:15:00+00:00\",\"end_time\":\"2026-06-01T08:20:00+00:00\",\"title\":\"{title}\",\"total_messages\":1}}"
                    ),
                )
                .unwrap();
            }
        }
        "opencode" => {
            std::fs::create_dir_all(root).unwrap();
            let conn = Connection::open(root.join("opencode.db")).unwrap();
            conn.execute_batch(
                "CREATE TABLE session_v2 (
                     id text PRIMARY KEY,
                     title text,
                     slug text,
                     parent_id text,
                     directory text,
                     time_created integer NOT NULL,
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
            .unwrap();
            for (session_id, title) in [(&before, "before"), (&after, "after")] {
                conn.execute(
                    "INSERT INTO session_v2
                         (id, title, slug, parent_id, directory, time_created, time_updated)
                     VALUES (?1, ?2, ?2, NULL, '/fixture', 1000, 2000)",
                    rusqlite::params![session_id, title],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO session_message (id, session_id, type, seq, time_created, data)
                     VALUES (?1, ?2, 'message', 1, 1000, '{\"role\":\"user\"}')",
                    rusqlite::params![format!("msg_{title}"), session_id],
                )
                .unwrap();
            }
        }
        "codex" => {
            for session_id in [&before, &after] {
                let dir = root.join("2026").join("06").join("01");
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(
                    dir.join(format!("rollout-2026-06-01T08-15-00-{session_id}.jsonl")),
                    format!(
                        "{{\"timestamp\":\"2026-06-01T08:15:00Z\",\"type\":\"session_meta\",\"payload\":{{\"session_id\":\"{session_id}\",\"id\":\"{session_id}\",\"cwd\":\"/fixture\"}}}}\n"
                    ),
                )
                .unwrap();
            }
        }
        "pi" => {
            for session_id in [&before, &after] {
                let dir = root.join("fixture-project");
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(
                    dir.join(format!("2026-06-01T08-15-00-000Z_{session_id}.jsonl")),
                    format!(
                        "{{\"type\":\"session\",\"id\":\"{session_id}\",\"cwd\":\"/fixture\",\"timestamp\":\"2026-06-01T08:15:00Z\"}}\n"
                    ),
                )
                .unwrap();
            }
        }
        _ => unreachable!("known harness"),
    }
    (before, after)
}

/// A fixture ticket DB in a fresh TICKET_DB_HOME-shaped directory
/// (`<dir>/ticket.db`, the live store's own layout). Returns the DB path.
fn make_ticket_db(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let db = dir.join("ticket.db");
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(TICKET_SCHEMA).unwrap();
    db
}

/// Seed one fixture ticket owned by `owner`; returns the ticket number.
fn seed_ticket(db: &Path, todo: &str, owner: &str) -> i64 {
    let conn = Connection::open(db).unwrap();
    conn.execute(
        "INSERT INTO ticket (created_at, updated_at, todo, status, rollout_id, last_actor, md_content, type, deleted)
         VALUES ('2026-06-01T08:15:00Z', '2026-06-01T08:15:00Z', ?1, 'pending', ?2, NULL, '# fixture', 'todo', 0)",
        rusqlite::params![todo, owner],
    )
    .unwrap();
    conn.query_row("SELECT last_insert_rowid()", [], |r| r.get::<_, i64>(0))
        .unwrap()
}

fn owner_of(db: &Path, id: i64) -> String {
    let conn = Connection::open(db).unwrap();
    conn.query_row("SELECT rollout_id FROM ticket WHERE id = ?1", [id], |r| {
        r.get(0)
    })
    .unwrap()
}

/// The reference-write fields of a ticket row: `last_actor`,
/// `observed_session`, `updated_at` (ticket-store.ts novate).
fn reference_fields(db: &Path, id: i64) -> (Option<String>, Option<String>, String) {
    let conn = Connection::open(db).unwrap();
    conn.query_row(
        "SELECT last_actor, observed_session, updated_at FROM ticket WHERE id = ?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .unwrap()
}

/// The author stamp of a ticket's single comment (ticket-store.ts
/// appendComment): `(author_rollout_id, author_session_id)`.
fn comment_author_of(db: &Path, id: i64) -> (Option<String>, Option<String>) {
    let conn = Connection::open(db).unwrap();
    conn.query_row(
        "SELECT author_rollout_id, author_session_id FROM ticket_comment WHERE ticket_id = ?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .unwrap()
}

fn comments_of(db: &Path, id: i64) -> Vec<String> {
    let conn = Connection::open(db).unwrap();
    let mut stmt = conn
        .prepare("SELECT content FROM ticket_comment WHERE ticket_id = ?1 ORDER BY id")
        .unwrap();
    stmt.query_map([id], |r| r.get(0))
        .unwrap()
        .map(|c| c.unwrap())
        .collect()
}

/// The novation contract, asserted against every harness fixture: ownership
/// moves to the target session and the comment records the before/after pair;
/// the fixture's second ticket and its history are untouched.
fn assert_novation(db: &Path, novation: &Novation, ticket: i64, before: &str, after: &str) {
    assert_eq!(novation.ticket_id, ticket);
    assert_eq!(novation.before_owner, before);
    assert_eq!(novation.after_owner, after);
    assert_eq!(owner_of(db, ticket), after, "ownership novated");
    let comments = comments_of(db, ticket);
    assert_eq!(comments.len(), 1, "one novation comment: {comments:?}");
    let comment = &comments[0];
    assert_eq!(comment, &novation.comment);
    for needle in [
        before,
        after,
        "before owner=",
        "after owner=",
        &format!("ticket={ticket}"),
    ] {
        assert!(
            comment.contains(needle),
            "comment names {needle:?}: {comment}"
        );
    }
}

/// The shared per-harness scenario: the synthetic session pair is visible
/// through the harness's own adapter, the fixture tickets novate between the
/// pair, and only the named ticket moves.
fn run_harness_fixture(harness: &str) {
    let sessions = scratch("transfer_sessions");
    let (before, after) = write_sessions(harness, &sessions);

    // The synthetic sessions are real rollouts of this harness.
    let adapter = make_adapter(harness, Some(&sessions)).unwrap();
    let ids: Vec<String> = adapter
        .list_sessions()
        .into_iter()
        .map(|s| s.session_id)
        .collect();
    assert!(ids.contains(&before), "before session visible: {ids:?}");
    assert!(ids.contains(&after), "after session visible: {ids:?}");

    let home = scratch("transfer_tickets");
    let db = make_ticket_db(&home);
    let moving = seed_ticket(&db, "novate me", &before);
    let staying = seed_ticket(&db, "stay put", &before);

    let novation = transfer_ticket(&db, moving, &before, &after).expect("fixture novation");
    assert_novation(&db, &novation, moving, &before, &after);

    assert_eq!(owner_of(&db, staying), before, "sibling ticket untouched");
    assert!(
        comments_of(&db, staying).is_empty(),
        "sibling ticket history untouched"
    );
}

#[test]
fn transfer_vibe_fixture_novates_owner_and_records_novation() {
    run_harness_fixture("vibe");
}

#[test]
fn transfer_opencode_fixture_novates_owner_and_records_novation() {
    run_harness_fixture("opencode");
}

#[test]
fn transfer_codex_fixture_novates_owner_and_records_novation() {
    run_harness_fixture("codex");
}

#[test]
fn transfer_pi_fixture_novates_owner_and_records_novation() {
    run_harness_fixture("pi");
}

#[test]
fn transfer_refused_when_caller_is_not_the_owner() {
    let home = scratch("transfer_gate");
    let db = make_ticket_db(&home);
    let ticket = seed_ticket(&db, "owner gated", "ses_true_owner");
    let err =
        transfer_ticket(&db, ticket, "ses_impostor", "ses_target").expect_err("non-owner refused");
    assert!(
        err.contains("ses_true_owner"),
        "the refusal names the true owner: {err}"
    );
    assert_eq!(owner_of(&db, ticket), "ses_true_owner", "ticket unmoved");
    assert!(
        comments_of(&db, ticket).is_empty(),
        "no comment on a refusal"
    );
}

#[test]
fn transfer_refused_when_target_is_the_current_owner() {
    let home = scratch("transfer_same");
    let db = make_ticket_db(&home);
    let ticket = seed_ticket(&db, "already there", "ses_owner");
    let err =
        transfer_ticket(&db, ticket, "ses_owner", "ses_owner").expect_err("same owner refused");
    assert!(
        err.contains("already belongs"),
        "the refusal says the ticket is already there: {err}"
    );
    assert!(
        comments_of(&db, ticket).is_empty(),
        "no comment on a refusal"
    );
}

#[test]
fn transfer_missing_ticket_is_an_error() {
    let home = scratch("transfer_missing");
    let db = make_ticket_db(&home);
    let err = transfer_ticket(&db, 999, "ses_before", "ses_after").expect_err("missing ticket");
    assert!(
        err.contains("999"),
        "the error names the ticket number: {err}"
    );
}

/// CLI surface end-to-end against a fixture DB via TICKET_DB_HOME (the live
/// store's own test/isolation override) — never the live ticket DB.
#[test]
fn transfer_cli_moves_owner_and_records_novation() {
    let home = scratch("transfer_cli");
    let db = make_ticket_db(&home);
    let ticket = seed_ticket(&db, "cli novation", "ses_before_cli");
    let cwd = child_cwd("transfer_cli");
    let output = Command::new(env!("CARGO_BIN_EXE_total-recall"))
        .args([
            "transfer-ticket",
            "--id",
            &ticket.to_string(),
            "--from-session",
            "ses_before_cli",
            "--to-session",
            "ses_after_cli",
        ])
        .current_dir(&cwd)
        .env("TICKET_DB_HOME", &*home)
        .env_remove("GROQ_API_KEY")
        .env_remove("MISTRAL_API_KEY")
        .output()
        .expect("run total-recall transfer-ticket");
    let _ = std::fs::remove_dir_all(&cwd);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "cli ok: {}", output.status);
    assert!(
        stdout.contains(&format!("ticket {ticket} novated")),
        "stdout reports the novation: {stdout}"
    );
    assert_eq!(owner_of(&db, ticket), "ses_after_cli");
    let comments = comments_of(&db, ticket);
    assert_eq!(comments.len(), 1);
    for needle in [
        "ses_before_cli",
        "ses_after_cli",
        "before owner=",
        "after owner=",
    ] {
        assert!(comments[0].contains(needle), "comment names {needle}");
    }
}

// --- reference-write alignment (ticket-store.ts novate + appendComment) ---

/// The reference novate stamps the mover (the current owner handing over) as
/// `last_actor` and bumps `updated_at`.
#[test]
fn transfer_write_stamps_last_actor_and_bumps_updated_at() {
    let home = scratch("transfer_ref_actor");
    let db = make_ticket_db(&home);
    let ticket = seed_ticket(&db, "reference fields", "ses_before_ref");
    let (_, _, updated_before) = reference_fields(&db, ticket);
    transfer_ticket(&db, ticket, "ses_before_ref", "ses_after_ref").expect("fixture novation");
    let (last_actor, _, updated_after) = reference_fields(&db, ticket);
    assert_eq!(
        last_actor.as_deref(),
        Some("ses_before_ref"),
        "the mover is stamped last_actor"
    );
    assert!(
        updated_after > updated_before,
        "updated_at bumped: {updated_before} -> {updated_after}"
    );
}

/// The reference novate COALESCEs `observed_session`: filled with the mover
/// when empty, preserved when already set.
#[test]
fn transfer_write_coalesces_observed_session() {
    let home = scratch("transfer_ref_observed");
    let db = make_ticket_db(&home);

    let empty = seed_ticket(&db, "observed empty", "ses_before_obs");
    transfer_ticket(&db, empty, "ses_before_obs", "ses_after_obs").expect("fixture novation");
    let (_, observed, _) = reference_fields(&db, empty);
    assert_eq!(
        observed.as_deref(),
        Some("ses_before_obs"),
        "empty observed_session filled with the mover"
    );

    let preset = seed_ticket(&db, "observed preset", "ses_before_obs");
    Connection::open(&db)
        .unwrap()
        .execute(
            "UPDATE ticket SET observed_session = 'ses_original_observer' WHERE id = ?1",
            [preset],
        )
        .unwrap();
    transfer_ticket(&db, preset, "ses_before_obs", "ses_after_obs").expect("fixture novation");
    let (_, observed, _) = reference_fields(&db, preset);
    assert_eq!(
        observed.as_deref(),
        Some("ses_original_observer"),
        "already-set observed_session preserved"
    );
}

/// appendComment stamps the author from the caller; the novation comment
/// stamps the mover (from_session) in both author fields.
#[test]
fn transfer_comment_stamps_mover_as_author() {
    let home = scratch("transfer_ref_author");
    let db = make_ticket_db(&home);
    let ticket = seed_ticket(&db, "comment author", "ses_before_cmt");
    transfer_ticket(&db, ticket, "ses_before_cmt", "ses_after_cmt").expect("fixture novation");
    let (author_rollout_id, author_session_id) = comment_author_of(&db, ticket);
    assert_eq!(
        author_rollout_id.as_deref(),
        Some("ses_before_cmt"),
        "comment author_rollout_id is the mover"
    );
    assert_eq!(
        author_session_id.as_deref(),
        Some("ses_before_cmt"),
        "comment author_session_id is the mover"
    );
}

// --- MCP stdio plumbing (the mcp_extract.rs pattern) ---

fn send(stdin: &mut std::process::ChildStdin, v: &serde_json::Value) {
    writeln!(stdin, "{}", serde_json::to_string(v).unwrap()).unwrap();
    stdin.flush().unwrap();
}

fn read_id(
    reader: &mut std::io::BufReader<std::process::ChildStdout>,
    id: i64,
) -> serde_json::Value {
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).expect("server stdout open");
        assert!(!line.trim().is_empty(), "server closed stdout for {id}");
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&line)
            && v.get("id").and_then(|i| i.as_i64()) == Some(id)
        {
            return v;
        }
    }
}

fn spawn_mcp(
    ticket_home: &Path,
) -> (
    std::process::Child,
    std::io::BufReader<std::process::ChildStdout>,
    std::process::ChildStdin,
) {
    let cwd = child_cwd("transfer_mcp");
    let mut child = Command::new(env!("CARGO_BIN_EXE_total-recall"))
        .args(["--harness", "opencode", "mcp"])
        .current_dir(&cwd)
        .env("TICKET_DB_HOME", ticket_home)
        .env_remove("GROQ_API_KEY")
        .env_remove("MISTRAL_API_KEY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn MCP server");
    let reader = std::io::BufReader::new(child.stdout.take().expect("child stdout"));
    let stdin = child.stdin.take().expect("child stdin");
    (child, reader, stdin)
}

/// MCP surface end-to-end against a fixture DB via TICKET_DB_HOME: the tool
/// novates, and the owner gate answers in the house form.
#[test]
fn transfer_mcp_tool_moves_owner_and_records_novation() {
    let home = scratch("transfer_mcp");
    let db = make_ticket_db(&home);
    let ticket = seed_ticket(&db, "mcp novation", "ses_before_mcp");

    let (mut child, mut reader, mut stdin) = spawn_mcp(&home);
    send(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}),
    );
    assert!(read_id(&mut reader, 1).get("result").is_some());
    send(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    );

    send(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"transfer_ticket","arguments":{"id": ticket, "from_session":"ses_before_mcp","to_session":"ses_after_mcp"}}}),
    );
    let resp = read_id(&mut reader, 2);
    assert!(
        resp.pointer("/result/isError").and_then(|v| v.as_bool()) != Some(true),
        "not a tool error: {resp}"
    );
    let text = resp
        .pointer("/result/content/0/text")
        .and_then(|t| t.as_str())
        .unwrap_or_default();
    assert!(
        text.contains(&format!("ticket {ticket} novated")),
        "tool reports the novation: {text}"
    );
    assert_eq!(owner_of(&db, ticket), "ses_after_mcp");
    let comments = comments_of(&db, ticket);
    assert_eq!(comments.len(), 1);
    for needle in [
        "ses_before_mcp",
        "ses_after_mcp",
        "before owner=",
        "after owner=",
    ] {
        assert!(comments[0].contains(needle), "comment names {needle}");
    }

    // The owner gate through the same surface, in the house form.
    let second = seed_ticket(&db, "gated", "ses_real_owner");
    send(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"transfer_ticket","arguments":{"id": second, "from_session":"ses_wrong","to_session":"ses_after_mcp"}}}),
    );
    let resp = read_id(&mut reader, 3);
    assert_eq!(
        resp.pointer("/result/isError").and_then(|v| v.as_bool()),
        Some(true),
        "non-owner refused: {resp}"
    );
    let text = resp
        .pointer("/result/content/0/text")
        .and_then(|t| t.as_str())
        .unwrap_or_default();
    assert!(
        text.contains("ses_real_owner"),
        "refusal names the owner: {text}"
    );
    assert_eq!(owner_of(&db, second), "ses_real_owner");
    assert!(comments_of(&db, second).is_empty());

    drop(stdin);
    let _ = child.wait();
}
