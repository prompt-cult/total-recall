//! #8: extract_messages / extract_user_messages return bounded envelopes that
//! never exceed the byte ceiling, with an explicit truncation notice and
//! next_offset paging — asserted through the real MCP stdio server.

mod common;

use std::io::{BufRead, Write};

use common::scratch::{child_cwd, scratch};

/// Build a vibe session dir with `n` user messages of ~`msg_len` chars each.
fn make_big_session(root: &std::path::Path, name: &str, n: usize, msg_len: usize) {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let body = "x".repeat(msg_len);
    let mut out = String::new();
    for i in 0..n {
        out.push_str(&format!(
            "{{\"role\":\"user\",\"content\":\"msg{i} {body}\",\"timestamp\":\"2026-09-15T09:59:55Z\",\"injected\":false}}\n"
        ));
    }
    std::fs::write(dir.join("messages.jsonl"), out).unwrap();
    std::fs::write(
        dir.join("meta.json"),
        format!(
            "{{\"session_id\":\"uuid-{name}\",\"start_time\":\"2026-09-15T09:59:55+00:00\",\"end_time\":\"2026-09-15T10:00:00+00:00\",\"title\":\"big\",\"total_messages\":{n}}}"
        ),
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
        let n = reader.read_line(&mut line).unwrap();
        assert!(n > 0, "server closed stdout before id {id}");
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
    assert!(read_id(reader, 1).get("result").is_some());
    send(
        stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    );
}

fn call_tool(
    reader: &mut std::io::BufReader<std::process::ChildStdout>,
    stdin: &mut std::process::ChildStdin,
    id: i64,
    name: &str,
    args: serde_json::Value,
) -> serde_json::Value {
    send(
        stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}}),
    );
    read_id(reader, id)
}

fn result_text(resp: &serde_json::Value) -> String {
    resp.pointer("/result/content")
        .and_then(|c| c.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn extract_messages_is_bounded_with_truncation_notice() {
    let root = scratch("big");
    // ~3000 messages * ~2KB = ~6MB raw; forces record_limit truncation at 100.
    make_big_session(&root, "session_20260915_095955_51a9645a", 3000, 2000);
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&root);
    init(&mut reader, &mut stdin);

    let resp = call_tool(
        &mut reader,
        &mut stdin,
        2,
        "extract_messages",
        serde_json::json!({
            "session_id": "51a9645a", "full": true
        }),
    );
    assert!(
        resp.pointer("/result/isError").and_then(|v| v.as_bool()) != Some(true),
        "not a tool error: {resp}"
    );
    let text = result_text(&resp);
    // Bounded: never emits the full ~6MB.
    assert!(
        text.len() <= 8 * 1024 * 1024,
        "payload under ceiling, got {}",
        text.len()
    );
    // Law 5: text header states the paging contract (#149): the default
    // window is the most recent 100 of 3000, stated explicitly.
    let header = common::text::header(&text);
    assert!(header.contains("extract_messages"), "{header}");
    let (start, end, total, next) = common::text::paging(&header).expect("paging line");
    assert_eq!(
        total, 3000,
        "the header states the session's record count: {header}"
    );
    assert_eq!(
        (start, end),
        (2900, 3000),
        "default limit-100 tail window: {header}"
    );
    assert!(
        next.contains("none"),
        "the tail window is fully covered: {header}"
    );
    let blocks = common::text::blocks(&text);
    assert_eq!(blocks.len(), 100, "the default window is 100 blocks");
    for b in &blocks {
        assert!(
            b.kind.starts_with('[') && b.kind.ends_with(']'),
            "each block is a [ROLE]: {b:?}"
        );
    }
    reap_mcp(&mut child, &cwd);
}

#[test]
fn extract_messages_next_offset_pages_through_session() {
    let root = scratch("paging");
    make_big_session(&root, "session_20260915_095955_51a9645a", 250, 100);
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&root);
    init(&mut reader, &mut stdin);

    // Page 1: offset 0, limit 100. The next offset is derived from what the
    // response returned: offset + record count.
    let p1 = call_tool(
        &mut reader,
        &mut stdin,
        2,
        "extract_messages",
        serde_json::json!({
            "session_id": "51a9645a", "full": true, "offset": 0, "limit": 100
        }),
    );
    let t1 = result_text(&p1);
    let h1 = common::text::header(&t1);
    let (s1, e1, tot1, next1) = common::text::paging(&h1).expect("paging line: {h1}");
    assert_eq!((s1, e1, tot1), (0, 100, 250), "{h1}");
    assert_eq!(
        next1, "100",
        "the header's next_offset is the continuation: {h1}"
    );
    let blocks1 = common::text::blocks(&t1);
    assert_eq!(blocks1.len(), 100, "the page returns limit blocks");
    let next = 100usize;

    // Page 2: follow the derived offset.
    let p2 = call_tool(
        &mut reader,
        &mut stdin,
        3,
        "extract_messages",
        serde_json::json!({
            "session_id": "51a9645a", "full": true, "offset": next, "limit": 100
        }),
    );
    let t2 = result_text(&p2);
    let h2 = common::text::header(&t2);
    let (s2, e2, _tot2, _next2) = common::text::paging(&h2).expect("paging line: {h2}");
    assert_eq!((s2, e2), (100, 200), "page 2 follows next_offset: {h2}");
    let blocks2 = common::text::blocks(&t2);

    // Distinct pages, no overlap
    let m1: std::collections::HashSet<String> = blocks1.iter().map(|b| b.body.clone()).collect();
    let m2: std::collections::HashSet<String> = blocks2.iter().map(|b| b.body.clone()).collect();
    assert!(m1.is_disjoint(&m2), "pages must not overlap");
    reap_mcp(&mut child, &cwd);
}

#[test]
fn extract_user_messages_is_bounded() {
    let root = scratch("user");
    make_big_session(&root, "session_20260915_095955_51a9645a", 2000, 1500);
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&root);
    init(&mut reader, &mut stdin);

    let resp = call_tool(
        &mut reader,
        &mut stdin,
        2,
        "extract_user_messages",
        serde_json::json!({
            "session_id": "51a9645a"
        }),
    );
    let text = result_text(&resp);
    assert!(text.len() <= 8 * 1024 * 1024, "user_messages under ceiling");
    let header = common::text::header(&text);
    assert!(header.contains("extract_user_messages"), "{header}");
    let (_s, _e, total, _n) = common::text::paging(&header).expect("paging line: {header}");
    assert_eq!(
        total, 2000,
        "every fixture record is a user record: {header}"
    );
    let blocks = common::text::blocks(&text);
    assert_eq!(blocks.len(), 100, "the default window is 100 blocks");
    for b in &blocks {
        assert_eq!(b.kind, "[USER]", "user messages only: {b:?}");
    }
    reap_mcp(&mut child, &cwd);
}

#[test]
fn extract_messages_rejects_excessive_limit() {
    let root = scratch("limit");
    make_big_session(&root, "session_20260915_095955_51a9645a", 10, 10);
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&root);
    init(&mut reader, &mut stdin);
    let resp = call_tool(
        &mut reader,
        &mut stdin,
        2,
        "extract_messages",
        serde_json::json!({
            "session_id": "51a9645a", "full": true, "limit": 5000
        }),
    );
    assert_eq!(
        resp.pointer("/result/isError").and_then(|v| v.as_bool()),
        Some(true),
        "over-max limit is a tool error"
    );
    reap_mcp(&mut child, &cwd);
}

#[test]
fn extract_messages_small_max_bytes_drives_byte_cap() {
    let root = scratch("bytecap");
    // 3000 * ~2KB = 6MB; window default 100 records ~200KB; budget 50KB
    // forces the byte cap inside the window: the fitting-prefix array plus
    // the marker return, and the overflow file carries the whole window.
    make_big_session(&root, "session_20260915_095955_51a9645a", 3000, 2000);
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&root);
    init(&mut reader, &mut stdin);
    let resp = call_tool(
        &mut reader,
        &mut stdin,
        2,
        "extract_messages",
        serde_json::json!({
            "session_id": "51a9645a", "full": true, "max_bytes": 50000
        }),
    );
    assert!(
        resp.pointer("/result/isError").and_then(|v| v.as_bool()) != Some(true),
        "not a tool error: {resp}"
    );
    let text = result_text(&resp);
    let (head, tool, _rb, _tb, _tl, path, next) = common::text::marker(&text)
        .expect("the byte cap overflows into the marker with its pointer");
    assert_eq!(tool, "extract_messages");
    assert!(
        head.len() <= 50000,
        "the text prefix respects max_bytes, got {}",
        head.len()
    );
    let head_blocks = common::text::blocks(&head);
    assert!(
        head_blocks.len() < 100,
        "the byte cap cuts inside the window: {} blocks",
        head_blocks.len()
    );
    assert!(next > 1, "next_offset stated: {next}");
    assert!(
        std::path::Path::new(&path).is_file(),
        "the file:// pointer resolves: {path}"
    );
    let written = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        common::text::blocks(&written).len(),
        100,
        "the file carries every block in the window"
    );
    reap_mcp(&mut child, &cwd);
}

#[test]
fn extract_messages_offset_past_end_is_not_truncated() {
    let root = scratch("pastend");
    make_big_session(&root, "session_20260915_095955_51a9645a", 50, 100);
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&root);
    init(&mut reader, &mut stdin);
    let resp = call_tool(
        &mut reader,
        &mut stdin,
        2,
        "extract_messages",
        serde_json::json!({
            "session_id": "51a9645a", "full": true, "offset": 99999, "limit": 100
        }),
    );
    let text = result_text(&resp);
    let header = common::text::header(&text);
    let (s, e, total, next) = common::text::paging(&header).expect("paging line: {header}");
    assert_eq!((s, e, total), (50, 50, 50), "an empty window: {header}");
    assert!(next.contains("none"), "{header}");
    assert_eq!(
        common::text::blocks(&text).len(),
        0,
        "no blocks in an empty window"
    );
    assert!(
        !text.contains("EOF-TRUNCATED"),
        "nothing was cut, no marker: {text}"
    );
    reap_mcp(&mut child, &cwd);
}

#[test]
fn extract_messages_tiny_max_bytes_overflows_to_the_file() {
    // The "even one record exceeds max_bytes" hard error is DEAD: the meta
    // plus the marker return, and the file carries every record — the fix a
    // caller used to be told to make by hand is now automatic.
    let root = scratch("tinycap");
    make_big_session(&root, "session_20260915_095955_51a9645a", 10, 500);
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&root);
    init(&mut reader, &mut stdin);
    let resp = call_tool(
        &mut reader,
        &mut stdin,
        2,
        "extract_messages",
        serde_json::json!({
            "session_id": "51a9645a", "full": true, "max_bytes": 100
        }),
    );
    assert_eq!(
        resp.pointer("/result/isError").and_then(|v| v.as_bool()),
        Some(false),
        "an overflowing extraction is NOT a tool error anymore: {resp}"
    );
    let text = result_text(&resp);
    let (_head, tool, _rb, _tb, _tl, path, _next) =
        common::text::marker(&text).expect("the marker names the overflow file");
    assert_eq!(tool, "extract_messages");
    let written = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        common::text::blocks(&written).len(),
        10,
        "the file carries all 10 records the response could not"
    );
    reap_mcp(&mut child, &cwd);
}
