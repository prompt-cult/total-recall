mod common;

#[allow(dead_code, unused_imports)]
mod cli {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/main.rs"));
}

use clap::Parser;
use clap::error::ErrorKind;
use cli::Cli;
use std::path::Path;
use std::process::Command;

use common::scratch::{child_cwd, scratch};
use total_recall::LISTING_ROW_CAP;

type FlagCheck = (Vec<&'static str>, fn(&Cli) -> bool);

/// The binary, pinned to an empty working directory outside the repo tree,
/// with the vendor keys removed: `dotenvy` walks up parent directories, so a
/// child left at the crate-root CWD would read the developer's real `.env`.
/// The caller owns the directory and clears it once the child has run.
fn bin(cwd: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_total-recall"));
    cmd.current_dir(cwd)
        .env_remove("GROQ_API_KEY")
        .env_remove("MISTRAL_API_KEY");
    cmd
}

struct McpChild {
    child: std::process::Child,
    reader: std::io::BufReader<std::process::ChildStdout>,
    stdin: std::process::ChildStdin,
    cwd: std::path::PathBuf,
}

impl McpChild {
    fn spawn_vibe(root: &Path) -> Self {
        use std::process::Stdio;

        let cwd = child_cwd("cli_parity_mcp");
        let mut child = Command::new(env!("CARGO_BIN_EXE_total-recall"))
            .args(["--harness", "vibe", "mcp"])
            .current_dir(&cwd)
            .env("TOTAL_RECALL_VIBE_ROOT", root)
            .env_remove("GROQ_API_KEY")
            .env_remove("MISTRAL_API_KEY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn MCP server for CLI parity");
        let reader = std::io::BufReader::new(child.stdout.take().unwrap());
        let stdin = child.stdin.take().unwrap();
        Self {
            child,
            reader,
            stdin,
            cwd,
        }
    }

    fn send(&mut self, value: serde_json::Value) {
        use std::io::Write;

        writeln!(self.stdin, "{}", serde_json::to_string(&value).unwrap()).unwrap();
        self.stdin.flush().unwrap();
    }

    fn read_id(&mut self, id: i64) -> serde_json::Value {
        use std::io::BufRead;

        let mut line = String::new();
        loop {
            line.clear();
            let count = self.reader.read_line(&mut line).unwrap();
            assert!(count > 0, "MCP server closed before response id {id}");
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(line.trim())
                && value.get("id").and_then(serde_json::Value::as_i64) == Some(id)
            {
                return value;
            }
        }
    }

    fn initialize(&mut self) {
        self.send(serde_json::json!({
            "jsonrpc":"2.0", "id":1, "method":"initialize",
            "params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"cli-parity-test","version":"1"}}
        }));
        assert!(self.read_id(1).get("result").is_some());
        self.send(serde_json::json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    }

    fn call_tool(&mut self, id: i64, name: &str, arguments: serde_json::Value) -> String {
        self.send(serde_json::json!({
            "jsonrpc":"2.0", "id":id, "method":"tools/call",
            "params":{"name":name,"arguments":arguments}
        }));
        let response = self.read_id(id);
        assert_ne!(
            response
                .pointer("/result/isError")
                .and_then(serde_json::Value::as_bool),
            Some(true),
            "MCP {name} returned an error: {response}"
        );
        response
            .pointer("/result/content")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|block| block.get("text").and_then(serde_json::Value::as_str))
            .collect()
    }
}

impl Drop for McpChild {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
        let _ = std::fs::remove_dir_all(&self.cwd);
    }
}

#[test]
fn version_flag_is_wired() {
    let err = match Cli::try_parse_from(["bin", "--version"]) {
        Ok(_) => panic!("--version must exit with the version display, not parse as flags"),
        Err(e) => e,
    };
    assert_eq!(err.kind(), ErrorKind::DisplayVersion);
    let rendered = err.render().to_string();
    assert!(
        rendered.contains(total_recall::VERSION),
        "version output must carry the compiled build version, got: {rendered}"
    );
}

#[test]
fn global_flags_accepted_before_subcommand() {
    let cli = Cli::try_parse_from(["bin", "--verbose", "list"]).unwrap();
    assert!(cli.verbose);
    assert!(matches!(cli.command, cli::Command::List { .. }));
}

#[test]
fn global_flags_accepted_after_subcommand() {
    let cli = Cli::try_parse_from(["bin", "list", "--verbose"])
        .inspect_err(|e| panic!("clap rejected flag after subcommand: {e}"));
    assert!(cli.is_ok());
    let cli = cli.unwrap();
    assert!(cli.verbose);
    assert!(matches!(cli.command, cli::Command::List { .. }));
}

#[test]
fn each_documented_global_flag_works_after_subcommand() {
    let cases: [FlagCheck; 5] = [
        (vec!["bin", "list", "--full"], |c| c.full),
        (vec!["bin", "list", "--verbose"], |c| c.verbose),
        (vec!["bin", "list", "--session", "abc"], |c| {
            c.session.as_deref() == Some("abc")
        }),
        (vec!["bin", "list", "--harness", "vibe"], |c| {
            c.harness.as_deref() == Some("vibe")
        }),
        (vec!["bin", "list", "--root", "/tmp/store"], |c| {
            c.root.as_deref() == Some(Path::new("/tmp/store"))
        }),
    ];
    for (args, check) in cases {
        let cli = Cli::try_parse_from(args)
            .unwrap_or_else(|e| panic!("clap rejected flag after subcommand: {e}"));
        assert!(check(&cli));
    }
}

#[test]
fn root_flag_is_global_and_parses_as_a_path() {
    let before = Cli::try_parse_from(["bin", "--root", "fixtures/store", "list"])
        .expect("--root before subcommand");
    assert_eq!(before.root.as_deref(), Some(Path::new("fixtures/store")));

    let after = Cli::try_parse_from(["bin", "list", "--root", "fixtures/store"])
        .expect("--root after subcommand");
    assert_eq!(after.root.as_deref(), Some(Path::new("fixtures/store")));
}

#[test]
fn search_without_query_exits_nonzero_with_useful_stderr() {
    let cwd = child_cwd("search_flag");
    let output = bin(&cwd)
        .arg("search")
        .output()
        .expect("failed to spawn total-recall binary");
    assert!(
        !output.status.success(),
        "missing --query must exit non-zero, got stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--query") || stderr.contains("required"),
        "stderr must tell the user --query is required, got: {stderr}"
    );
    let _ = std::fs::remove_dir_all(&cwd);
}

#[test]
fn user_messages_applies_record_clamp_without_other_bounds() {
    let root = scratch("user_message_clamp");
    let dir = root.join("session_20260915_095955_51a9645a");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("messages.jsonl"),
        format!(
            "{{\"role\":\"user\",\"content\":\"{}\",\"timestamp\":\"2026-09-15T09:59:55Z\",\"injected\":false}}\n",
            "u".repeat(500)
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("meta.json"),
        r#"{"session_id":"uuid-session_20260915_095955_51a9645a","start_time":"2026-09-15T09:59:55+00:00","end_time":"2026-09-15T10:00:00+00:00","title":"clamp","total_messages":1}"#,
    )
    .unwrap();
    let cwd = child_cwd("user_message_clamp");
    let output = bin(&cwd)
        .args([
            "--harness",
            "vibe",
            "--session",
            "51a9645a",
            "--max-record-bytes",
            "20",
            "user-messages",
        ])
        .env("TOTAL_RECALL_VIBE_ROOT", &*root)
        .output()
        .expect("run user-messages");
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    // Law 5 + law 3: text output; the clipped record carries its sid:// pointer.
    assert!(stdout.contains("--- #1 [USER]"), "{stdout}");
    assert!(stdout.contains("clipped"), "the clamp is visible: {stdout}");
    assert!(
        stdout.contains("sid://session_20260915_095955_51a9645a?record="),
        "the clip carries the resolvable sid:// pointer: {stdout}"
    );
    let _ = std::fs::remove_dir_all(cwd);
}

#[test]
fn extract_messages_cli_matches_mcp_record_stream() {
    let root = scratch("extract_messages_cli");
    let store = root.join("store");
    let session = "session_20261206_000000_extract_cli";
    let dir = store.join(session);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("messages.jsonl"),
        concat!(
            "{\"role\":\"user\",\"content\":\"first extract cli message\",\"timestamp\":\"2026-12-06T00:00:00Z\",\"injected\":false}\n",
            "{\"role\":\"assistant\",\"content\":\"second extract cli message\",\"timestamp\":\"2026-12-06T00:00:01Z\"}\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("meta.json"), r#"{"title":"synthetic"}"#).unwrap();

    let cwd = child_cwd("extract_messages_cli");
    let output = bin(&cwd)
        .args([
            "--harness",
            "vibe",
            "--root",
            store.to_str().unwrap(),
            "--session",
            "extract_cli",
            "extract-messages",
        ])
        .output()
        .expect("run extract-messages");
    assert!(
        output.status.success(),
        "extract-messages failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("--- #1 [USER]"), "{stdout}");
    assert!(stdout.contains("first extract cli message"), "{stdout}");
    assert!(stdout.contains("--- #2 [ASSISTANT]"), "{stdout}");
    assert!(stdout.contains("second extract cli message"), "{stdout}");
    let adapter = total_recall::VibeAdapter::with_root(&store);
    let (_, mcp_path_output) = total_recall::mcp::extract_messages_via_pipeline(
        &adapter,
        "vibe",
        "extract_cli",
        false,
        None,
        usize::MAX,
        usize::MAX,
    )
    .expect("MCP shared extract-messages path");
    assert_eq!(
        stdout, mcp_path_output,
        "CLI and MCP implementation path must agree"
    );
    let mut mcp = McpChild::spawn_vibe(&store);
    mcp.initialize();
    let mcp_text = mcp.call_tool(
        2,
        "extract_messages",
        serde_json::json!({"session_id":"extract_cli"}),
    );
    assert_eq!(stdout, mcp_text, "CLI and live MCP tool output must match");
    let _ = std::fs::remove_dir_all(cwd);
}

#[test]
fn line_histogram_cli_mirrors_mcp_tool() {
    let root = scratch("line_histogram_cli");
    let file = root.join("sample.txt");
    std::fs::write(&file, "first line\nsecond line\nthird line\n").unwrap();
    let cwd = child_cwd("line_histogram_cli");
    let output = bin(&cwd)
        .args([
            "line-histogram",
            file.to_str().unwrap(),
            "--mode",
            "extract",
            "--line",
            "2",
        ])
        .output()
        .expect("run line-histogram");
    assert!(
        output.status.success(),
        "line-histogram failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let cli_text = String::from_utf8_lossy(&output.stdout);
    let mcp_text = total_recall::mcp::line_histogram_output(
        file.to_str().unwrap(),
        Some("extract"),
        Some(2),
        None,
        None,
    )
    .expect("MCP line-histogram extraction path");
    assert_eq!(
        cli_text, mcp_text,
        "CLI and MCP implementation path must match"
    );
    let mut mcp = McpChild::spawn_vibe(&root);
    mcp.initialize();
    let live_mcp_text = mcp.call_tool(
        2,
        "line_histogram",
        serde_json::json!({"file_path":file,"mode":"extract","line":2}),
    );
    assert_eq!(
        cli_text, live_mcp_text,
        "CLI and live MCP tool output must match"
    );
    assert_eq!(cli_text, "second line\n");
    let _ = std::fs::remove_dir_all(cwd);
}

fn write_vibe_session(root: &Path, id: &str, records: &[serde_json::Value]) {
    let dir = root.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    let mut contents = records
        .iter()
        .map(serde_json::Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    contents.push('\n');
    std::fs::write(dir.join("messages.jsonl"), contents).unwrap();
    std::fs::write(dir.join("meta.json"), r#"{"title":"cli boundary fixture"}"#).unwrap();
}

fn vibe_record(role: &str, content: &str, injected: bool) -> serde_json::Value {
    serde_json::json!({
        "role": role,
        "content": content,
        "timestamp": "2026-12-06T00:00:00Z",
        "injected": injected
    })
}

#[test]
fn extract_messages_cli_covers_default_session_compaction_and_windows() {
    let root = scratch("extract_cli_bounds");
    let session = "session_20261206_000000_bounds";
    let records = vec![
        vibe_record("user", "before one", false),
        vibe_record("assistant", "before two", false),
        vibe_record("user", "context compaction", true),
        vibe_record("assistant", "after marker", false),
        vibe_record("user", &"long clipped body ".repeat(30), false),
    ];
    write_vibe_session(&root, session, &records);
    let cwd = child_cwd("extract_cli_bounds");

    // No --session selects the sole/recent session, and the default window
    // starts at the last compaction marker.
    let defaulted = bin(&cwd)
        .args(["--harness", "vibe", "--root"])
        .arg(&*root)
        .arg("extract-messages")
        .output()
        .expect("run default extract-messages");
    assert!(defaulted.status.success(), "{defaulted:?}");
    let default_text = String::from_utf8_lossy(&defaulted.stdout);
    assert!(
        default_text.contains("session session_20261206_000000_bounds"),
        "{default_text}"
    );
    assert!(
        default_text.contains("context compaction"),
        "{default_text}"
    );
    assert!(default_text.contains("after marker"), "{default_text}");
    assert!(!default_text.contains("before one"), "{default_text}");

    // Explicit full + offset/limit selects the same 1-based message range.
    let window = bin(&cwd)
        .args(["--harness", "vibe", "--root"])
        .arg(&*root)
        .args([
            "--session",
            "bounds",
            "--full",
            "--offset",
            "1",
            "--limit",
            "2",
            "extract-messages",
        ])
        .output()
        .expect("run bounded extract-messages");
    assert!(window.status.success(), "{window:?}");
    let window_text = String::from_utf8_lossy(&window.stdout);
    assert!(window_text.contains("before two"), "{window_text}");
    assert!(window_text.contains("context compaction"), "{window_text}");
    assert!(!window_text.contains("before one"), "{window_text}");
    assert!(!window_text.contains("after marker"), "{window_text}");

    // Omitted offset and limit mean all of the selected full stream; a past-end
    // offset is a valid empty page and does not claim truncation.
    let full = bin(&cwd)
        .args(["--harness", "vibe", "--root"])
        .arg(&*root)
        .args(["--session", "bounds", "--full", "extract-messages"])
        .output()
        .expect("run unbounded extract-messages");
    assert!(full.status.success(), "{full:?}");
    let full_text = String::from_utf8_lossy(&full.stdout);
    assert!(full_text.contains("before one"), "{full_text}");
    assert!(full_text.contains("long clipped body"), "{full_text}");

    let past_end = bin(&cwd)
        .args(["--harness", "vibe", "--root"])
        .arg(&*root)
        .args([
            "--session",
            "bounds",
            "--full",
            "--offset",
            "999",
            "extract-messages",
        ])
        .output()
        .expect("run past-end extract-messages");
    assert!(past_end.status.success(), "{past_end:?}");
    let past_text = String::from_utf8_lossy(&past_end.stdout);
    assert!(past_text.contains("records 5..5 of 5"), "{past_text}");
    assert!(!past_text.contains("EOF-TRUNCATED"), "{past_text}");

    // Per-record clipping keeps a resolvable source pointer.
    let clipped = bin(&cwd)
        .args(["--harness", "vibe", "--root"])
        .arg(&*root)
        .args([
            "--session",
            "bounds",
            "--full",
            "--offset",
            "4",
            "--limit",
            "1",
            "--max-record-bytes",
            "20",
            "extract-messages",
        ])
        .output()
        .expect("run clamped extract-messages");
    assert!(clipped.status.success(), "{clipped:?}");
    let clipped_text = String::from_utf8_lossy(&clipped.stdout);
    assert!(clipped_text.contains("clipped"), "{clipped_text}");
    assert!(
        clipped_text.contains("sid://session_20261206_000000_bounds?record="),
        "{clipped_text}"
    );

    // A missing explicit session reports an error, rather than silently
    // returning a successful empty stream.
    let missing = bin(&cwd)
        .args(["--harness", "vibe", "--root"])
        .arg(&*root)
        .args(["--session", "not-present", "extract-messages"])
        .output()
        .expect("run missing-session extract-messages");
    assert!(!missing.status.success());
    assert!(
        String::from_utf8_lossy(&missing.stderr).contains("no session matching"),
        "{}",
        String::from_utf8_lossy(&missing.stderr)
    );
    let _ = std::fs::remove_dir_all(cwd);
}

#[test]
fn extract_messages_cli_overflow_and_second_harness_are_supported() {
    let root = scratch("extract_cli_overflow");
    let session = "session_20261206_000000_overflow";
    let records = (0..8)
        .map(|i| {
            vibe_record(
                "user",
                &format!("overflow record {i} {}", "x".repeat(100)),
                false,
            )
        })
        .collect::<Vec<_>>();
    write_vibe_session(&root, session, &records);
    let cwd = child_cwd("extract_cli_overflow");
    let capped = bin(&cwd)
        .args(["--harness", "vibe", "--root"])
        .arg(&*root)
        .args([
            "--session",
            "overflow",
            "--full",
            "--max-bytes",
            "100",
            "extract-messages",
        ])
        .output()
        .expect("run capped extract-messages");
    assert!(capped.status.success(), "{capped:?}");
    let capped_text = String::from_utf8_lossy(&capped.stdout);
    assert!(capped_text.contains("EOF-TRUNCATED"), "{capped_text}");
    let pointer = capped_text
        .lines()
        .find_map(|line| line.strip_prefix("full_report: file://"))
        .expect("overflow notice contains a file pointer");
    assert!(
        Path::new(pointer).is_file(),
        "overflow file must exist: {pointer}"
    );

    // OpenCode is a second supported harness; exercise the advertised CLI on
    // its SQLite store rather than only testing Vibe fixtures.
    let db = root.join("opencode.db");
    common::opencode_fixture::create_fixture(&db);
    let opencode = bin(&cwd)
        .args(["--harness", "opencode", "--root"])
        .arg(&db)
        .args([
            "--session",
            common::opencode_fixture::SESSION,
            "--full",
            "extract-messages",
        ])
        .output()
        .expect("run OpenCode extract-messages");
    assert!(
        opencode.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&opencode.stdout),
        String::from_utf8_lossy(&opencode.stderr)
    );
    assert!(String::from_utf8_lossy(&opencode.stdout).contains("inspect the tool payload"));
    let _ = std::fs::remove_dir_all(cwd);
}

#[test]
fn line_histogram_cli_covers_default_ranges_and_selector_errors() {
    let root = scratch("line_histogram_bounds");
    let file = root.join("sample.txt");
    std::fs::write(&file, "one\ntwo words\nthree\nfour\n").unwrap();
    let cwd = child_cwd("line_histogram_bounds");

    let default = bin(&cwd)
        .arg("line-histogram")
        .arg(&file)
        .output()
        .expect("run default line-histogram");
    assert!(default.status.success(), "{default:?}");
    let default_text = String::from_utf8_lossy(&default.stdout);
    assert!(default_text.contains("Total lines: 4"), "{default_text}");
    assert!(
        default_text.contains("Bucket Distribution"),
        "{default_text}"
    );
    assert_eq!(
        default_text,
        total_recall::mcp::line_histogram_output(file.to_str().unwrap(), None, None, None, None)
            .expect("MCP shared histogram path"),
        "CLI and MCP line-histogram output must agree"
    );

    let range = bin(&cwd)
        .arg("line-histogram")
        .arg(&file)
        .args(["--mode", "extract", "--start", "2", "--end", "3"])
        .output()
        .expect("run inclusive line range");
    assert!(range.status.success(), "{range:?}");
    assert_eq!(String::from_utf8_lossy(&range.stdout), "two words\nthree\n");

    let past_end = bin(&cwd)
        .arg("line-histogram")
        .arg(&file)
        .args(["--mode", "extract", "--line", "9"])
        .output()
        .expect("run past-end line selector");
    assert!(!past_end.status.success());
    assert!(String::from_utf8_lossy(&past_end.stderr).contains("out of range"));

    for args in [
        vec!["line-histogram", file.to_str().unwrap(), "--mode", "typo"],
        vec![
            "line-histogram",
            file.to_str().unwrap(),
            "--mode",
            "extract",
        ],
        vec![
            "line-histogram",
            file.to_str().unwrap(),
            "--mode",
            "extract",
            "--line",
            "2",
            "--start",
            "1",
            "--end",
            "3",
        ],
    ] {
        let invalid = bin(&cwd)
            .args(&args)
            .output()
            .expect("run invalid line selector");
        assert!(
            !invalid.status.success(),
            "args {args:?} unexpectedly succeeded"
        );
        assert!(!String::from_utf8_lossy(&invalid.stderr).trim().is_empty());
    }

    // A range that extends past EOF is clipped to the available inclusive
    // lines, while a single nonexistent line is reported as out of range.
    let range_past_end = bin(&cwd)
        .arg("line-histogram")
        .arg(&file)
        .args(["--mode", "extract", "--start", "4", "--end", "8"])
        .output()
        .expect("run line range extending past EOF");
    assert!(range_past_end.status.success(), "{range_past_end:?}");
    assert_eq!(String::from_utf8_lossy(&range_past_end.stdout), "four\n");

    let missing = root.join("missing.txt");
    let unreadable = bin(&cwd)
        .arg("line-histogram")
        .arg(&missing)
        .output()
        .expect("run line-histogram on missing file");
    assert!(!unreadable.status.success());
    assert!(String::from_utf8_lossy(&unreadable.stderr).contains("no file at"));
    let _ = std::fs::remove_dir_all(cwd);
}

#[test]
fn search_appears_in_help_and_index_commands_do_not() {
    let cwd = child_cwd("help_flag");
    let output = bin(&cwd)
        .arg("--help")
        .output()
        .expect("failed to spawn total-recall binary");
    assert!(output.status.success(), "--help must succeed");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("search"),
        "--help must mention the search subcommand, got: {stdout}"
    );
    for retired in ["tantivy-ranked-search", "rebuild-tantivy-index"] {
        assert!(
            !stdout.contains(retired),
            "--help must not mention the removed {retired} subcommand, got: {stdout}"
        );
    }
    let _ = std::fs::remove_dir_all(&cwd);
}

#[test]
fn legacy_summary_aliases_are_not_cli_commands() {
    for alias in ["compact", "recall"] {
        let err = match Cli::try_parse_from(["bin", alias]) {
            Ok(_) => panic!("the removed {alias} alias must not parse"),
            Err(e) => e,
        };
        assert_eq!(err.kind(), ErrorKind::InvalidSubcommand);
    }
}

#[test]
fn harness_global_flag_works_after_list_and_search() {
    let list = Cli::try_parse_from(["bin", "list", "--harness", "vibe"])
        .unwrap_or_else(|e| panic!("clap rejected --harness after list: {e}"));
    assert!(matches!(list.command, cli::Command::List { .. }));
    assert_eq!(list.harness.as_deref(), Some("vibe"));

    let search = Cli::try_parse_from(["bin", "search", "--harness", "vibe", "--query", "test"])
        .unwrap_or_else(|e| panic!("clap rejected --harness after search: {e}"));
    assert!(matches!(search.command, cli::Command::Search { .. }));
    assert_eq!(search.harness.as_deref(), Some("vibe"));

    // The removed index subcommands must not parse at all.
    for retired in ["index", "rebuild-tantivy-index", "tantivy-ranked-search"] {
        let err = match Cli::try_parse_from(["bin", retired]) {
            Ok(_) => panic!("the removed {retired} subcommand must not parse"),
            Err(e) => e,
        };
        assert_eq!(err.kind(), ErrorKind::InvalidSubcommand);
    }
}

#[test]
fn search_global_session_selects_only_that_session() {
    let root = scratch("search_global_session");
    // The store lives one level down so the caches the read-through writes
    // beside it (`.tr_intermediates`, `.tr_cache`) land inside this test's
    // own scratch dir, not the shared tmpdir.
    let store = root.join("store");
    let unique = std::process::id();
    let selected = format!("session_20261206_000000_{unique}_alpha");
    let other = format!("session_20261206_000000_{unique}_beta");
    for (name, text) in [
        (&selected, "selected synthetic message"),
        (&other, "other synthetic message"),
    ] {
        let dir = store.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("messages.jsonl"),
            serde_json::json!({
                "role": "user",
                "content": text,
                "timestamp": "2026-12-06T00:00:00Z",
                "injected": false,
            })
            .to_string()
                + "\n",
        )
        .unwrap();
        std::fs::write(dir.join("meta.json"), r#"{"title":"synthetic"}"#).unwrap();
    }

    // An unrelated unreadable unified store. A selected-session search must
    // not enumerate or read it, so its warning must never reach stderr.
    let broken = store.join("unified").join(format!("broken-{unique}"));
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("meta.json"), r#"{"title":"broken synthetic"}"#).unwrap();

    // Index only the selected session: any read command's pipeline
    // read-through materializes its intermediate, and `search` reads only
    // the indexed store.
    let index_cwd = child_cwd("search_global_session_index");
    let indexed = bin(&index_cwd)
        .args([
            "--harness",
            "vibe",
            "--root",
            store.to_str().unwrap(),
            "--session",
            "alpha",
            "profile",
        ])
        .output()
        .expect("index the selected session through profile");
    assert!(indexed.status.success(), "{indexed:?}");
    let _ = std::fs::remove_dir_all(&index_cwd);

    let cwd = child_cwd("search_global_session");
    let output = bin(&cwd)
        .args([
            "--harness",
            "vibe",
            "--root",
            store.to_str().unwrap(),
            "--session",
            "alpha",
            "search",
            "--query",
            "synthetic",
        ])
        .output()
        .expect("run search with global --session");
    assert!(
        output.status.success(),
        "search failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stdout.contains(&selected),
        "selected session not searched: {stdout}"
    );
    assert!(
        !stdout.contains(&other),
        "unrelated session was searched: {stdout}"
    );
    assert!(
        !stderr.contains("broken synthetic"),
        "unrelated broken store was read: {stderr}"
    );

    // The indexing read-through materialized only the selected session's
    // per-harness intermediate; the shadow index root never appears.
    let intermediate_root = root.join(".tr_intermediates");
    assert!(
        intermediate_root
            .join("vibe")
            .join(format!("{selected}.parquet"))
            .is_file()
    );
    assert!(
        !intermediate_root
            .join("vibe")
            .join(format!("{other}.parquet"))
            .exists()
    );
    assert!(
        !root.join(".tantivy").exists(),
        "no shadow index root may be created"
    );
    let _ = std::fs::remove_dir_all(&cwd);
}

#[test]
fn search_rejects_global_session_and_repeatable_sessions_together() {
    let err = match Cli::try_parse_from([
        "bin",
        "search",
        "--query",
        "q",
        "--session",
        "alpha",
        "--sessions",
        "beta",
    ]) {
        Ok(_) => panic!("--session and --sessions must not be combined"),
        Err(e) => e,
    };
    assert_eq!(err.kind(), ErrorKind::ArgumentConflict);
}

#[test]
fn search_hours_accepts_numbers_and_rejects_garbage() {
    Cli::try_parse_from(["bin", "search", "--query", "q", "--hours", "0"])
        .expect("--hours 0 must parse");
    Cli::try_parse_from(["bin", "search", "--query", "q", "--hours", "999"])
        .expect("--hours 999 must parse");

    let err = match Cli::try_parse_from(["bin", "search", "--query", "q", "--hours", "abc"]) {
        Ok(_) => panic!("--hours abc must be rejected"),
        Err(e) => e,
    };
    assert!(
        err.to_string().contains("invalid value") || err.kind() == ErrorKind::ValueValidation,
        "expected value validation error for --hours abc, got: {err}"
    );
}

#[test]
fn list_hours_parses_and_defaults_to_the_unbounded_stream() {
    let cli = Cli::try_parse_from(["bin", "list"]).expect("`list` parses with no flags");
    assert!(
        matches!(cli.command, cli::Command::List { hours: 0 }),
        "`list` with no --hours is the unbounded stream (hours 0)"
    );
    let cli = Cli::try_parse_from(["bin", "list", "--hours", "24"]).expect("--hours 24 must parse");
    assert!(matches!(cli.command, cli::Command::List { hours: 24 }));

    let err = match Cli::try_parse_from(["bin", "list", "--hours", "abc"]) {
        Ok(_) => panic!("--hours abc must be rejected"),
        Err(e) => e,
    };
    assert!(
        err.to_string().contains("invalid value") || err.kind() == ErrorKind::ValueValidation,
        "expected value validation error for --hours abc, got: {err}"
    );
}

/// An opencode fixture of `count` sessions all updated now, with strictly
/// descending `time_updated` so ordering is deterministic, and one tiny user
/// message + part each so the aggregates are non-zero.
fn build_listing_fixture(root: &std::path::Path, count: usize) {
    use rusqlite::Connection;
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
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    for i in 0..count {
        let sid = format!("ses_clilist{i:03}000000000000000000000aa");
        let updated = now - (i as i64) * 1_000;
        conn.execute(
            "INSERT INTO session (id, parent_id, directory, title, time_created, time_updated)
             VALUES (?1, NULL, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                &sid,
                format!("/Users/dev/clilist{i:03}"),
                format!("cli listing session {i}"),
                updated,
                updated
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message (id, session_id, time_created, time_updated, data)
             VALUES (?1, ?2, ?3, ?3, ?4)",
            rusqlite::params![
                format!("cmsg{i:03}"),
                &sid,
                updated,
                "{\"role\":\"user\",\"time\":{\"created\":1}}"
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO part (id, message_id, session_id, time_created, time_updated, data)
             VALUES (?1, ?2, ?3, ?4, ?4, ?5)",
            rusqlite::params![
                format!("cpart{i:03}"),
                &sid,
                format!("cmsg{i:03}"),
                updated,
                serde_json::json!({"type":"text","text":format!("cli listing body {i}")})
                    .to_string()
            ],
        )
        .unwrap();
    }
}

#[test]
fn list_hours_scopes_the_listing_and_names_the_held_back_rows_on_stderr() {
    let fixture = scratch("clilist_fixture");
    build_listing_fixture(&fixture, 250);
    let cwd = child_cwd("clilist_run");
    let scoped = bin(&cwd)
        .arg("--harness")
        .arg("opencode")
        .arg("list")
        .arg("--hours")
        .arg("1")
        .env("TOTAL_RECALL_OPENCODE_ROOT", fixture.join("fixture.db"))
        .output()
        .expect("spawn total-recall list --hours 1");
    assert!(
        scoped.status.success(),
        "list --hours 1 must succeed: {}",
        String::from_utf8_lossy(&scoped.stderr)
    );

    // Law 5: stdout is the text listing — a header stating the window and
    // window_count, then one bullet per row.
    let stdout = String::from_utf8_lossy(&scoped.stdout);
    assert!(
        stdout.starts_with("# list_sessions — window: 1h"),
        "{stdout}"
    );
    assert!(stdout.contains("window_count: 250"), "{stdout}");
    let rows = stdout.matches("\n- ").count();
    assert_eq!(
        rows,
        250_usize.min(LISTING_ROW_CAP),
        "the scoped listing prints at most the cap rows of the window: {stdout}"
    );

    // The held-back count is a stderr notice, so stdout stays a data stream.
    let stderr = String::from_utf8_lossy(&scoped.stderr);
    assert!(
        stderr.contains("TRUNCATED: 250 sessions in the 1h window, 200 printed"),
        "the held-back notice must name the window and the printed rows: {stderr}"
    );

    // --hours 0 (the default) keeps the unbounded stream: every session on
    // stdout, and no truncation notice.
    let unbounded = bin(&cwd)
        .arg("--harness")
        .arg("opencode")
        .arg("list")
        .env("TOTAL_RECALL_OPENCODE_ROOT", fixture.join("fixture.db"))
        .output()
        .expect("spawn total-recall list");
    assert!(unbounded.status.success());
    let stdout = String::from_utf8_lossy(&unbounded.stdout);
    assert_eq!(
        stdout.matches("\n- ").count(),
        250,
        "the unbounded list prints every session"
    );
    assert!(
        !String::from_utf8_lossy(&unbounded.stderr).contains("TRUNCATED"),
        "no truncation notice on the unbounded stream"
    );
    let _ = std::fs::remove_dir_all(&cwd);
}

#[test]
fn removed_harness_names_are_refused_with_the_supported_set() {
    let removed = "claude";
    let cwd = child_cwd("harness_refused");
    let output = bin(&cwd)
        .arg("--harness")
        .arg(removed)
        .arg("list")
        .output()
        .expect("spawn total-recall list with a removed harness");
    assert_eq!(
        output.status.code(),
        Some(2),
        "removed harness must exit 2, got stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(removed) && stderr.contains("vibe|opencode"),
        "stderr must name the refused harness and the supported set, got: {stderr}"
    );
    let _ = std::fs::remove_dir_all(&cwd);
}
