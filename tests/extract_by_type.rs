//! #7: extract_by_type emits one `type,timestamp,json` record per line, bounded,
//! with a `#` header carrying bounds — asserted through the MCP stdio server.

mod common;

use std::io::{BufRead, Write};

use common::scratch::{child_cwd, scratch};

fn make_session(root: &std::path::Path, name: &str, lines: &[String]) {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("messages.jsonl"), lines.join("\n") + "\n").unwrap();
    std::fs::write(
        dir.join("meta.json"),
        format!("{{\"session_id\":\"uuid-{name}\",\"start_time\":\"2026-09-15T09:59:55+00:00\",\"end_time\":\"2026-09-15T10:00:00+00:00\",\"title\":\"t\",\"total_messages\":{}}}", lines.len()),
    )
    .unwrap();
}

/// An MCP child, plus the scratch working directory outside the repo tree it
/// was spawned in. The directory is returned because the child outlives this
/// function: only the caller, which owns the `Child`, can safely clear it.
/// `dotenvy` walks up parent directories, so the CWD must sit where no `.env`
/// is above it, and the vendor keys are removed as well.
fn spawn_mcp(
    root: &std::path::Path,
) -> (
    std::process::Child,
    std::io::BufReader<std::process::ChildStdout>,
    std::process::ChildStdin,
    std::path::PathBuf,
) {
    let cwd = child_cwd("mcp");
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_total-recall"))
        .args(["--harness", "vibe", "mcp"])
        .current_dir(&cwd)
        .env("TOTAL_RECALL_VIBE_ROOT", root)
        .env_remove("INCEPTION_API_KEY")
        .env_remove("MISTRAL_API_KEY")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn mcp");
    let stdout = child.stdout.take().unwrap();
    let stdin = child.stdin.take().unwrap();
    (child, std::io::BufReader::new(stdout), stdin, cwd)
}

/// Clear a child's scratch working directory, once that child has been killed.
fn reap_mcp(child: &mut std::process::Child, cwd: &std::path::Path) {
    child.kill().ok();
    child.wait().ok();
    let _ = std::fs::remove_dir_all(cwd);
}

fn send(stdin: &mut std::process::ChildStdin, v: &serde_json::Value) {
    writeln!(stdin, "{}", serde_json::to_string(v).unwrap()).unwrap();
    stdin.flush().unwrap();
}

fn read_id(
    reader: &mut std::io::BufReader<std::process::ChildStdout>,
    id: i64,
) -> serde_json::Value {
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).unwrap() == 0 {
            panic!("server closed stdout");
        }
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(line.trim())
            && v.get("id").and_then(|i| i.as_i64()) == Some(id)
        {
            return v;
        }
    }
}

fn init(
    reader: &mut std::io::BufReader<std::process::ChildStdout>,
    stdin: &mut std::process::ChildStdin,
) {
    send(
        stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}),
    );
    read_id(reader, 1);
    send(
        stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    );
}

fn text_of(resp: &serde_json::Value) -> String {
    resp.pointer("/result/content")
        .and_then(|c| c.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
                .collect()
        })
        .unwrap_or_default()
}

fn sample_lines() -> Vec<String> {
    vec![
        "{\"role\":\"user\",\"content\":\"first user\",\"timestamp\":\"2026-09-15T09:59:55Z\",\"injected\":false}".to_string(),
        "{\"role\":\"assistant\",\"content\":\"line one\\nline two\",\"timestamp\":\"2026-09-15T09:59:56Z\"}".to_string(),
        "{\"role\":\"tool\",\"content\":\"tool output\",\"timestamp\":\"2026-09-15T09:59:57Z\"}".to_string(),
        "{\"role\":\"user\",\"content\":\"injected marker\",\"timestamp\":\"2026-09-15T09:59:58Z\",\"injected\":true}".to_string(),
    ]
}

/// The text stream, parsed (laws 4-5): a `# …` header then one
/// `--- #N type=… ts=… ---` block per entry; the block body is the record
/// JSON (possibly clipped, with its sid:// pointer).
fn parsed_stream(text: &str) -> (String, Vec<common::text::Block>) {
    let header = common::text::header(text);
    let blocks = common::text::blocks(text);
    assert!(
        header.contains("extract_by_type"),
        "the header names the tool: {header}"
    );
    (header, blocks)
}

/// The paging triple from the header: (start, end, total).
fn paging_of(text: &str) -> (usize, usize, usize) {
    let h = common::text::header(text);
    let p = common::text::paging(&h).expect("the header carries the paging line");
    (p.0, p.1, p.2)
}

/// Parse a block body as the record JSON.
fn body_json(b: &common::text::Block) -> serde_json::Value {
    serde_json::from_str(b.body.trim())
        .unwrap_or_else(|e| panic!("block body is JSON ({e}): {}", b.body))
}

#[test]
fn extract_by_type_all_selects_every_type_and_format_is_parseable() {
    let root = scratch("all");
    make_session(&root, "session_20260915_095955_51a9645a", &sample_lines());
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&root);
    init(&mut reader, &mut stdin);
    send(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"extract_by_type","arguments":{"session_id":"51a9645a","full":true,"types":["all"]}}}),
    );
    let resp = read_id(&mut reader, 2);
    let text = text_of(&resp);

    let (header, records) = parsed_stream(&text);
    assert!(header.contains("(vibe)"), "{header}");
    let (start, end, total) = paging_of(&text);
    assert_eq!(
        (start, end, total),
        (0, 3, 3),
        "the injected record never counts: {header}"
    );

    // injected user message excluded -> 3 entry blocks (user, assistant, tool)
    assert_eq!(records.len(), 3, "injected excluded: {records:?}");
    for r in &records {
        assert!(
            ["type=user", "type=assistant", "type=tool", "type=thinking"]
                .contains(&r.kind.as_str()),
            "{r:?}"
        );
        assert!(!r.ts.is_empty(), "{r:?}");
        assert!(
            body_json(r).is_object(),
            "the raw record rides the entry block: {r:?}"
        );
    }
    // Multiline content survived as data inside the block.
    let assistant = records.iter().find(|r| r.kind == "type=assistant").unwrap();
    assert!(
        body_json(assistant)["content"]
            .as_str()
            .unwrap_or("")
            .contains('\n'),
        "embedded newline is content, not a line break: {assistant:?}"
    );
    reap_mcp(&mut child, &cwd);
}

#[test]
fn extract_by_type_single_type_filter() {
    let root = scratch("filter");
    make_session(&root, "session_20260915_095955_51a9645a", &sample_lines());
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&root);
    init(&mut reader, &mut stdin);
    send(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"extract_by_type","arguments":{"session_id":"51a9645a","full":true,"types":["user"]}}}),
    );
    let resp = read_id(&mut reader, 2);
    let text = text_of(&resp);
    let (_header, records) = parsed_stream(&text);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].kind, "type=user");
    reap_mcp(&mut child, &cwd);
}

#[test]
fn extract_by_type_unknown_type_errors() {
    let root = scratch("unknown");
    make_session(&root, "session_20260915_095955_51a9645a", &sample_lines());
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&root);
    init(&mut reader, &mut stdin);
    send(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"extract_by_type","arguments":{"session_id":"51a9645a","full":true,"types":["bogus"]}}}),
    );
    let resp = read_id(&mut reader, 2);
    assert_eq!(
        resp.pointer("/result/isError").and_then(|v| v.as_bool()),
        Some(true)
    );
    assert!(text_of(&resp).contains("bogus"));
    reap_mcp(&mut child, &cwd);
}

#[test]
fn extract_by_type_is_bounded_with_notice() {
    let root = scratch("bounded");
    let big = "y".repeat(2000);
    let lines: Vec<String> = (0..500).map(|i| format!("{{\"role\":\"user\",\"content\":\"m{i} {big}\",\"timestamp\":\"2026-09-15T09:59:55Z\",\"injected\":false}}")).collect();
    make_session(&root, "session_20260915_095955_51a9645a", &lines);
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&root);
    init(&mut reader, &mut stdin);
    send(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"extract_by_type","arguments":{"session_id":"51a9645a","full":true,"types":["user"]}}}),
    );
    let resp = read_id(&mut reader, 2);
    let text = text_of(&resp);
    assert!(text.len() <= 8 * 1024 * 1024);
    let (header, records) = parsed_stream(&text);
    let (start, end, total) = paging_of(&text);
    assert_eq!(total, 500, "the header states the record count: {header}");
    assert_eq!(end - start, 100, "the default limit-100 window: {header}");
    assert_eq!(
        records.len(),
        100,
        "the default limit-100 window is 100 entry blocks"
    );
    assert!(
        !text.contains("EOF-TRUNCATED"),
        "the window fits the 8 MiB ceiling: {text}"
    );
    reap_mcp(&mut child, &cwd);
}

#[test]
fn extract_by_type_omitted_types_defaults_to_all() {
    let root = scratch("omitted");
    make_session(&root, "session_20260915_095955_51a9645a", &sample_lines());
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&root);
    init(&mut reader, &mut stdin);
    send(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"extract_by_type","arguments":{"session_id":"51a9645a","full":true}}}),
    );
    let resp = read_id(&mut reader, 2);
    let text = text_of(&resp);
    let (header, records) = parsed_stream(&text);
    assert_eq!(
        records.len(),
        3,
        "all types, injected excluded: {records:?}"
    );
    assert!(
        header
            .contains("types: user,assistant,tool,thinking,todo,compaction,questions,model_change"),
        "the header echoes all eight folded types: {header}"
    );
    assert!(records.iter().all(|r| r.kind != "type=todo"), "{records:?}");
    reap_mcp(&mut child, &cwd);
}

#[test]
fn extract_by_type_include_toggle_at_mcp_level() {
    let root = scratch("toggle");
    make_session(&root, "session_20260915_095955_51a9645a", &sample_lines());
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&root);
    init(&mut reader, &mut stdin);
    // Default: injected skipped (3 records). With the toggle: 4.
    send(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"extract_by_type","arguments":{"session_id":"51a9645a","full":true,"types":["user"],"include_injected":true}}}),
    );
    let resp = read_id(&mut reader, 2);
    let text = text_of(&resp);
    let (_header, records) = parsed_stream(&text);
    assert_eq!(
        records.len(),
        2,
        "injected user record included: {records:?}"
    );
    let injected = records
        .iter()
        .find(|r| body_json(r)["content"] == "injected marker")
        .expect("injected record present");
    assert_eq!(
        body_json(injected)["injected"],
        true,
        "record carries the injected flag: {injected:?}"
    );
    reap_mcp(&mut child, &cwd);
}

#[test]
fn legacy_vibe_entries_omit_internal_tool_summary_on_every_role() {
    let root = scratch("summary-omission");
    let lines = vec![
        r#"{"role":"user","content":"run it","tool_calls_summary":[],"timestamp":"2026-09-15T09:59:55Z","injected":false}"#.to_string(),
        r#"{"role":"assistant","content":"","tool_calls_summary":["bash: echo hi"],"timestamp":"2026-09-15T09:59:56Z","injected":false}"#.to_string(),
        r#"{"role":"tool","content":"hi","tool_calls_summary":[],"timestamp":"2026-09-15T09:59:57Z","injected":false}"#.to_string(),
    ];
    make_session(&root, "session_20260915_095955_51a9645a", &lines);
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&root);
    init(&mut reader, &mut stdin);
    send(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"extract_by_type","arguments":{"session_id":"51a9645a","full":true,"types":["all"]}}}),
    );
    let (_header, records) = parsed_stream(&text_of(&read_id(&mut reader, 2)));
    assert_eq!(records.len(), 3, "{records:?}");
    for record in &records {
        assert!(
            body_json(record).get("tool_calls_summary").is_none(),
            "legacy raw record must omit the internal field: {record:?}"
        );
    }
    let tool = records
        .iter()
        .find(|r| r.kind == "type=tool")
        .expect("tool record");
    let rec = body_json(tool);
    assert_eq!(rec["tool_call_name"], "bash");
    assert_eq!(rec["tool_call_input"], "echo hi");
    assert_eq!(rec["tool_calls"], serde_json::json!(["bash: echo hi"]));
    reap_mcp(&mut child, &cwd);
}

#[test]
fn legacy_vibe_native_tool_calls_attach_identity_to_tool_entry() {
    let root = scratch("native-call-identity");
    let lines = vec![
        r#"{"role":"assistant","content":"","tool_calls":[{"id":"call_0","index":0,"function":{"name":"bash","arguments":"{\"command\":\"cargo test\"}"},"type":"function"}],"timestamp":"2026-09-15T09:59:56Z","injected":false}"#.to_string(),
        r#"{"role":"tool","content":"test result: ok","timestamp":"2026-09-15T09:59:57Z","injected":false}"#.to_string(),
    ];
    make_session(&root, "session_20260915_095955_51a9645a", &lines);
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&root);
    init(&mut reader, &mut stdin);
    send(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"extract_by_type","arguments":{"session_id":"51a9645a","full":true,"types":["tool"]}}}),
    );
    let (_header, records) = parsed_stream(&text_of(&read_id(&mut reader, 2)));
    assert_eq!(records.len(), 1, "{records:?}");
    let tool = body_json(&records[0]);
    assert_eq!(tool["content"], "test result: ok");
    assert_eq!(tool["tool_call_name"], "bash");
    assert_eq!(
        tool["tool_call_input"],
        serde_json::json!({"command":"cargo test"})
    );
    assert_eq!(tool["tool_calls"], serde_json::json!(["bash: cargo test"]));
    assert!(tool.get("tool_calls_summary").is_none());
    reap_mcp(&mut child, &cwd);
}

#[test]
fn extract_by_type_positive_clamp_emits_a_valid_marked_preview() {
    let root = scratch("record-clamp");
    let lines = vec![format!(
        "{{\"role\":\"user\",\"content\":\"{}\",\"timestamp\":\"2026-09-15T09:59:55Z\",\"injected\":false}}",
        "z".repeat(2000)
    )];
    make_session(&root, "session_20260915_095955_51a9645a", &lines);
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&root);
    init(&mut reader, &mut stdin);
    send(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"extract_by_type","arguments":{"session_id":"51a9645a","full":true,"types":["user"],"max_record_bytes":128}}}),
    );
    let (header, records) = parsed_stream(&text_of(&read_id(&mut reader, 2)));
    assert_eq!(records.len(), 1, "{records:?}");
    let body = &records[0].body;
    // Law 3: the clip is visible and carries the resolvable sid:// pointer.
    assert!(body.contains("clipped"), "the clamp is visible: {body}");
    assert!(
        body.contains("sid://session_20260915_095955_51a9645a?record="),
        "the clip carries the sid:// pointer to the full record: {body}"
    );
    assert!(
        body.len() < 2000 + 200,
        "the block is cut near the clamp: {body}"
    );
    let _ = header;
    reap_mcp(&mut child, &cwd);
}

#[test]
fn cli_positive_clamp_emits_valid_json() {
    let root = scratch("cli-record-clamp");
    let lines = vec![format!(
        "{{\"role\":\"user\",\"content\":\"{}\",\"timestamp\":\"2026-09-15T09:59:55Z\",\"injected\":false}}",
        "z".repeat(2000)
    )];
    make_session(&root, "session_20260915_095955_51a9645a", &lines);
    let cwd = child_cwd("extract-clamp-cli");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_total-recall"))
        .args([
            "--harness",
            "vibe",
            "--session",
            "51a9645a",
            "--full",
            "--max-record-bytes",
            "128",
            "extract-by-type",
            "--type",
            "user",
        ])
        .current_dir(&cwd)
        .env("TOTAL_RECALL_VIBE_ROOT", &*root)
        .output()
        .expect("run cli extraction");
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).expect("utf8 stdout");
    let blocks = common::text::blocks(&stdout);
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].kind, "type=user");
    assert!(
        blocks[0].body.contains("clipped"),
        "the clamp is visible: {}",
        blocks[0].body
    );
    assert!(
        blocks[0]
            .body
            .contains("sid://session_20260915_095955_51a9645a?record="),
        "the clip carries the sid:// pointer: {}",
        blocks[0].body
    );
    let _ = std::fs::remove_dir_all(cwd);
}

#[test]
fn extract_by_type_tiny_max_bytes_overflows_to_the_file() {
    // The "even one record exceeds max_bytes" hard error is DEAD: the meta
    // plus the marker return, and the file carries every entry.
    let root = scratch("tinycap");
    make_session(&root, "session_20260915_095955_51a9645a", &sample_lines());
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&root);
    init(&mut reader, &mut stdin);
    send(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"extract_by_type","arguments":{"session_id":"51a9645a","full":true,"max_bytes":50}}}),
    );
    let resp = read_id(&mut reader, 2);
    assert_eq!(
        resp.pointer("/result/isError").and_then(|v| v.as_bool()),
        Some(false),
        "an overflowing extraction is NOT a tool error anymore: {resp}"
    );
    let text = text_of(&resp);
    let (head, tool, _rb, _tb, _tl, path, next) =
        common::text::marker(&text).expect("the marker is present with its pointer");
    assert_eq!(tool, "extract_by_type");
    assert!(
        !path.is_empty() && path.ends_with(".txt"),
        "file:// .txt overflow file: {path}"
    );
    assert!(
        std::path::Path::new(&path).is_file(),
        "the pointer resolves: {path}"
    );
    assert!(next > 1, "next_offset stated: {next}");
    let written = std::fs::read_to_string(&path).unwrap();
    let blocks = common::text::blocks(&written);
    assert_eq!(
        blocks.len(),
        3,
        "the file carries all 3 entries the response could not: {written}"
    );
    assert!(head.len() <= 50, "the returned head is at or under the cap");
    reap_mcp(&mut child, &cwd);
}

#[test]
fn extract_by_type_reports_compaction_window_when_not_full() {
    // #87: a non-full extract must not silently serve only the post-compaction
    // segment — the meta carries the window (begins_at_compaction + elided).
    let root = scratch("compaction-window");
    let lines = vec![
        "{\"role\":\"user\",\"content\":\"before\",\"timestamp\":\"2026-09-15T09:59:55Z\"}".to_string(),
        "{\"role\":\"assistant\",\"content\":\"context compaction\",\"timestamp\":\"2026-09-15T09:59:56Z\",\"injected\":true}".to_string(),
        "{\"role\":\"user\",\"content\":\"after\",\"timestamp\":\"2026-09-15T09:59:57Z\"}".to_string(),
        "{\"role\":\"assistant\",\"content\":\"answer\",\"timestamp\":\"2026-09-15T09:59:58Z\"}".to_string(),
    ];
    make_session(&root, "session_20260915_095955_51a9645a", &lines);
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&root);
    init(&mut reader, &mut stdin);
    send(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"extract_by_type","arguments":{"session_id":"51a9645a","full":false,"types":["all"]}}}),
    );
    let resp = read_id(&mut reader, 2);
    let header = common::text::header(&text_of(&resp));
    assert!(
        header.contains("begins at the last compaction")
            && header.contains("2 pre-compaction message(s) elided"),
        "non-full extract reports the compaction window in the header: {header}"
    );
    // Full read: no compaction slice note.
    send(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"extract_by_type","arguments":{"session_id":"51a9645a","full":true,"types":["all"]}}}),
    );
    let resp = read_id(&mut reader, 3);
    let header = common::text::header(&text_of(&resp));
    assert!(
        !header.contains("begins at the last compaction"),
        "full extract has no compaction slice: {header}"
    );
    reap_mcp(&mut child, &cwd);
}
