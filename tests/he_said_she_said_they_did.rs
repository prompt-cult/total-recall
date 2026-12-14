//! The `he_said_she_said_they_did` MCP tool, proven through the real stdio
//! server against an opencode fixture store: HE SAID is verbatim user text
//! (synthetic parts skipped, compaction markers excluded), SHE SAID is
//! assistant text only (no reasoning, no tool results), THEY DID is every
//! action without its result (built-in, MCP-ish and todo tool calls alike)
//! with compaction boundaries inline, and the context section carries the
//! period, the compaction points and the summary-cache blocks. Written RED.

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

/// One session (newest) carrying every part kind the report distinguishes:
/// user text, synthetic text, reasoning, assistant text, a bash tool call
/// with its result, an MCP-ish tool call, a todo tool call, and a compaction
/// part. A second, older session makes the most-recent resolution real.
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

    let sessions: Vec<(&str, &str, &str, i64)> = vec![
        (
            "ses_alpha0000000000000000000000aa",
            "/Users/dev/alpha",
            "alpha session",
            now,
        ),
        (
            "ses_beta000000000000000000000000bb",
            "/Users/dev/beta",
            "beta session",
            now - 86_400_000,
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

    // alpha: one message per part kind, in time order; the role lives in the
    // message data, the timestamp in `time.created`.
    let msgs: Vec<(&str, &str, &str, i64)> = vec![
        (
            "amsg1",
            "ses_alpha0000000000000000000000aa",
            "user",
            now - 600_000,
        ),
        (
            "amsg2",
            "ses_alpha0000000000000000000000aa",
            "assistant",
            now - 500_000,
        ),
        (
            "amsg3",
            "ses_beta000000000000000000000000bb",
            "user",
            now - 86_400_000,
        ),
    ];
    for (id, sid, role, t) in &msgs {
        conn.execute(
            "INSERT INTO message (id, session_id, time_created, time_updated, data)
             VALUES (?1, ?2, ?3, ?3, ?4)",
            rusqlite::params![
                id,
                sid,
                t,
                serde_json::json!({"role": role, "time": {"created": t}}).to_string()
            ],
        )
        .unwrap();
    }

    let sid = "ses_alpha0000000000000000000000aa";
    let parts: Vec<(&str, &str, &str, i64, String)> = vec![
        // user text, verbatim
        ("apart1", "amsg1", sid, now - 600_000,
         serde_json::json!({"type":"text","text":"Please run git status for me"}).to_string()),
        // synthetic text part: HE SAID skips it
        ("apart2", "amsg1", sid, now - 590_000,
         serde_json::json!({"type":"text","synthetic":true,"text":"environment hint injected"}).to_string()),
        // assistant text: SHE SAID shows it
        ("apart3", "amsg2", sid, now - 500_000,
         serde_json::json!({"type":"text","text":"Here is the branch state for you"}).to_string()),
        // reasoning: SHE SAID never shows it
        ("apart4", "amsg2", sid, now - 490_000,
         serde_json::json!({"type":"reasoning","text":"reasoning about the branch"}).to_string()),
        // built-in tool call + its result: THEY DID shows the call, not "status output"
        ("apart5", "amsg2", sid, now - 480_000,
         serde_json::json!({"type":"tool","tool":"bash","state":{"status":"completed",
             "input":{"command":"git status"},"output":"status output the build was clean"}}).to_string()),
        // an MCP-ish tool call: anything tool-like is an action
        ("apart6", "amsg2", sid, now - 470_000,
         serde_json::json!({"type":"tool","tool":"search",
             "state":{"status":"completed","input":{"query":"branch"},"output":"hits"}}).to_string()),
        // a todo action: also just a tool-like part
        ("apart7", "amsg2", sid, now - 460_000,
         serde_json::json!({"type":"tool","tool":"todowrite",
             "state":{"status":"completed","input":{"todos":["item00: ship"]},"output":"todo list written"}}).to_string()),
        // OpenCode-native edit input: path/oldString must not render as ?/0.
        ("apart9", "amsg2", sid, now - 440_000,
         serde_json::json!({"type":"tool","tool":"edit",
             "state":{"status":"completed","input":{"path":"src/main.rs","oldString":"before","newString":"after"},
                      "output":"edit applied"}}).to_string()),
        // compaction part: the boundary, inline in THEY DID
        ("apart8", "amsg2", sid, now - 450_000,
         serde_json::json!({"type":"compaction"}).to_string()),
    ];
    for (id, mid, psid, t, data) in parts {
        conn.execute(
            "INSERT INTO part (id, message_id, session_id, time_created, time_updated, data)
             VALUES (?1, ?2, ?3, ?4, ?4, ?5)",
            rusqlite::params![id, mid, psid, t, data],
        )
        .unwrap();
    }

    // beta: one user text so the most-recent resolution is observable
    conn.execute(
        "INSERT INTO part (id, message_id, session_id, time_created, time_updated, data)
         VALUES ('bpart1', 'amsg3', 'ses_beta000000000000000000000000bb', ?1, ?1,
                 '{\"type\":\"text\",\"text\":\"git in beta\"}')",
        [now - 86_400_000],
    )
    .unwrap();
}

/// A pre-seeded summary-cache ledger for alpha: blocks 1..=2 summarised, so
/// the context section reports the ranges and the high watermark (id 3).
fn seed_ledger(root: &std::path::Path) {
    let cache = root.join(".tr_cache");
    std::fs::create_dir_all(&cache).unwrap();
    let ledger = cache.join("tr_ses_alpha0000000000000000000000aa_summary.csv");
    std::fs::write(
        ledger,
        format!(
            "1,{ts},2,{ts},1,0,0,0,40,10,{part}\n",
            ts = "2020-01-01T00:00:00Z",
            part = root.join(".tr_cache").join("parts_p0.bin").display()
        ),
    )
    .unwrap();
}

struct Mcp {
    child: std::process::Child,
    reader: std::io::BufReader<std::process::ChildStdout>,
    stdin: std::process::ChildStdin,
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

fn spawn() -> (Mcp, common::scratch::ScratchRoot) {
    let dir = scratch("he_said_she_said");
    build_fixture(&dir);
    seed_ledger(&dir);
    let cwd = child_cwd("he_said_she_said");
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
        next: 1,
    };
    mcp.send(&serde_json::json!({
        "jsonrpc": "2.0", "id": 0, "method": "initialize",
        "params": {"protocolVersion": "2024-11-05", "capabilities": {},
                   "clientInfo": {"name": "he-said-test", "version": "0"}}
    }));
    let _ = mcp.read_until_id(0);
    mcp.send(&serde_json::json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    (mcp, dir)
}

fn reap(mcp: &mut Mcp) {
    mcp.child.kill().ok();
    mcp.child.wait().ok();
}

fn call_he_said(mcp: &mut Mcp, args: Value) -> (bool, String) {
    mcp.call("he_said_she_said_they_did", args)
}

/// The whole record stream, whether it fit under the flood cap or overflowed
/// into the marker's file.
fn whole_stream(text: &str) -> String {
    if let Some(m) = common::text::marker(text) {
        std::fs::read_to_string(&m.5).expect("readable overflow file")
    } else {
        text.to_string()
    }
}

/// The text report, parsed into (header lines, HE SAID bullets, SHE SAID
/// bullets, THEY DID bullets).
fn parsed_stream(text: &str) -> (String, Vec<String>, Vec<String>, Vec<String>) {
    let header = common::text::header(text);
    assert!(
        header.contains("he_said_she_said_they_did"),
        "the header names the report: {header}"
    );
    let mut he = Vec::new();
    let mut she = Vec::new();
    let mut did = Vec::new();
    let mut section = "";
    for line in text.lines() {
        if let Some(name) = line.strip_prefix("## ") {
            section = name;
            continue;
        }
        if line.starts_with("- ") {
            let body = line.trim_start_matches("- ");
            match section {
                "HE SAID" => he.push(body.to_string()),
                "SHE SAID" => she.push(body.to_string()),
                "THEY DID" => did.push(body.to_string()),
                _ => {}
            }
        }
    }
    (header, he, she, did)
}

#[test]
fn tool_is_registered() {
    let (mut mcp, _dir) = spawn();
    let tools = mcp.tools_list();
    let names: Vec<&str> = tools
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(
        names.contains(&"he_said_she_said_they_did"),
        "he_said_she_said_they_did is registered in tools/list: {names:?}"
    );
    reap(&mut mcp);
}

#[test]
fn he_said_is_verbatim_user_text_without_synthetic_parts() {
    let (mut mcp, _dir) = spawn();
    let (err, text) = call_he_said(&mut mcp, serde_json::json!({"session_id": "ses_alpha"}));
    assert!(!err, "call succeeds: {text}");
    let (header, he_said, _she, _did) = parsed_stream(&text);
    let _ = header;
    assert!(
        he_said
            .iter()
            .any(|r| r.contains("Please run git status for me")),
        "verbatim user text: {he_said:?}"
    );
    assert!(
        he_said
            .iter()
            .all(|r| !r.contains("environment hint injected")),
        "synthetic part is skipped: {he_said:?}"
    );
    assert!(
        he_said.iter().all(|r| !r.contains("context compaction")),
        "the injected compaction marker is not HE SAID content: {he_said:?}"
    );
    for record in &he_said {
        assert!(
            record.contains(" | "),
            "each bullet carries its ts: {record}"
        );
    }
    reap(&mut mcp);
}

#[test]
fn she_said_is_assistant_text_only() {
    let (mut mcp, _dir) = spawn();
    let (err, text) = call_he_said(&mut mcp, serde_json::json!({"session_id": "ses_alpha"}));
    assert!(!err, "call succeeds: {text}");
    let (_header, _he, she_said, _did) = parsed_stream(&text);
    assert!(
        she_said
            .iter()
            .any(|r| r.contains("Here is the branch state for you")),
        "assistant text: {she_said:?}"
    );
    let all = whole_stream(&text);
    let she_section = all
        .split("## SHE SAID")
        .nth(1)
        .unwrap_or("")
        .split("## ")
        .next()
        .unwrap_or("");
    assert!(
        !she_section.contains("reasoning about the branch"),
        "thinking must never appear in SHE SAID: {she_section}"
    );
    assert!(
        !she_section.contains("status output the build was clean"),
        "tool results must never appear in SHE SAID: {she_section}"
    );
    reap(&mut mcp);
}

#[test]
fn opencode_edit_summary_retains_native_path_and_replacement_size() {
    assert_eq!(
        total_recall::summarize_tool_call(
            "edit",
            r#"{"path":"src/main.rs","oldString":"before","newString":"after"}"#,
        ),
        "edit(src/main.rs, 6 chars replaced)",
    );
}

#[test]
fn they_did_is_every_action_without_results() {
    let (mut mcp, _dir) = spawn();
    let (err, text) = call_he_said(&mut mcp, serde_json::json!({"session_id": "ses_alpha"}));
    assert!(!err, "call succeeds: {text}");
    let (_header, _he, _she, they_did) = parsed_stream(&text);
    assert!(
        they_did.iter().any(|c| c.contains("bash: git status")),
        "built-in call by name+args: {they_did:?}"
    );
    assert!(
        they_did.iter().any(|c| c.contains("search(")),
        "MCP-style call: {they_did:?}"
    );
    assert!(
        they_did.iter().any(|c| c.contains("todowrite(")),
        "todo action: {they_did:?}"
    );
    assert!(
        they_did
            .iter()
            .any(|c| c.contains("edit(src/main.rs, 6 chars replaced)")),
        "OpenCode-native edit path and replacement size survive: {they_did:?}"
    );
    assert!(
        they_did
            .iter()
            .all(|c| !c.contains("status output the build was clean")),
        "tool result never appears in THEY DID: {they_did:?}"
    );
    reap(&mut mcp);
}

#[test]
fn compaction_boundary_is_inline() {
    let (mut mcp, _dir) = spawn();
    let (err, text) = call_he_said(&mut mcp, serde_json::json!({"session_id": "ses_alpha"}));
    assert!(!err, "call succeeds: {text}");
    let (header, _he, _she, they_did) = parsed_stream(&text);
    let _ = header;
    let boundary = they_did
        .iter()
        .find(|c| c.contains("compaction boundary at message"))
        .expect("the boundary is inline in THEY DID: {they_did:?}");
    assert!(
        boundary.contains("compaction boundary at message "),
        "the boundary names its 1-based message id: {boundary}"
    );
    reap(&mut mcp);
}

#[test]
fn context_carries_period_compaction_points_and_cache() {
    let (mut mcp, _dir) = spawn();
    let (err, text) = call_he_said(&mut mcp, serde_json::json!({"session_id": "ses_alpha"}));
    assert!(!err, "call succeeds: {text}");
    let (header, _he, _she, _did) = parsed_stream(&text);
    // The period: bounded by first and last message timestamps.
    assert!(
        header.contains("period: ") && header.contains("messages: "),
        "the period and message count are stated in the header: {header}"
    );
    // The summary-cache ledger was seeded with one block 1..=2, so the header
    // names the block and the high watermark (3): summarise_from id guarded.
    assert!(header.contains("compaction_points: [7]"), "{header}");
    assert!(header.contains("cache_blocks: [1..=2]"), "{header}");
    assert!(
        header.contains("watermark: 3"),
        "the first unsummarised id is stated: {header}"
    );
    reap(&mut mcp);
}

#[test]
fn empty_session_id_resolves_the_most_recent_session() {
    let (mut mcp, _dir) = spawn();
    let (err, text) = call_he_said(&mut mcp, serde_json::json!({}));
    assert!(!err, "call succeeds: {text}");
    let (header, _he, _she, _did) = parsed_stream(&text);
    assert!(
        header.contains("ses_alpha0000000000000000000000aa"),
        "the newest session is served by default: {header}"
    );
    assert!(
        !whole_stream(&text).contains("git in beta"),
        "one report is one session"
    );
    reap(&mut mcp);
}

#[test]
fn flood_control_eof_marker_names_the_overflow_file() {
    let (mut mcp, _dir) = spawn();
    let (err, text) = call_he_said(
        &mut mcp,
        serde_json::json!({"session_id": "ses_alpha", "max_bytes": 100}),
    );
    assert!(!err, "overflow is not an error: {text}");
    let (head, tool, _rb, _tb, _tl, path, next) =
        common::text::marker(&text).expect("the EOF marker with its file:// pointer");
    assert_eq!(tool, "he_said_she_said_they_did");
    assert!(head.len() <= 100, "the cut is at or under the cap");
    assert!(
        std::path::Path::new(&path).is_file(),
        "the pointer resolves: {path}"
    );
    assert!(next > 1, "next_offset stated: {next}");
    let written = whole_stream(&text);
    assert!(
        written.contains("## HE SAID"),
        "the file carries the whole report: {path}"
    );
    reap(&mut mcp);
}

#[test]
fn max_bytes_out_of_range_is_a_bound_error() {
    let (mut mcp, _dir) = spawn();
    let (err, text) = call_he_said(
        &mut mcp,
        serde_json::json!({"session_id": "ses_alpha", "max_bytes": 0}),
    );
    assert!(err, "out-of-range max_bytes is an error");
    assert!(
        text.contains("max_bytes") && text.contains("1 to 8388608"),
        "the bound is stated in the house form: {text}"
    );
    reap(&mut mcp);
}

/// The CLI exposes the same report the MCP tool serves: the same JSONL
/// record stream on stdout, one record per line. Proven against
/// the sanitised codex fixture store shipped with the repo.
#[test]
fn cli_action_mirrors_the_mcp_report() {
    use std::process::Command;

    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("rollouts/codex_sessions")
        .to_string_lossy()
        .to_string();
    let session = "01aa1111-2222-3333-4444-555566667777";
    let out = Command::new(env!("CARGO_BIN_EXE_total-recall"))
        .args([
            "--harness",
            "codex",
            "--session",
            session,
            "he-said-she-said-they-did",
        ])
        .current_dir(child_cwd("he-said-cli"))
        .env("TOTAL_RECALL_CODEX_ROOT", &root)
        .env_remove("INCEPTION_API_KEY")
        .env_remove("MISTRAL_API_KEY")
        .output()
        .expect("binary ran");
    assert!(
        out.status.success(),
        "exit ok, stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let (header, he, _she, did) = parsed_stream(&stdout);
    assert!(header.contains("he_said_she_said_they_did"), "{header}");
    assert!(header.contains("(codex)"), "{header}");
    assert!(!he.is_empty(), "HE SAID section present");
    assert!(
        did.iter().any(|c| c.contains("compaction boundary")),
        "boundary inline: {did:?}"
    );
}
