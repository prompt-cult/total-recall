//! Black-box contract for the slice-3 summary machinery (GH #89 laws 1-3,
//! 6-7 + the #133/#134 fixes), proven through the CLI and MCP surfaces
//! against fixture stores only:
//!
//! - `summary_cache` / `summarise_from` / `cache_delete_latest` /
//!   `prior_period_summary` read through the columnar pipeline: the
//!   per-harness parquet intermediate is materialized at its deterministic
//!   address before the store read;
//! - the summary ledger is law-2-checked against the session's source clock:
//!   a fresh ledger serves its blocks, a stale one (source clock past the
//!   ledger's write clock) reads as absent — dropped, coverage restarting at
//!   id 1 — never trusted;
//! - block records carry the honest prompt accounting (#134): raw slice
//!   figures AND the prompt bytes/tokens actually sent AND the clipping
//!   policy, in the ledger row, the `summary_cache` meta, and the footer;
//! - `summarise_from`'s guard names the expected first unsummarised id without
//!   any LLM call, and a fully covered tail serves the cache with no LLM call
//!   even in a vendor-free build.

mod common;

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

const SESSION_ID: &str = "session_20261211_120000_abcdef01";
const SESSION_PARTIAL: &str = "abcdef01";

fn store(root: &Path) -> PathBuf {
    root.join("vibe_sessions")
}

fn session_dir(root: &Path) -> PathBuf {
    store(root).join(SESSION_ID)
}

fn payload_path(root: &Path) -> PathBuf {
    session_dir(root).join("messages.jsonl")
}

/// One user message + one assistant message, so the session is non-empty.
fn payload(root: &Path) -> PathBuf {
    let dir = session_dir(root);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("meta.json"),
        serde_json::to_string(&json!({
            "title":"summary pipeline contract",
            "start_time":"2026-12-11T12:00:00Z",
            "end_time":"2026-12-11T12:00:00Z",
            "environment":{"working_directory":"/fixture"}
        }))
        .unwrap(),
    )
    .unwrap();
    let path = payload_path(root);
    std::fs::write(
        &path,
        concat!(
            "{\"role\":\"user\",\"content\":\"first contract message\",\"tool_calls_summary\":[],\"timestamp\":\"2026-12-11T12:00:00Z\",\"injected\":false}\n",
            "{\"role\":\"assistant\",\"content\":\"first reply\",\"tool_calls_summary\":[],\"timestamp\":\"2026-12-11T12:01:00Z\",\"injected\":false}\n",
        ),
    )
    .unwrap();
    path
}

fn cache_root(root: &Path) -> PathBuf {
    root.join(".tr_cache")
}

fn ledger(root: &Path) -> PathBuf {
    cache_root(root).join(format!("tr_{SESSION_ID}_summary.csv"))
}

/// Seed a fresh, valid 14-column ledger row covering ids 1..=2, plus its
/// meta sidecar stamped now. Returns nothing; the row carries the prompt
/// accounting trio.
fn seed_fresh_ledger(root: &Path) {
    std::fs::create_dir_all(cache_root(root)).unwrap();
    std::fs::write(
        ledger(root),
        format!(
            "1,2026-12-11T12:00:00Z,2,2026-12-11T12:01:00Z,1,1,0,0,24,6,{part},900,225,{clip}\n",
            part = cache_root(root)
                .join(format!("tr_{SESSION_ID}_summary_parts"))
                .join("part_001_002.md")
                .display(),
            clip = total_recall::CLIP_POLICY,
        ),
    )
    .unwrap();
    let part = cache_root(root)
        .join(format!("tr_{SESSION_ID}_summary_parts"))
        .join("part_001_002.md");
    std::fs::create_dir_all(part.parent().unwrap()).unwrap();
    std::fs::write(&part, "CACHED part one").unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    std::fs::write(
        cache_root(root).join(format!("tr_{SESSION_ID}_summary.meta.json")),
        json!({"written_at": now, "source_max": 0}).to_string(),
    )
    .unwrap();
}

/// The per-harness columnar intermediate exists after any routed read.
fn assert_intermediate(root: &Path) {
    let artifact = root
        .join(".tr_intermediates")
        .join("vibe")
        .join(format!("{SESSION_ID}.parquet"));
    assert!(artifact.is_file(), "read-through artifact: {artifact:?}");
    assert!(
        !root.join(".tantivy").exists(),
        "no shadow index root may exist"
    );
}

fn child_cwd(tag: &str) -> PathBuf {
    common::scratch::child_cwd(tag)
}

fn assert_clean_child_env(command: &mut std::process::Command) {
    command
        .env_remove("INCEPTION_API_KEY")
        .env_remove("MISTRAL_API_KEY")
        .env_remove("HARNESS")
        .env_remove("TOTAL_RECALL_VIBE_ROOT");
}

fn run(root: &Path, args: &[&str]) -> std::process::Output {
    let cwd = child_cwd("summary_pipeline_cli");
    let mut process = std::process::Command::new(env!("CARGO_BIN_EXE_total-recall"));
    process
        .arg("--harness")
        .arg("vibe")
        .arg("--root")
        .arg(store(root))
        .args(args)
        .current_dir(&cwd);
    assert_clean_child_env(&mut process);
    let output = process.output().expect("run total-recall");
    let _ = std::fs::remove_dir_all(cwd);
    output
}

/// The CLI `summary-cache` command is re-homed onto the columnar pipeline:
/// it materializes the per-harness parquet before reading the store, and a
/// fresh seeded ledger is served with its honest prompt accounting.
#[test]
fn cli_summary_cache_reads_through_the_pipeline_and_serves_the_ledger() {
    let root = common::scratch::scratch("summary_pipeline_cli_fresh");
    let _path = payload(&root);
    seed_fresh_ledger(&root);

    let output = run(&root, &["--session", SESSION_PARTIAL, "summary-cache"]);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let status: Value = serde_json::from_str(&stdout).expect("the status is JSON");
    assert_eq!(status["session_id"], SESSION_ID);
    let blocks = status["blocks"].as_array().expect("blocks array");
    assert_eq!(blocks.len(), 1, "the fresh ledger is valid: {status}");
    assert_eq!(blocks[0]["from_id"], 1);
    assert_eq!(blocks[0]["to_id"], 2);
    // #134: the row carries the prompt actually sent, not just the raw slice.
    assert_eq!(blocks[0]["chars"], 24, "raw slice chars: {status}");
    assert_eq!(
        blocks[0]["prompt_chars"], 900,
        "prompt bytes sent: {status}"
    );
    assert_eq!(blocks[0]["prompt_tokens_est"], 225);
    assert_eq!(blocks[0]["clip"], total_recall::CLIP_POLICY);
    assert_eq!(
        status["tail"],
        Value::Null,
        "everything is covered: {status}"
    );
    assert_intermediate(&root);
}

/// Law 2 on the ledger: push the source clock (the payload's mtime) past the
/// ledger's write clock — the seeded cache is stale, so it reads as absent
/// and coverage restarts at id 1. The CLI never trusts the stale ledger.
#[test]
fn cli_summary_cache_drops_a_stale_ledger() {
    let root = common::scratch::scratch("summary_pipeline_cli_stale");
    let path = payload(&root);
    seed_fresh_ledger(&root);

    // Source clock into the future: past the ledger's write clock.
    let future = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(future)
        .unwrap();

    let output = run(&root, &["--session", SESSION_PARTIAL, "summary-cache"]);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let status: Value = serde_json::from_str(&stdout).expect("the status is JSON");
    assert_eq!(
        status["blocks"].as_array().map(Vec::len),
        Some(0),
        "a stale ledger is invalid, not trusted: {status}"
    );
    assert_eq!(
        status["tail"]["from_id"], 1,
        "coverage restarts at id 1: {status}"
    );
    assert!(!ledger(&root).exists(), "the stale ledger file is dropped");
    assert_intermediate(&root);
}

struct Mcp {
    child: std::process::Child,
    reader: std::io::BufReader<std::process::ChildStdout>,
    stdin: std::process::ChildStdin,
    root: PathBuf,
    cwd: PathBuf,
    _scratch: common::scratch::ScratchRoot,
    next: u64,
}

impl Mcp {
    fn spawn() -> Self {
        let root = common::scratch::scratch("summary_pipeline_mcp");
        payload(&root);
        let root_path = root.to_path_buf();
        let cwd = child_cwd("summary_pipeline_mcp");
        let mut process = std::process::Command::new(env!("CARGO_BIN_EXE_total-recall"));
        process
            .arg("--harness")
            .arg("vibe")
            .arg("--root")
            .arg(store(&root_path))
            .arg("mcp")
            .current_dir(&cwd);
        assert_clean_child_env(&mut process);
        let mut child = process
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let reader = std::io::BufReader::new(child.stdout.take().unwrap());
        let stdin = child.stdin.take().unwrap();
        let mut mcp = Self {
            child,
            reader,
            stdin,
            root: root_path,
            cwd,
            _scratch: root,
            next: 1,
        };
        mcp.send(json!({"jsonrpc":"2.0","id":0,"method":"initialize",
            "params":{"protocolVersion":"2024-11-05","capabilities":{},
                      "clientInfo":{"name":"summary-pipeline-test","version":"0"}}}));
        mcp.read_until_id(0);
        mcp.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        mcp
    }

    fn send(&mut self, value: Value) {
        writeln!(self.stdin, "{value}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn read_until_id(&mut self, id: u64) -> Value {
        loop {
            let mut line = String::new();
            self.reader.read_line(&mut line).unwrap();
            assert!(!line.trim().is_empty(), "MCP closed stdout for {id}");
            if let Ok(value) = serde_json::from_str::<Value>(&line)
                && value["id"].as_u64() == Some(id)
            {
                return value;
            }
        }
    }

    fn call(&mut self, tool: &str, args: Value) -> (bool, String) {
        let id = self.next;
        self.next += 1;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
                         "params":{"name":tool,"arguments":args}}));
        let response = self.read_until_id(id);
        (
            response["result"]["isError"].as_bool().unwrap_or(false),
            response["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        )
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
        let _ = std::fs::remove_dir_all(&self.cwd);
    }
}

/// MCP `summary_cache` serves the law-2-valid ledger as meta + block records,
/// the meta naming the clipping policy and each block carrying the raw AND
/// prompt figure pairs (#134); the read-through materialized the parquet.
#[test]
fn mcp_summary_cache_serves_valid_ledger_with_prompt_accounting() {
    let mut mcp = Mcp::spawn();
    seed_fresh_ledger(&mcp.root);

    let (err, text) = mcp.call("summary_cache", json!({"session_id": SESSION_PARTIAL}));
    assert!(!err, "{text}");
    let records: Value = serde_json::from_str(&text).unwrap();
    let array = records.as_array().expect("record array");
    assert_eq!(array[0]["type"], "meta");
    assert_eq!(array[0]["tool"], "summary_cache");
    assert_eq!(
        array[0]["clip_policy"],
        total_recall::CLIP_POLICY_HUMAN,
        "the meta names the clipping policy in force: {}",
        array[0]
    );
    assert_eq!(array[0]["tail"], Value::Null, "all covered: {records}");
    assert_eq!(array[1]["type"], "block");
    assert_eq!(array[1]["from_id"], 1);
    assert_eq!(array[1]["to_id"], 2);
    assert_eq!(
        array[1]["prompt_chars"], 900,
        "prompt bytes sent: {records}"
    );
    assert_eq!(array[1]["prompt_tokens_est"], 225);
    assert_eq!(array[1]["clip"], total_recall::CLIP_POLICY);
    assert_intermediate(&mcp.root);
}

/// MCP `summarise_from` never reaches the LLM on a guard violation: the
/// error names the expected first unsummarised id. With a fully covered,
/// fresh ledger it serves the cache with no LLM call at all — even in a
/// vendor-free build.
#[test]
fn mcp_summarise_from_guard_and_covered_tail_need_no_llm() {
    let mut mcp = Mcp::spawn();
    seed_fresh_ledger(&mcp.root);

    // Wrong from_id: house-form error naming the expected id (2 messages
    // covered through id 2, so the expected id is 3).
    let (err, text) = mcp.call(
        "summarise_from",
        json!({"session_id": SESSION_PARTIAL, "from_id": 1}),
    );
    assert!(err, "a wrong from_id is a tool error: {text}");
    assert!(
        text.contains("expected `from_id` is 3"),
        "the error names the expected id: {text}"
    );
    assert!(
        !text.contains("not compiled into this build"),
        "the guard fires before any provider: {text}"
    );

    // Covered tail: from_id = 3 = one past the last block's to_id serves the
    // cached composition without an LLM call.
    let (err, text) = mcp.call(
        "summarise_from",
        json!({"session_id": SESSION_PARTIAL, "from_id": 3}),
    );
    assert!(!err, "a covered tail serves the cache: {text}");
    assert!(text.contains("CACHED part one"), "{text}");
    // #134: the footer states both figure pairs and the policy.
    assert!(
        text.contains("raw 24 chars / 6 est tokens -> prompt 900 bytes / 225 est tokens"),
        "the footer states raw and prompt pairs: {text}"
    );
    assert!(
        text.contains(total_recall::CLIP_POLICY_HUMAN),
        "the footer names the clipping policy: {text}"
    );
    assert_intermediate(&mcp.root);
}

/// A stale ledger (source clock past the write clock) is absent over MCP too:
/// `summary_cache` reports no blocks and the tail restarting at 1, and
/// `cache_delete_latest` is the house-form "nothing to delete" error —
/// nothing is rolled back from an untrusted ledger.
#[test]
fn mcp_stale_ledger_reads_as_absent() {
    let mut mcp = Mcp::spawn();
    seed_fresh_ledger(&mcp.root);
    let future = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
    std::fs::File::options()
        .write(true)
        .open(payload_path(&mcp.root))
        .unwrap()
        .set_modified(future)
        .unwrap();

    let (err, text) = mcp.call("summary_cache", json!({"session_id": SESSION_PARTIAL}));
    assert!(!err, "{text}");
    let records: Value = serde_json::from_str(&text).unwrap();
    let array = records.as_array().expect("record array");
    let block_records = array.iter().filter(|r| r["type"] == "block").count();
    assert_eq!(block_records, 0, "stale ledger serves no blocks: {records}");
    assert_eq!(
        array[0]["tail"]["from_id"], 1,
        "tail restarts at 1: {records}"
    );

    let (err, text) = mcp.call(
        "cache_delete_latest",
        json!({"session_id": SESSION_PARTIAL}),
    );
    assert!(err, "nothing to roll back from an absent ledger: {text}");
    assert!(text.contains("no cached blocks"), "{text}");
}
