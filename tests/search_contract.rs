//! Black-box contract for the re-homed `search` command (GH #89 slice 2,
//! amended by GH #170): full-text search over sessions with NO shadow index —
//! the session is selected from the LIVE session map, gated on the indexed
//! store (the per-harness columnar intermediate covering the source clock),
//! then the query tokens are matched against the store's messages. Contracts
//! proven here, against a fixture store, through the CLI and MCP surfaces
//! only:
//!
//! - a search against an unindexed session fails with the house
//!   `unindexed session` error naming fast-check (and index) — never empty
//!   results — on the CLI and the MCP `search` tool alike;
//! - a search against indexed sessions behaves exactly as before, and never
//!   creates a `.tantivy` directory — the intermediate lives under
//!   `.tr_intermediates`;
//! - a changed payload goes stale and errors the same way; a fresh
//!   read-through index surfaces the new content (the law-2 clock check is
//!   the only freshness regime);
//! - the MCP `search` tool returns the record array (meta + hit records) and
//!   names unmatched session ids in `unmatched`; the removed index tools are
//!   absent from tools/list;
//! - an empty query is a tool error, never a flood.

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

fn adapter(root: &Path) -> total_recall::VibeAdapter {
    total_recall::VibeAdapter::with_root(store(root))
}

fn payload_path(root: &Path) -> PathBuf {
    session_dir(root).join("messages.jsonl")
}

fn payload(root: &Path, text: &str) -> PathBuf {
    let dir = session_dir(root);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("meta.json"),
        serde_json::to_string(&json!({
            "title":"search contract",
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
        format!(
            "{}\n",
            json!({"role":"user","content":text,"tool_calls_summary":[],
                   "timestamp":"2026-12-11T12:00:00Z","injected":false})
        ),
    )
    .unwrap();
    path
}

/// The shadow-index machinery is gone: no `.tantivy` ever appears, and the
/// columnar intermediate lives at its deterministic co-located address.
fn assert_no_shadow_index(root: &Path) {
    assert!(
        !root.join(".tantivy").exists(),
        "search must never create the deleted shadow index root"
    );
}

fn assert_intermediate(root: &Path) {
    let artifact = root
        .join(".tr_intermediates")
        .join("vibe")
        .join(format!("{SESSION_ID}.parquet"));
    assert!(
        artifact.is_file(),
        "the read-through materialized the per-harness parquet: {artifact:?}"
    );
}

/// "Index it": materialize the per-harness columnar intermediate through the
/// read pipeline — what any read command's read-through does. `search` itself
/// reads only the indexed store and never builds one.
fn index_session(root: &Path) {
    let adapter = adapter(root);
    total_recall::read_pipeline::ReadPipeline::new(&adapter)
        .read_through(SESSION_ID)
        .expect("index the fixture session");
}

/// Child working directory outside the repo: dotenv must never walk up to
/// the developer's .env from a spawned total-recall process.
fn child_cwd(tag: &str) -> PathBuf {
    common::scratch::child_cwd(tag)
}

fn assert_clean_child_env(command: &mut std::process::Command) {
    command
        .env_remove("GROQ_API_KEY")
        .env_remove("MISTRAL_API_KEY")
        .env_remove("HARNESS")
        .env_remove("TOTAL_RECALL_VIBE_ROOT");
}

fn run(root: &Path, command: &str) -> std::process::Output {
    let cwd = child_cwd("search_contract_cli");
    let mut process = std::process::Command::new(env!("CARGO_BIN_EXE_total-recall"));
    process
        .arg("--harness")
        .arg("vibe")
        .arg("--root")
        .arg(store(root))
        .args(command.split_whitespace())
        .current_dir(&cwd);
    assert_clean_child_env(&mut process);
    let output = process
        .output()
        .unwrap_or_else(|e| panic!("run {command}: {e}"));
    let _ = std::fs::remove_dir_all(cwd);
    output
}

#[test]
fn search_over_an_unindexed_session_errors_naming_fast_check() {
    let root = common::scratch::scratch("search_unindexed_error");
    let _path = payload(&root, "unindexedprobe");

    // Library: the selected session is not in the indexed store, so the
    // search fails with the house unindexed error instead of returning empty
    // results. The message names fast-check and index.
    let adapter = adapter(&root);
    let err = total_recall::search::search(
        &adapter,
        &[SESSION_ID.to_string()],
        "unindexedprobe",
        0,
        None,
    )
    .expect_err("an unindexed session must not search as empty");
    assert!(err.contains("unindexed session"), "{err}");
    assert!(err.contains(SESSION_ID), "{err}");
    assert!(err.contains("fast-check"), "{err}");
    assert!(err.contains("index"), "{err}");

    // The window form ("every session in its directory / hours window")
    // fails the same way.
    let err = total_recall::search::search(&adapter, &[], "unindexedprobe", 0, None)
        .expect_err("an all-unindexed window must not search as empty");
    assert!(err.contains("unindexed session"), "{err}");
    assert!(err.contains("fast-check"), "{err}");

    // CLI path: non-zero exit, the error on stderr names fast-check.
    let output = run(&root, "--session abcdef01 search --query unindexedprobe");
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unindexed session"), "{stderr}");
    assert!(stderr.contains(SESSION_ID), "{stderr}");
    assert!(stderr.contains("fast-check"), "{stderr}");

    // MCP path: a tool error carrying the same message.
    let mut mcp = Mcp::spawn();
    let (err, text) = mcp.call(
        "search",
        json!({"query":"mcpprobe","session_id":SESSION_PARTIAL,"hours_back":0}),
    );
    assert!(err, "an unindexed session must be a tool error: {text}");
    assert!(text.contains("unindexed session"), "{text}");
    assert!(text.contains(SESSION_ID), "{text}");
    assert!(text.contains("fast-check"), "{text}");
}

#[test]
fn search_over_indexed_sessions_behaves_exactly_as_before() {
    let root = common::scratch::scratch("search_contract_basic");
    let _path = payload(&root, "the contractprobe term is here");
    index_session(&root);
    assert_intermediate(&root);

    // Library-level contract through the public search entry point.
    let adapter = adapter(&root);
    let outcome = total_recall::search::search(
        &adapter,
        &[SESSION_ID.to_string()],
        "contractprobe",
        0,
        None,
    )
    .unwrap();
    assert_eq!(outcome.sessions_searched, 1);
    assert_eq!(outcome.sessions_with_hits, 1);
    assert!(outcome.unmatched.is_empty());
    assert!(outcome.unreadable.is_empty(), "{:?}", outcome.unreadable);
    assert!(outcome.unindexed.is_empty(), "{:?}", outcome.unindexed);
    assert!(
        outcome
            .hits
            .iter()
            .any(|h| h.fragment.contains("contractprobe")),
        "a hit carries the fragment:\n{:?}",
        outcome.hits
    );
    assert_no_shadow_index(&root);

    // CLI contract: same outcome through the binary.
    let output = run(&root, "--session abcdef01 search --query contractprobe");
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("1 selected, 1 searched, 1 with hits"),
        "{stdout}"
    );
    assert!(stdout.contains("contractprobe"), "{stdout}");
    assert!(!stdout.contains("not indexed"), "{stdout}");
    assert!(!stdout.contains("stale"), "{stdout}");
    assert_no_shadow_index(&root);

    // MCP contract: same outcome through the tool.
    let mut mcp = Mcp::spawn();
    index_session(&mcp.root);
    let (err, text) = mcp.call(
        "search",
        json!({"query":"mcpprobe","session_id":SESSION_PARTIAL,"hours_back":0}),
    );
    assert!(!err, "{text}");
    let header = common::text::header(&text);
    assert!(header.contains("# search — query:"), "{header}");
    assert!(
        header.contains("1 selected, 1 searched, 1 with hits"),
        "{header}"
    );
    let hits = common::text::bullets(&text);
    assert_eq!(hits.len(), 1, "one hit bullet: {text}");
    assert!(hits[0].contains(SESSION_ID), "{:?}", hits[0]);
    assert!(hits[0].contains("mcpprobe"), "{:?}", hits[0]);
    assert_no_shadow_index(&mcp.root);
    assert_intermediate(&mcp.root);
}

/// The mixed window: the indexed session searches as before and the
/// unindexed neighbor is named with the fast-check pointer, never silently
/// skipped.
#[test]
fn search_names_unindexed_sessions_in_a_mixed_window() {
    let root = common::scratch::scratch("search_mixed_window");
    let _path = payload(&root, "indexedprobe content");
    // A second, readable session that is never indexed.
    let other = "session_20261211_140000_ffee02";
    let other_dir = session_dir(&root).parent().unwrap().join(other);
    std::fs::create_dir_all(&other_dir).unwrap();
    std::fs::write(
        other_dir.join("meta.json"),
        serde_json::json!({"title":"unindexed","start_time":"2026-12-11T14:00:00Z","end_time":"2026-12-11T14:00:00Z"}).to_string(),
    )
    .unwrap();
    std::fs::write(
        other_dir.join("messages.jsonl"),
        format!(
            "{}\n",
            json!({"role":"user","content":"otherprobe","tool_calls_summary":[],
                   "timestamp":"2026-12-11T14:00:00Z","injected":false})
        ),
    )
    .unwrap();
    index_session(&root);

    let adapter = adapter(&root);
    let outcome = total_recall::search::search(&adapter, &[], "probe", 0, None).unwrap();
    assert_eq!(outcome.sessions_selected, 2);
    assert_eq!(
        outcome.sessions_searched, 1,
        "the unindexed session is not searched"
    );
    assert_eq!(outcome.unindexed, [other]);
    assert!(
        outcome.hits.iter().all(|h| h.session_id == SESSION_ID),
        "only the indexed session yields hits: {:?}",
        outcome.hits
    );

    let text = total_recall::output::render_search(&outcome);
    assert!(
        text.contains("# unindexed: ") && text.contains(other),
        "{text}"
    );
    assert!(text.contains("fast-check"), "{text}");
}

#[test]
fn search_goes_stale_when_the_session_grows_and_points_at_fast_check() {
    let root = common::scratch::scratch("search_contract_clock");
    let _path = payload(&root, "beforeprobe");
    index_session(&root);
    let adapter = adapter(&root);
    let first =
        total_recall::search::search(&adapter, &[SESSION_ID.to_string()], "beforeprobe", 0, None)
            .unwrap();
    assert_eq!(first.hits.len(), 1, "{first:?}");

    // The session keeps growing past the intermediate's written time: the
    // index goes stale the moment a live session grows, and search fails
    // with the unindexed error naming fast-check instead of empty results.
    std::thread::sleep(std::time::Duration::from_millis(25));
    payload(&root, "afterprobe");
    let err =
        total_recall::search::search(&adapter, &[SESSION_ID.to_string()], "afterprobe", 0, None)
            .expect_err("a stale index must not search as empty");
    assert!(err.contains("unindexed session"), "{err}");
    assert!(err.contains(SESSION_ID), "{err}");
    assert!(err.contains("fast-check"), "{err}");
    let output = run(&root, "--session abcdef01 search --query afterprobe");
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unindexed session"), "{stderr}");
    assert!(stderr.contains("fast-check"), "{stderr}");

    // "(or index it)": a fresh read-through index — whole rebuild under the
    // law-2 clock check, no rebuild command — makes the new content findable
    // and the old payload is replaced, not doubled.
    let pipeline = total_recall::read_pipeline::ReadPipeline::new(&adapter);
    let through = pipeline.read_through(SESSION_ID).unwrap();
    assert!(
        through.rebuilt,
        "a source clock past written_at must invalidate and rebuild whole"
    );

    let outcome =
        total_recall::search::search(&adapter, &[SESSION_ID.to_string()], "afterprobe", 0, None)
            .unwrap();
    assert!(
        outcome
            .hits
            .iter()
            .any(|h| h.fragment.contains("afterprobe")),
        "the rebuilt index must surface the new content:\n{:?}",
        outcome.hits
    );
    assert!(
        !outcome
            .hits
            .iter()
            .any(|h| h.fragment.contains("beforeprobe")),
        "the old payload is replaced, not doubled:\n{:?}",
        outcome.hits
    );

    let output = run(&root, "--session abcdef01 search --query afterprobe");
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("1 with hits"), "{stdout}");
    assert!(stdout.contains("afterprobe"), "{stdout}");
    assert_no_shadow_index(&root);
}

#[test]
fn search_names_unmatched_session_ids_and_rejects_empty_query() {
    let root = common::scratch::scratch("search_contract_unmatched");
    let _path = payload(&root, "someprobe");
    let adapter = adapter(&root);

    let outcome = total_recall::search::search(
        &adapter,
        &["no-such-session".to_string()],
        "someprobe",
        0,
        None,
    )
    .unwrap();
    assert_eq!(outcome.sessions_searched, 0);
    assert_eq!(outcome.unmatched, ["no-such-session"]);
    assert!(outcome.hits.is_empty());

    let err = total_recall::search::search(&adapter, &[], "   ", 0, None).unwrap_err();
    assert!(err.contains("non-empty"), "{err}");

    // An empty query is rejected: the binary exits non-zero (clap requires
    // --query; an explicitly empty one is rejected by the search contract).
    let cwd = child_cwd("search_contract_empty");
    let mut process = std::process::Command::new(env!("CARGO_BIN_EXE_total-recall"));
    process
        .arg("--harness")
        .arg("vibe")
        .arg("--root")
        .arg(store(&root))
        .arg("search")
        .arg("--query")
        .arg("")
        .current_dir(&cwd);
    assert_clean_child_env(&mut process);
    let output = process.output().expect("run search --query ''");
    let _ = std::fs::remove_dir_all(&cwd);
    assert!(
        !output.status.success(),
        "an empty query must exit non-zero: {output:?}"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("non-empty"), "{stderr}");
}

struct Mcp {
    child: std::process::Child,
    reader: std::io::BufReader<std::process::ChildStdout>,
    stdin: std::process::ChildStdin,
    root: PathBuf,
    cwd: PathBuf,
    /// Keeps the scratch directory alive for the child server's lifetime —
    /// dropped only after `Drop` reaps the child.
    _scratch: common::scratch::ScratchRoot,
    next: u64,
}

impl Mcp {
    fn spawn() -> Self {
        let root = common::scratch::scratch("search_contract_mcp");
        payload(&root, "mcpprobe");
        let root_path = root.to_path_buf();
        let cwd = child_cwd("search_contract_mcp");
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
                      "clientInfo":{"name":"search-contract-test","version":"0"}}}));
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
            assert!(
                !line.trim().is_empty(),
                "MCP closed stdout waiting for {id}"
            );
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

    fn tools(&mut self) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":"tools/list","params":{}}));
        self.read_until_id(id)["result"]["tools"].clone()
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
        let _ = std::fs::remove_dir_all(&self.cwd);
    }
}

#[test]
fn mcp_search_returns_the_hit_record_array_and_retires_the_index_tools() {
    let mut mcp = Mcp::spawn();
    index_session(&mcp.root);

    // tools/list advertises `search`; the deleted index tools are gone.
    let tools = mcp.tools();
    let names: Vec<&str> = tools
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(names.contains(&"search"), "search registered: {names:?}");
    for retired in [
        "index_sessions",
        "rebuild_tantivy_index",
        "tantivy_ranked_search",
    ] {
        assert!(
            !names.contains(&retired),
            "the deleted tool {retired} must not be registered: {names:?}"
        );
    }

    // Search over the fixture session: meta + one hit record, no index
    // bookkeeping fields.
    let (err, text) = mcp.call(
        "search",
        json!({"query":"mcpprobe","session_id":SESSION_PARTIAL,"hours_back":0}),
    );
    assert!(!err, "{text}");
    // Law 5: the response is TEXT — a header plus one bullet per hit, and no
    // shadow-index bookkeeping vocabulary anywhere.
    let header = common::text::header(&text);
    assert!(header.contains("# search — query:"), "{header}");
    assert!(
        header.contains("1 selected, 1 searched, 1 with hits"),
        "{header}"
    );
    assert!(
        !text.contains("not_indexed") && !text.contains("stale") && !text.contains("corrupt"),
        "no shadow-index bookkeeping: {text}"
    );
    let hits = common::text::bullets(&text);
    assert_eq!(hits.len(), 1, "one hit bullet: {text}");
    assert!(hits[0].contains(SESSION_ID), "{:?}", hits[0]);
    assert!(
        hits[0].contains("mcpprobe"),
        "the fragment is in the bullet: {:?}",
        hits[0]
    );
    assert_no_shadow_index(&mcp.root);
    assert_intermediate(&mcp.root);

    // Unmatched ids are named, never silently dropped.
    let (err, text) = mcp.call(
        "search",
        json!({"query":"mcpprobe","session_id":"no-such-session","hours_back":0}),
    );
    assert!(!err, "{text}");
    assert!(
        text.contains("unmatched session ids: no-such-session"),
        "{text}"
    );

    // An empty query is a tool error.
    let (err, text) = mcp.call("search", json!({"query":"  "}));
    assert!(err, "an empty query must be a tool error: {text}");
    assert!(text.contains("non-empty"), "{text}");
}

/// #141: a selected session whose payload cannot be read is named in
/// `unreadable` with its error and is NOT counted as searched — the header
/// distinguishes selected from actually searched.
#[test]
fn search_names_unreadable_sessions_and_does_not_count_them_as_searched() {
    let root = common::scratch::scratch("search_unreadable");
    let _path = payload(&root, "searchable probe content");
    index_session(&root);
    // A second session whose payload is a directory (EISDIR on read).
    let broken_dir = session_dir(&root)
        .parent()
        .unwrap()
        .join("session_20261211_130000_broken01");
    std::fs::create_dir_all(broken_dir.join("messages.jsonl")).unwrap();
    std::fs::write(
        broken_dir.join("meta.json"),
        serde_json::json!({"title":"broken","start_time":"2026-12-11T13:00:00Z","end_time":"2026-12-11T13:00:00Z"}).to_string(),
    )
    .unwrap();

    let adapter = adapter(&root);
    let outcome = total_recall::search::search(&adapter, &[], "probe", 0, None).unwrap();
    assert_eq!(
        outcome.sessions_selected, 2,
        "{:?}",
        outcome.sessions_selected
    );
    assert_eq!(
        outcome.sessions_searched, 1,
        "the unreadable session is not counted as searched"
    );
    assert_eq!(outcome.unreadable.len(), 1, "{:?}", outcome.unreadable);
    assert!(
        outcome.unreadable[0].contains("broken01"),
        "the unreadable session id is named with its error: {:?}",
        outcome.unreadable
    );
    assert!(
        outcome.hits.iter().any(|h| h.fragment.contains("probe")),
        "{:?}",
        outcome.hits
    );

    // The text header states selected vs searched distinctly.
    let text = total_recall::output::render_search(&outcome);
    assert!(text.contains("2 selected, 1 searched"), "{text}");
    assert!(
        text.contains("# unreadable: ") && text.contains("broken01"),
        "{text}"
    );
}
