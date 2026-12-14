//! The slice-4 end state, proven through the real MCP stdio server against an
//! opencode fixture store: laws 4-5 TEXT outputs, the 240-hour list cutoff,
//! fail-closed overflow with a file:// pointer and next_offset continuation
//! (#148/#149), real list paging (#140), and the line_histogram companion
//! tool paging the overflow file. Written RED.

mod common;

use common::scratch::{child_cwd, scratch};
use rusqlite::Connection;
use serde_json::Value;
use std::io::{BufRead, Write};
use std::time::{SystemTime, UNIX_EPOCH};

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// Build an opencode fixture with three sessions: alpha and beta updated
/// now, old updated at the unix epoch. Alpha carries many long matching
/// parts so a report overflows a small cap.
fn build_fixture(root: &std::path::Path) {
    let conn = Connection::open(root.join("fixture.db")).unwrap();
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
    let now = now_ms();
    let sessions: Vec<(&str, &str, String, i64)> = vec![
        (
            "ses_alpha0000000000000000000000aa",
            "/Users/dev/alpha",
            "alpha session".into(),
            now,
        ),
        (
            "ses_beta00000000000000000000000bb",
            "/Users/dev/beta",
            "beta session".into(),
            now,
        ),
        (
            "ses_old0000000000000000000000000c",
            "/Users/dev/old",
            "old session".into(),
            4000,
        ),
        // a title so large that list_sessions overflows the default 16 KiB
        // window: the JSON-tear contract, proven for real
        (
            "ses_huge000000000000000000000000d",
            "/Users/dev/huge",
            "H".repeat(20_000),
            now,
        ),
    ];
    for (id, dir, title, updated) in &sessions {
        conn.execute(
            "INSERT INTO session (id, parent_id, directory, title, time_created, time_updated)
             VALUES (?1, NULL, ?2, ?3, ?4, ?4)",
            rusqlite::params![id, dir, title, updated],
        )
        .unwrap();
    }
    // alpha: one message with many long user parts, each matching "release"
    conn.execute(
        "INSERT INTO message (id, session_id, time_created, time_updated, data)
         VALUES ('amsg1', 'ses_alpha0000000000000000000000aa', ?1, ?1,
                 '{\"role\":\"user\",\"time\":{\"created\":1}}')",
        rusqlite::params![now],
    )
    .unwrap();
    for i in 0..20 {
        let text = format!("release alpha finding {i} {}", "x".repeat(120));
        conn.execute(
            "INSERT INTO part (id, message_id, session_id, time_created, time_updated, data)
             VALUES (?1, 'amsg1', 'ses_alpha0000000000000000000000aa', ?2, ?2, ?3)",
            rusqlite::params![
                format!("apart{i}"),
                now,
                serde_json::json!({"type":"text","text":text}).to_string()
            ],
        )
        .unwrap();
    }
    // beta: one short matching user part
    conn.execute(
        "INSERT INTO message (id, session_id, time_created, time_updated, data)
         VALUES ('bmsg1', 'ses_beta00000000000000000000000bb', ?1, ?1,
                 '{\"role\":\"user\",\"time\":{\"created\":1}}')",
        rusqlite::params![now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO part (id, message_id, session_id, time_created, time_updated, data)
         VALUES ('bpart1', 'bmsg1', 'ses_beta00000000000000000000000bb', ?1, ?1, ?2)",
        rusqlite::params![
            now,
            serde_json::json!({"type":"text","text":"release beta finding"}).to_string()
        ],
    )
    .unwrap();
    // old: one part so it has content when listed with all: true
    conn.execute(
        "INSERT INTO message (id, session_id, time_created, time_updated, data)
         VALUES ('omsg1', 'ses_old0000000000000000000000000c', 4000, 4000,
                 '{\"role\":\"user\",\"time\":{\"created\":1}}')",
        [],
    )
    .unwrap();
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
        self.send(&serde_json::json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": name, "arguments": args}
        }));
        let resp = self.read_until_id(id);
        let result = resp["result"].clone();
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
        self.send(&serde_json::json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/list"
        }));
        self.read_until_id(id)["result"]["tools"].clone()
    }
}

/// A fixture of `count` sessions all updated inside the default 240-hour
/// window, with strictly descending `time_updated` (session 0 is the newest)
/// so the listing's most-recent-first ordering is deterministic, and one
/// tiny message + part each so the aggregates are non-zero.
fn build_listing_fixture(root: &std::path::Path, count: usize) {
    let conn = Connection::open(root.join("fixture.db")).unwrap();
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
    let now = now_ms();
    for i in 0..count {
        let sid = format!("ses_listing{i:03}0000000000000000000000aa");
        let updated = now - (i as i64) * 1_000;
        conn.execute(
            "INSERT INTO session (id, parent_id, directory, title, time_created, time_updated)
             VALUES (?1, NULL, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                &sid,
                format!("/Users/dev/listing{i:03}"),
                format!("listing session {i}"),
                updated,
                updated
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message (id, session_id, time_created, time_updated, data)
             VALUES (?1, ?2, ?3, ?3, '{\"role\":\"user\",\"time\":{\"created\":1}}')",
            rusqlite::params![format!("lmsg{i:03}"), &sid, updated],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO part (id, message_id, session_id, time_created, time_updated, data)
             VALUES (?1, ?2, ?2, ?3, ?3, ?4)",
            rusqlite::params![
                format!("lpart{i:03}"),
                &sid,
                updated,
                serde_json::json!({"type":"text","text":format!("listing body {i}")}).to_string()
            ],
        )
        .unwrap();
    }
}

/// The pathological row a live store really produced: `count` in-window
/// sessions where the newest one carries `children` subagent children. Each
/// child is itself a session in the window, as in the live store, and every
/// child is stamped older than every parent so the listing's most-recent-first
/// order stays deterministic and the parents are the rows the cap keeps.
fn build_fanout_fixture(root: &std::path::Path, count: usize, children: usize) {
    build_listing_fixture(root, count);
    let conn = Connection::open(root.join("fixture.db")).unwrap();
    let now = now_ms();
    let parent = format!("ses_listing{:03}0000000000000000000000aa", 0);
    for i in 0..children {
        let updated = now - 10_000_000 - (i as i64);
        conn.execute(
            "INSERT INTO session (id, parent_id, directory, title, time_created, time_updated)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            rusqlite::params![
                format!("ses_child{i:05}0000000000000000000aa"),
                &parent,
                format!("/Users/dev/child{i:05}"),
                format!("child session {i}"),
                updated
            ],
        )
        .unwrap();
    }
}

fn spawn() -> (Mcp, common::scratch::ScratchRoot) {
    spawn_fixture(build_fixture)
}

fn spawn_fixture(build: impl FnOnce(&std::path::Path)) -> (Mcp, common::scratch::ScratchRoot) {
    let dir = scratch("mcp_flood");
    build(&dir);
    let cwd = child_cwd("mcp_flood");
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_total-recall"))
        .args(["--harness", "opencode", "mcp"])
        .current_dir(&cwd)
        .env("TOTAL_RECALL_OPENCODE_ROOT", dir.join("fixture.db"))
        .env_remove("INCEPTION_API_KEY")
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
    mcp.send(&serde_json::json!({
        "jsonrpc": "2.0", "id": 0, "method": "initialize",
        "params": {"protocolVersion": "2024-11-05", "capabilities": {},
                   "clientInfo": {"name": "flood-test", "version": "0"}}
    }));
    let _ = mcp.read_until_id(0);
    mcp.send(&serde_json::json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    (mcp, dir)
}

fn reap(mcp: &mut Mcp) {
    mcp.child.kill().ok();
    mcp.child.wait().ok();
    let _ = std::fs::remove_dir_all(&mcp.cwd);
}

fn marker_path(text: &str) -> std::path::PathBuf {
    let line = text
        .lines()
        .find(|l| l.starts_with("full_report: "))
        .expect("marker names the full report path");
    std::path::PathBuf::from(
        line.trim_start_matches("full_report: ")
            .trim()
            .trim_start_matches("file://"),
    )
}

/// The whole listing text, whether it fit under the flood cap or overflowed
/// into the marker's file.
fn whole_listing(text: &str) -> String {
    if text.contains("full_report: ") {
        let path = marker_path(text);
        std::fs::read_to_string(&path).expect("readable overflow file")
    } else {
        text.to_string()
    }
}

/// The text prefix before the EOF marker.
fn head_of(text: &str) -> &str {
    text.split("--- [EOF-TRUNCATED] ---").next().unwrap_or("")
}

/// Every session-scoped tool takes session_id in its served schema.
#[test]
fn every_session_scoped_tool_takes_session_id_and_the_list_is_cut_off() {
    let (mut mcp, _dir) = spawn();
    let tools = mcp.tools_list();
    let names: Vec<&str> = tools
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    let expected = "search";
    let tool = tools
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"].as_str() == Some(expected))
        .unwrap_or_else(|| panic!("{expected} registered"));
    let props = tool["inputSchema"]["properties"].as_object().unwrap();
    assert!(
        props.contains_key("session_id"),
        "{expected} takes session_id"
    );
    assert!(
        !props.contains_key("sessions"),
        "{expected} no sessions array"
    );
    // #140: list_sessions has REAL paging params in its served schema.
    let list_tool = tools
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"].as_str() == Some("list_sessions"))
        .expect("list_sessions registered");
    let list_props = list_tool["inputSchema"]["properties"].as_object().unwrap();
    assert!(
        list_props.contains_key("offset") && list_props.contains_key("limit"),
        "list_sessions serves offset/limit paging: {list_props:?}"
    );
    assert!(
        names.contains(&"line_histogram"),
        "line_histogram is registered"
    );
    reap(&mut mcp);
}

#[test]
fn list_sessions_default_cutoff_is_240_hours() {
    let (mut mcp, _dir) = spawn();
    let (err, text) = mcp.call("list_sessions", serde_json::json!({}));
    assert!(!err, "list_sessions succeeds: {text}");
    // Law 5: the listing is TEXT — a header plus one bullet per row.
    assert!(text.starts_with("# list_sessions — window: 240h"), "{text}");
    assert!(
        text.contains("window_count: 3"),
        "the 240h default holds the three recent sessions: {text}"
    );
    assert!(
        !whole_listing(&text).contains("ses_old"),
        "the epoch-old session is cut off by the 240-hour default"
    );
    assert!(text.contains("ses_alpha"), "the recent session is listed");
    let (err, text) = mcp.call("list_sessions", serde_json::json!({"all": true}));
    assert!(!err, "all: true succeeds: {text}");
    assert!(
        text.contains("--- [EOF-TRUNCATED] ---"),
        "the 20,000-character-title row cannot fit the default budget: the cut text plus the marker return"
    );
    let head = head_of(&text);
    assert!(
        !head.contains("ses_huge"),
        "the huge row cannot fit the default budget: {text}"
    );
    assert!(
        head.contains("ses_alpha"),
        "the lean rows still return: {text}"
    );
    // Law 3 + #149: the marker carries the file:// pointer and next_offset.
    let marker = &text[text.find("--- [EOF-TRUNCATED] ---").unwrap()..];
    assert!(
        marker
            .lines()
            .any(|l| l.starts_with("full_report: file://")),
        "the marker's pointer is a file:// URL: {marker}"
    );
    assert!(
        marker.lines().any(|l| l.starts_with("next_offset: ")),
        "the marker states the continuation offset: {marker}"
    );
    let written = whole_listing(&text);
    assert!(
        written.contains("ses_huge") && written.contains("ses_alpha"),
        "the overflow file carries the rows the budget could not: {written}"
    );
    reap(&mut mcp);
}

/// Over the cap the response is TEXT cut at a line boundary plus the marker —
/// never a torn JSON array, never the marker alone. The marker's file://
/// pointer resolves to the whole listing, and next_offset names the first
/// full-report line not returned (#148/#149).
#[test]
fn an_overflowing_listing_returns_the_cut_text_and_the_pointer_marker() {
    let (mut mcp, _dir) = spawn();
    let (err, text) = mcp.call("list_sessions", serde_json::json!({"max_bytes": 100}));
    assert!(!err, "the overflowing list still succeeds: {text}");
    assert!(
        text.contains("--- [EOF-TRUNCATED] ---"),
        "overflow returns the marker: {text}"
    );
    let head = head_of(&text);
    assert!(
        head.len() <= 100,
        "the cut is at or under the cap: {}",
        head.len()
    );
    // Never torn mid-UTF-8 (the header's em-dash sits past byte 99 here).
    assert!(
        std::str::from_utf8(head.as_bytes()).is_ok(),
        "the cut is on a char boundary"
    );
    assert!(
        !head.trim_start().starts_with('['),
        "the response is text, not a JSON array: {head}"
    );
    let marker = &text[text.find("--- [EOF-TRUNCATED] ---").unwrap()..];
    let pointer_line = marker
        .lines()
        .find(|l| l.starts_with("full_report: "))
        .unwrap();
    assert!(
        pointer_line.contains("file://"),
        "file:// pointer: {pointer_line}"
    );
    let path = marker_path(&text);
    assert!(
        path.is_file(),
        "the pointer resolves to a real file: {path:?}"
    );
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(
        written.contains("ses_huge"),
        "the file carries the whole listing: {path:?}"
    );
    let next_line = marker
        .lines()
        .find(|l| l.starts_with("next_offset: "))
        .unwrap();
    let next: usize = next_line
        .trim_start_matches("next_offset: ")
        .trim()
        .parse()
        .unwrap();
    assert_eq!(
        next,
        head.lines().count() + 1,
        "next_offset is the first line NOT returned: {marker}"
    );
    // The line_histogram companion pages the overflow file from next_offset.
    let (err, lines) = mcp.call(
        "line_histogram",
        serde_json::json!({"file_path": path.to_string_lossy(), "mode": "extract", "start": next, "end": next + 2}),
    );
    assert!(!err, "extract mode succeeds from next_offset: {lines}");
    assert!(
        !lines.trim().is_empty(),
        "extract returns the continuation lines: {lines}"
    );
    reap(&mut mcp);
}

/// The listing cap (the scope contract): the text listing renders as many of
/// the most recent rows of the window as the `max_bytes` budget holds, never
/// more than the 200 rows the store query bounds. A 250-row window over the
/// 16 KiB default overflows into the marker; the file carries every row the
/// layer holds; a wider budget returns everything without a marker.
#[test]
fn list_sessions_renders_the_rows_the_budget_holds() {
    let (mut mcp, _dir) = spawn_fixture(|root| build_listing_fixture(root, 250));
    let (err, text) = mcp.call("list_sessions", serde_json::json!({}));
    assert!(!err, "list_sessions succeeds: {text}");
    assert!(
        text.contains("--- [EOF-TRUNCATED] ---"),
        "250 rows cannot fit 16 KiB: {text}"
    );
    let head = head_of(&text);
    assert!(
        head.len() <= 16_384,
        "the cut fits the default budget: {}",
        head.len()
    );
    assert!(
        head.contains("window_count: 250"),
        "the header states the window: {head}"
    );
    let rows = head.matches("\n- ").count();
    assert!(
        rows > 0 && rows < 200,
        "the budget cut the stream: {rows} rows of 200 held"
    );
    assert!(
        head.contains("ses_listing0000000000000000000000000aa"),
        "the first row is the most recent session: {head}"
    );
    let written = whole_listing(&text);
    assert_eq!(
        written.matches("\n- ").count(),
        200,
        "the file carries every row the layer holds (the 200-row store cap)"
    );
    assert!(
        written.contains("ses_listing1990000000000000000000000aa"),
        "the oldest held row is in the file"
    );

    // A bigger budget buys the whole layer: no marker, every row.
    let (err, wider) = mcp.call("list_sessions", serde_json::json!({"max_bytes": 262_144}));
    assert!(!err, "a wider budget succeeds: {wider}");
    assert!(
        !wider.contains("--- [EOF-TRUNCATED] ---"),
        "262 KiB holds all 200 rows: {wider}"
    );
    assert!(
        wider.contains("window_count: 250"),
        "the window is the same window"
    );
    assert_eq!(
        wider.matches("\n- ").count(),
        200,
        "the wider budget returns every row the layer holds"
    );

    // #140: real paging — offset/limit over the rows, header states the range
    // and the continuation.
    let (err, page) = mcp.call(
        "list_sessions",
        serde_json::json!({"max_bytes": 262_144, "offset": 10, "limit": 5}),
    );
    assert!(!err, "paged call succeeds: {page}");
    assert!(
        page.contains("records 10..15 of 200"),
        "the header states the page: {page}"
    );
    assert!(
        page.contains("next_offset: 15"),
        "the header states the continuation: {page}"
    );
    assert_eq!(
        page.matches("\n- ").count(),
        5,
        "the page holds exactly limit rows"
    );
    let (err, last) = mcp.call(
        "list_sessions",
        serde_json::json!({"max_bytes": 262_144, "offset": 195, "limit": 10}),
    );
    assert!(!err, "{last}");
    assert!(last.contains("records 195..200 of 200"), "{last}");
    assert!(
        last.contains("next_offset: none — fully covered"),
        "the last page says it is fully covered: {last}"
    );
    reap(&mut mcp);
}

/// A budget too small for even the first row still overflows fail-closed:
/// the marker points at the file carrying the whole listing.
#[test]
fn a_budget_too_small_for_one_row_leaves_the_rows_in_the_file() {
    let (mut mcp, _dir) = spawn();
    let (err, text) = mcp.call("list_sessions", serde_json::json!({"max_bytes": 100}));
    assert!(!err, "the oversized listing still succeeds: {text}");
    assert!(
        text.contains("--- [EOF-TRUNCATED] ---"),
        "a row larger than the budget overflows: {text}"
    );
    let written = whole_listing(&text);
    assert!(
        written.contains("ses_huge000000000000000000000000d"),
        "the overflow file carries the rows the budget could not: {written}"
    );
    reap(&mut mcp);
}

/// The store shape that made the default listing useless: a session that
/// accumulated subagent children. The text row states the true child count,
/// and the budget — not any per-row blowout — ends the listing.
#[test]
fn one_row_with_a_child_fanout_cannot_spend_the_whole_listing_budget() {
    let (mut mcp, _dir) = spawn_fixture(|root| build_fanout_fixture(root, 200, 300));
    let (err, text) = mcp.call("list_sessions", serde_json::json!({}));
    assert!(!err, "list_sessions succeeds: {text}");
    assert!(
        text.contains("--- [EOF-TRUNCATED] ---"),
        "500 rows cannot fit 16 KiB: {text}"
    );
    let head = head_of(&text);
    assert!(
        head.len() <= 16_384,
        "the cut fits the default budget: {}",
        head.len()
    );
    assert!(
        head.contains("window_count: 500"),
        "the window holds the 200 parents and the 300 children"
    );
    let rows = head.matches("\n- ").count();
    assert!(
        rows > 0 && rows < 200,
        "the budget ends the listing: {rows} rows"
    );
    // The fan-out parent row states the true child count in the text row.
    let parent_line = head
        .lines()
        .find(|l| l.contains("ses_listing0000000000000000000000000aa"))
        .expect("the newest parent is the first rendered row");
    assert!(
        parent_line.contains("children: 300"),
        "the row states the true child count: {parent_line}"
    );
    assert!(
        parent_line.len() < 2048,
        "a 300-child row stays a row: {parent_line}"
    );
    reap(&mut mcp);
}

/// The pathological row taken to its limit: one session with five thousand
/// children. The listing is still a listing — the count is stated in the row,
/// and the response fits its own budget rule (cut + marker) rather than
/// blowing up.
#[test]
fn one_row_with_five_thousand_children_still_returns_a_listing() {
    let (mut mcp, _dir) = spawn_fixture(|root| build_fanout_fixture(root, 1, 5_000));
    let (err, text) = mcp.call("list_sessions", serde_json::json!({}));
    assert!(!err, "list_sessions succeeds: {text}");
    assert!(
        text.contains("--- [EOF-TRUNCATED] ---"),
        "5,001 rows cannot fit 16 KiB: {text}"
    );
    let head = head_of(&text);
    assert!(
        head.len() <= 16_384,
        "the cut fits the default budget: {}",
        head.len()
    );
    let parent_line = head
        .lines()
        .find(|l| l.contains("ses_listing0000000000000000000000000aa"))
        .expect("the parent is rendered — the newest row leads the stream");
    assert!(
        parent_line.contains("children: 5000"),
        "the true count is stated: {parent_line}"
    );
    let written = whole_listing(&text);
    assert_eq!(
        written.matches("\n- ").count(),
        200,
        "the file carries the 200 rows the store query bounds (the window's 5,001 rows exceed the layer cap)"
    );
    reap(&mut mcp);
}
