mod common;

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};
use total_recall::index;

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
            "title":"read-only regression",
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

fn index_tree(root: &Path) -> PathBuf {
    root.join(".tantivy").join(SESSION_ID)
}

fn assert_no_index(root: &Path) {
    assert!(
        !root.join(".tantivy").exists(),
        "search must not create the shadow root"
    );
}

fn snapshot(path: &Path) -> Vec<(PathBuf, Option<u128>, Vec<u8>)> {
    let base = path.parent().unwrap().parent().unwrap();
    let mut files = Vec::new();
    let mut pending = vec![path.to_path_buf()];
    while let Some(path) = pending.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            pending.extend(std::fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
        } else {
            files.push((
                path.strip_prefix(base).unwrap().to_path_buf(),
                meta.modified().ok().map(|time| {
                    time.duration_since(SystemTime::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_nanos()
                }),
                std::fs::read(&path).unwrap_or_default(),
            ));
        }
    }
    files.sort();
    files
}

fn set_payload_mtime(path: &Path, secs_ago: u64) {
    let time = SystemTime::now() - Duration::from_secs(secs_ago);
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

/// Child working directory outside the repo: dotenv must never walk up to
/// the developer's .env from a spawned total-recall process.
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

fn run(root: &Path, command: &str) -> std::process::Output {
    let cwd = child_cwd("read_only_cli");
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
fn missing_index_search_never_creates_one_and_reports_not_indexed() {
    let root = common::scratch::scratch("read_only_missing");
    let _path = payload(&root, "missingindexprobe");
    let adapter = adapter(&root);
    let outcome = index::search(
        &adapter,
        &[SESSION_ID.to_string()],
        "missingindexprobe",
        0,
        None,
    )
    .unwrap();
    assert_eq!(outcome.sessions_searched, 1);
    assert!(outcome.hits.is_empty());
    assert_eq!(outcome.not_indexed, [SESSION_ID]);
    assert!(outcome.stale.is_empty());
    assert!(outcome.corrupt.is_empty());
    assert_no_index(&root);

    let output = run(
        &root,
        "--session abcdef01 tantivy-ranked-search --query missingindexprobe",
    );
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("1 not indexed"), "{stdout}");
    assert!(!stdout.contains("stale"), "{stdout}");
    assert_no_index(&root);
}

#[test]
fn stale_index_search_never_writes_and_explicit_rebuild_refreshes_it() {
    let root = common::scratch::scratch("read_only_stale");
    let _path = payload(&root, "beforeprobe");
    let adapter = adapter(&root);
    index::index_session(&adapter, SESSION_ID).unwrap();
    let index_path = index_tree(&root);
    let before = snapshot(&index_path);
    let old = index::search(&adapter, &[SESSION_ID.to_string()], "beforeprobe", 0, None).unwrap();
    assert_eq!(old.hits.len(), 1, "{old:?}");
    assert_eq!(
        snapshot(&index_path),
        before,
        "a fresh search must not write to the index either"
    );

    payload(&root, "afterprobe");
    set_payload_mtime(&payload_path(&root), 60);
    assert_eq!(
        index::index_session_fresh(&adapter, SESSION_ID).unwrap(),
        index::ReindexDecision::Stale
    );
    let outcome =
        index::search(&adapter, &[SESSION_ID.to_string()], "afterprobe", 0, None).unwrap();
    assert!(outcome.hits.is_empty());
    assert!(outcome.not_indexed.is_empty());
    assert_eq!(outcome.stale, [SESSION_ID]);
    assert!(outcome.corrupt.is_empty());
    assert_eq!(
        snapshot(&index_path),
        before,
        "search rewrote the stale index"
    );
    let output = run(
        &root,
        "--session abcdef01 tantivy-ranked-search --query afterprobe",
    );
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("1 stale"), "{stdout}");
    assert!(stdout.contains("run rebuild-tantivy-index"), "{stdout}");
    assert_eq!(snapshot(&index_path), before);

    let output = run(&root, "--session abcdef01 rebuild-tantivy-index");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        index::index_session_fresh(&adapter, SESSION_ID).unwrap(),
        index::ReindexDecision::Fresh
    );
    let rebuilt =
        index::search(&adapter, &[SESSION_ID.to_string()], "afterprobe", 0, None).unwrap();
    assert_eq!(rebuilt.hits.len(), 1, "{rebuilt:?}");
    assert!(rebuilt.stale.is_empty());
    let output = run(
        &root,
        "--session abcdef01 tantivy-ranked-search --query afterprobe",
    );
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("1 with hits"), "{stdout}");
    assert!(!stdout.contains("stale"), "{stdout}");
}

#[test]
fn corrupt_index_search_reports_it_without_replacing_it() {
    let root = common::scratch::scratch("read_only_corrupt");
    let _path = payload(&root, "corruptprobe");
    let adapter = adapter(&root);
    index::index_session(&adapter, SESSION_ID).unwrap();
    let index_path = index_tree(&root);
    std::fs::write(index_path.join("total-recall-meta.json"), "not json").unwrap();
    std::fs::write(index_path.join("damage.marker"), "preserve me").unwrap();
    let before = snapshot(&index_path);

    let outcome =
        index::search(&adapter, &[SESSION_ID.to_string()], "corruptprobe", 0, None).unwrap();
    assert!(outcome.hits.is_empty());
    assert!(outcome.not_indexed.is_empty());
    assert!(outcome.stale.is_empty());
    assert_eq!(outcome.corrupt.len(), 1, "{outcome:?}");
    assert!(outcome.corrupt[0].contains("cannot parse index meta"));
    assert_eq!(
        snapshot(&index_path),
        before,
        "search replaced corrupt state"
    );

    let output = run(
        &root,
        "--session abcdef01 tantivy-ranked-search --query corruptprobe",
    );
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("corrupt index:"));
    assert_eq!(snapshot(&index_path), before);

    let output = run(&root, "--session abcdef01 rebuild-tantivy-index");
    assert!(output.status.success(), "{output:?}");
    let repaired =
        index::search(&adapter, &[SESSION_ID.to_string()], "corruptprobe", 0, None).unwrap();
    assert_eq!(repaired.hits.len(), 1, "{repaired:?}");
    assert!(repaired.corrupt.is_empty());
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
        let root = common::scratch::scratch("read_only_mcp");
        payload(&root, "mcpprobe");
        let root_path = root.to_path_buf();
        let cwd = child_cwd("read_only_mcp");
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
                      "clientInfo":{"name":"read-only-test","version":"0"}}}));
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
}

impl Drop for Mcp {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
        let _ = std::fs::remove_dir_all(&self.cwd);
    }
}

#[test]
fn mcp_search_never_builds_but_explicit_rebuild_does() {
    let mut mcp = Mcp::spawn();
    let adapter = adapter(&mcp.root);
    let (err, text) = mcp.call(
        "tantivy_ranked_search",
        json!({"query":"mcpprobe","session_id":SESSION_PARTIAL,"hours_back":0}),
    );
    assert!(!err, "{text}");
    let records: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(records[0]["not_indexed"], json!([SESSION_ID]));
    assert_eq!(records[0]["stale"], json!([]));
    assert_eq!(records[0]["corrupt"], json!([]));
    assert_no_index(&mcp.root);

    let (err, text) = mcp.call(
        "rebuild_tantivy_index",
        json!({"session_id":SESSION_PARTIAL}),
    );
    assert!(!err, "{text}");
    let records: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(records[0]["tool"], "rebuild_tantivy_index");
    assert_eq!(records[0]["scope"], SESSION_PARTIAL);
    assert_eq!(records[0]["rebuilt"], 1);
    assert_eq!(records[1]["type"], "rebuilt");
    assert_eq!(records[1]["session_id"], SESSION_ID);
    assert!(index::index_exists(&adapter, SESSION_ID));

    let before = snapshot(&index_tree(&mcp.root));
    let (err, text) = mcp.call(
        "tantivy_ranked_search",
        json!({"query":"mcpprobe","session_id":SESSION_PARTIAL,"hours_back":0}),
    );
    assert!(!err, "{text}");
    let records: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(records[0]["not_indexed"], json!([]));
    assert_eq!(records[0]["stale"], json!([]));
    assert_eq!(records[0]["corrupt"], json!([]));
    assert_eq!(snapshot(&index_tree(&mcp.root)), before);

    payload(&mcp.root, "newmcpprobe");
    set_payload_mtime(&payload_path(&mcp.root), 60);
    let (err, text) = mcp.call(
        "tantivy_ranked_search",
        json!({"query":"newmcpprobe","session_id":SESSION_PARTIAL,"hours_back":0}),
    );
    assert!(!err, "{text}");
    let records: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(records[0]["not_indexed"], json!([]));
    assert_eq!(records[0]["stale"], json!([SESSION_ID]));
    assert_eq!(records[0]["corrupt"], json!([]));
    assert_eq!(snapshot(&index_tree(&mcp.root)), before);

    let (err, text) = mcp.call(
        "rebuild_tantivy_index",
        json!({"session_id":SESSION_PARTIAL}),
    );
    assert!(!err, "{text}");
    let records: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(records[1]["type"], "rebuilt");
    assert_eq!(
        index::index_session_fresh(&adapter, SESSION_ID).unwrap(),
        index::ReindexDecision::Fresh
    );
    let (err, text) = mcp.call(
        "tantivy_ranked_search",
        json!({"query":"newmcpprobe","session_id":SESSION_PARTIAL,"hours_back":0}),
    );
    assert!(!err, "{text}");
    let records: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(records[0]["stale"], json!([]));
    assert_eq!(records.as_array().unwrap().len(), 2);
    assert_eq!(records[1]["type"], "hit");
}
