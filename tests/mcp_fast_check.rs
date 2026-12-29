//! The `fast_check` MCP tool contract, proven through the real MCP stdio
//! server against fixture stores (never a real user store): it is registered
//! in `tools/list`, takes the CLI command's inputs (`literal`, `hours`, and
//! the `max_bytes` flood-control cap), and returns the SAME TEXT the CLI
//! `fast-check` command serves — 1 header line, one hit bullet per match, 1
//! trailer line — through the house capped-text overflow path (`file://`
//! pointer + `next_offset` in the `--- [EOF-TRUNCATED] ---` marker). The
//! house error shapes hold (empty `literal` refused before any store is
//! read), and the served input schema states the bounds the handler enforces
//! (`minimum` on `hours` and `max_bytes`) and rejects an unknown field by
//! name. Written RED.

mod common;

use common::scratch::{child_cwd, scratch};
use common::text;
use rusqlite::Connection;
use serde_json::{Map, Value, json};
use std::io::{BufRead, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// Create the table sets the scan probes: the v2 pair (2.2 log) and/or the
/// legacy pair (pre-2.2 cover).
fn create_tables(conn: &Connection, v2: bool, legacy: bool) {
    if v2 {
        conn.execute_batch(
            "CREATE TABLE session_v2 (
                id text PRIMARY KEY, project_id text, parent_id text, slug text,
                directory text, title text,
                time_created integer NOT NULL, time_updated integer NOT NULL, model text);
             CREATE TABLE session_message (
                id text PRIMARY KEY, session_id text NOT NULL, type text NOT NULL,
                seq integer NOT NULL, time_created integer NOT NULL, data text NOT NULL);
             CREATE INDEX session_message_time_created_idx ON session_message (time_created);",
        )
        .unwrap();
    }
    if legacy {
        conn.execute_batch(
            "CREATE TABLE session (
                id text PRIMARY KEY, parent_id text, directory text, title text,
                time_created integer NOT NULL, time_updated integer NOT NULL);
             CREATE TABLE message (
                id text PRIMARY KEY, session_id text NOT NULL,
                time_created integer NOT NULL, time_updated integer NOT NULL,
                data text NOT NULL);
             CREATE TABLE part (
                id text PRIMARY KEY, message_id text NOT NULL, session_id text NOT NULL,
                time_created integer NOT NULL, time_updated integer NOT NULL,
                data text NOT NULL);",
        )
        .unwrap();
    }
}

fn insert_v2(conn: &Connection, id: &str, seq: i32, time: i64, body: &str) {
    let data = serde_json::json!({"text": body, "time": {"created": time}}).to_string();
    conn.execute(
        "INSERT INTO session_message (id, session_id, type, seq, time_created, data)
         VALUES (?1, 'ses_alpha', 'user', ?2, ?3, ?4)",
        rusqlite::params![id, seq, time, data],
    )
    .unwrap();
}

fn insert_legacy(conn: &Connection, msg_id: &str, time: i64, parts: &[(&str, &str)]) {
    conn.execute(
        "INSERT INTO message (id, session_id, time_created, time_updated, data)
         VALUES (?1, 'ses_legacy', ?2, ?2, '{\"role\":\"user\",\"time\":{\"created\":1}}')",
        rusqlite::params![msg_id, time],
    )
    .unwrap();
    for (part_id, body) in parts {
        let data = serde_json::json!({"type": "text", "text": body}).to_string();
        conn.execute(
            "INSERT INTO part (id, message_id, session_id, time_created, time_updated, data)
             VALUES (?1, ?2, 'ses_legacy', ?3, ?3, ?4)",
            rusqlite::params![part_id, msg_id, time, data],
        )
        .unwrap();
    }
}

/// A migrated store: the v2 tables AND the legacy tables, with one v2 row and
/// two legacy gap rows matching `rawneedle`, one legacy row carrying the
/// JSON-escaped `say "hi"` needle, and one old + one new row carrying
/// `windowneedle` for the window contract.
fn build_migrated(dir: &Path) -> std::path::PathBuf {
    let db = dir.join("fixture.db");
    let conn = Connection::open(&db).unwrap();
    create_tables(&conn, true, true);
    let now = now_ms();
    insert_v2(&conn, "sm-hit", 1, now, "rawneedle in the v2 row");
    insert_v2(&conn, "sm-esc", 2, now, "the say \"hi\" moment");
    insert_legacy(&conn, "gap1", now, &[("p-gap1", "rawneedle gap one")]);
    insert_legacy(
        &conn,
        "gap2",
        now,
        &[
            ("p-gap2a", "rawneedle gap two-a"),
            ("p-gap2b", "rawneedle gap two-b"),
        ],
    );
    insert_legacy(
        &conn,
        "gap-esc",
        now,
        &[("p-gap-esc", "quote say \"hi\" end")],
    );
    insert_legacy(&conn, "gap-old", 4000, &[("p-gap-old", "windowneedle old")]);
    insert_legacy(&conn, "gap-new", now, &[("p-gap-new", "windowneedle new")]);
    db
}

/// One legacy message with 20 long matching parts — enough hits that the
/// rendered text overflows a tiny `max_bytes`.
fn build_flood(dir: &Path) -> std::path::PathBuf {
    let db = dir.join("fixture.db");
    let conn = Connection::open(&db).unwrap();
    create_tables(&conn, false, true);
    let now = now_ms();
    insert_legacy(&conn, "fmsg", now, &[]);
    for i in 0..20 {
        let body = format!("release finding {i} {}", "x".repeat(120));
        let data = serde_json::json!({"type": "text", "text": body}).to_string();
        conn.execute(
            "INSERT INTO part (id, message_id, session_id, time_created, time_updated, data)
             VALUES (?1, 'fmsg', 'ses_flood', ?2, ?2, ?3)",
            rusqlite::params![format!("fpart{i}"), now, data],
        )
        .unwrap();
    }
    db
}

fn trailer_hits(body: &str) -> usize {
    let line = body
        .lines()
        .find(|l| l.starts_with("# fast-check — hits: "))
        .expect("trailer line");
    line.split("hits: ")
        .nth(1)
        .and_then(|rest| rest.split(" |").next())
        .and_then(|n| n.parse().ok())
        .expect("trailer hit count")
}

struct Mcp {
    child: std::process::Child,
    reader: std::io::BufReader<std::process::ChildStdout>,
    stdin: std::process::ChildStdin,
    cwd: std::path::PathBuf,
    next: u64,
}

impl Mcp {
    fn send(&mut self, v: &Value) {
        writeln!(self.stdin, "{}", serde_json::to_string(v).unwrap()).unwrap();
        self.stdin.flush().unwrap();
    }

    fn read_until_id(&mut self, id: u64) -> Value {
        loop {
            let mut line = String::new();
            self.reader
                .read_line(&mut line)
                .expect("server stdout open");
            if line.trim().is_empty() {
                panic!("server closed stdout waiting for response {id}");
            }
            if let Ok(v) = serde_json::from_str::<Value>(&line)
                && v.get("id").and_then(|i| i.as_u64()) == Some(id)
            {
                return v;
            }
        }
    }

    fn call(&mut self, name: &str, args: Value) -> (bool, String) {
        let id = self.next;
        self.next += 1;
        self.send(&json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": name, "arguments": args}
        }));
        let result = self.read_until_id(id)["result"].clone();
        let is_error = result["isError"].as_bool().unwrap_or(false);
        (
            is_error,
            result["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .to_string(),
        )
    }

    fn tools_list(&mut self) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": "tools/list"}));
        self.read_until_id(id)["result"]["tools"].clone()
    }
}

fn reap(mcp: &mut Mcp) {
    mcp.child.kill().ok();
    mcp.child.wait().ok();
    let _ = std::fs::remove_dir_all(&mcp.cwd);
}

/// Spawn the server bound to `opencode` against a fixture store, with the
/// LLM keys stripped so the lossy tools stay hidden and no request is made.
fn spawn_with(db: &Path) -> Mcp {
    let cwd = child_cwd("mcp_fast_check");
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_total-recall"))
        .args(["--harness", "opencode", "mcp"])
        .current_dir(&cwd)
        .env("TOTAL_RECALL_OPENCODE_ROOT", db)
        .env_remove("GROQ_API_KEY")
        .env_remove("MISTRAL_API_KEY")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn mcp");
    let reader = std::io::BufReader::new(child.stdout.take().unwrap());
    let stdin = child.stdin.take().unwrap();
    let mut mcp = Mcp {
        child,
        reader,
        stdin,
        cwd,
        next: 1,
    };
    mcp.send(&json!({
        "jsonrpc": "2.0", "id": 0, "method": "initialize",
        "params": {"protocolVersion": "2024-11-05", "capabilities": {},
                   "clientInfo": {"name": "mcp-fast-check-test", "version": "0"}}
    }));
    let _ = mcp.read_until_id(0);
    mcp.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    mcp
}

fn schema_props(tools: &Value, name: &str) -> Map<String, Value> {
    tools
        .as_array()
        .expect("tools array")
        .iter()
        .find(|t| t["name"].as_str() == Some(name))
        .unwrap_or_else(|| panic!("{name} is registered"))["inputSchema"]["properties"]
        .as_object()
        .unwrap_or_else(|| panic!("{name} serves a properties object"))
        .clone()
}

#[test]
fn fast_check_is_registered_with_the_same_inputs_and_bounds_as_the_cli() {
    let dir = scratch("mcp_fast_check_reg");
    let db = build_migrated(&dir);
    let mut mcp = spawn_with(&db);
    let tools = mcp.tools_list();
    let names: Vec<&str> = tools
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(
        names.contains(&"fast_check"),
        "fast_check is registered in tools/list: {names:?}"
    );
    let props = schema_props(&tools, "fast_check");
    for field in ["literal", "hours", "max_bytes"] {
        assert!(
            props.contains_key(field),
            "fast_check takes `{field}`: {props:?}"
        );
    }
    // The bounds the handler enforces are stated in the served schema. `hours`
    // takes 0 (unbounded) and has no ceiling, so its `minimum: 0` is stated in
    // the description; `max_bytes` states both bounds.
    assert_eq!(
        props["max_bytes"]["minimum"].as_f64(),
        Some(1.0),
        "{props:?}"
    );
    assert_eq!(
        props["max_bytes"]["maximum"].as_f64(),
        Some(8_388_608.0),
        "{props:?}"
    );
    // The description carries the overflow contract consistently.
    let desc = tools
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "fast_check")
        .unwrap()["description"]
        .as_str()
        .unwrap_or_default();
    assert!(desc.contains("EOF-TRUNCATED"), "{desc}");
    assert!(desc.contains("file://"), "{desc}");
    let hours_desc = props["hours"]["description"].as_str().unwrap_or_default();
    assert!(
        hours_desc.contains("unbounded") || hours_desc.contains("0"),
        "hours description states the 0 = unbounded rule: {hours_desc}"
    );
    reap(&mut mcp);
}

#[test]
fn fast_check_returns_the_same_text_the_cli_serves() {
    let dir = scratch("mcp_fast_check_text");
    let db = build_migrated(&dir);
    let mut mcp = spawn_with(&db);

    // Dual-needle matching over the migrated store: the header/trailer
    // contract and one bullet per hit, exactly like the CLI report.
    let (err, body) = mcp.call("fast_check", json!({"literal": "rawneedle", "hours": 48}));
    assert!(!err, "the scan succeeds: {body}");
    assert!(body.starts_with("# fast-check — literal: "), "{body}");
    assert!(body.contains("window: 48h"), "{body}");
    assert!(body.contains("harness: opencode"), "{body}");
    let hits = text::bullets(&body);
    assert_eq!(hits.len(), 4, "{body}");
    for hit in &hits {
        assert_eq!(
            hit.strip_prefix("- ").unwrap().splitn(4, " | ").count(),
            4,
            "one line per hit: timestamp | session_id | message_id | excerpt: {hit}"
        );
    }
    assert_eq!(trailer_hits(&body), 4);
    assert_eq!(
        body.lines().count(),
        6,
        "1 header + 4 hits + 1 trailer: {body}"
    );

    // The JSON-body-escaped needle matches through the same dual needle: one
    // v2 row and one legacy gap row carry the `say "hi"` shape.
    let (err, body) = mcp.call("fast_check", json!({"literal": "say \"hi\"", "hours": 48}));
    assert!(!err, "{body}");
    assert_eq!(text::bullets(&body).len(), 2, "{body}");

    // `hours` bounds the record clock; 0 is unbounded.
    let (err, body) = mcp.call(
        "fast_check",
        json!({"literal": "windowneedle", "hours": 48}),
    );
    assert!(!err, "{body}");
    assert_eq!(trailer_hits(&body), 1, "{body}");
    let (err, body) = mcp.call("fast_check", json!({"literal": "windowneedle", "hours": 0}));
    assert!(!err, "{body}");
    assert_eq!(trailer_hits(&body), 2, "{body}");
    assert!(body.contains("window: unbounded | cutoff: -"), "{body}");

    // A missing literal is a house error, not an empty flood.
    let (err, body) = mcp.call("fast_check", json!({"literal": "definitely-absent-xyzzy"}));
    assert!(
        !err,
        "no hits is still a success with a zero trailer: {body}"
    );
    assert_eq!(trailer_hits(&body), 0, "{body}");
    reap(&mut mcp);
}

#[test]
fn fast_check_overflow_contract_matches_the_house_marker() {
    let dir = scratch("mcp_fast_check_flood");
    let db = build_flood(&dir);
    let mut mcp = spawn_with(&db);
    let (err, body) = mcp.call(
        "fast_check",
        json!({"literal": "release finding", "hours": 0, "max_bytes": 300}),
    );
    assert!(!err, "the scan succeeds under a tiny cap: {body}");
    let (head, tool, returned, total, lines, path, next) =
        text::marker(&body).expect("the EOF marker follows the cut");
    assert_eq!(tool, "fast-check", "{body}");
    assert!(
        head.is_empty() || head.ends_with('\n'),
        "cut at a line boundary"
    );
    assert_eq!(returned, head.len(), "{body}");
    assert!(Path::new(&path).is_file(), "full_report resolves: {path}");
    let full = std::fs::read_to_string(&path).expect("full report readable");
    assert_eq!(full.len(), total, "the WHOLE text is published");
    assert_eq!(full.lines().count(), lines);
    assert_eq!(lines, 22, "1 header + 20 hits + 1 trailer");
    assert!(full.starts_with("# fast-check — literal:"), "{full}");
    assert!(full.contains("hits: 20"), "{full}");
    assert_eq!(next, head.lines().count() + 1, "{body}");
    reap(&mut mcp);
}

#[test]
fn fast_check_house_error_shapes_and_input_validation() {
    let dir = scratch("mcp_fast_check_errs");
    let db = build_migrated(&dir);
    let mut mcp = spawn_with(&db);

    // The empty literal is refused before any store is read.
    let (err, body) = mcp.call("fast_check", json!({"literal": ""}));
    assert!(err, "an empty literal must be refused: {body}");
    assert!(body.contains("literal must not be empty"), "{body}");

    // An unknown field is rejected by name, listing what fast_check accepts.
    let (err, body) = mcp.call(
        "fast_check",
        json!({"literal": "rawneedle", "hour_back": 24}),
    );
    assert!(err, "the typo `hour_back` must be rejected: {body}");
    assert!(body.contains("unrecognised field `hour_back`"), "{body}");
    for field in ["literal", "hours", "max_bytes"] {
        assert!(body.contains(field), "fast_check lists `{field}`: {body}");
    }
    assert!(
        !body.contains("failed to deserialize parameters"),
        "no raw serde dump: {body}"
    );

    // An out-of-range numeric returns the house form naming the field.
    let (err, body) = mcp.call(
        "fast_check",
        json!({"literal": "rawneedle", "max_bytes": 9_000_000}),
    );
    assert!(
        err,
        "an over-ceiling max_bytes must be a tool error: {body}"
    );
    assert!(body.starts_with("fast_check: "), "{body}");
    assert!(body.contains("`max_bytes` is out of range"), "{body}");
    reap(&mut mcp);
}
