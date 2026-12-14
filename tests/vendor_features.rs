//! The LLM vendors are opt-in compile-time cargo features (`mercury`,
//! `mistral`), so the default build is vendor-free: every log-mining, help and
//! skill tool keeps working losslessly and the three summary-LLM tools stay
//! out of `tools/list`. Direct calls still explain the missing cargo feature
//! instead of failing silently.
//!
//! The binary is always spawned with the vendor key variables removed AND the
//! working directory pointed at an empty scratch dir, so a developer's real
//! `.env` can never be picked up and no request can reach a real API.

mod common;

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use common::scratch::{child_cwd, scratch};
use total_recall::mercury::{
    VENDORS, provider_for, unknown_provider_error, vendor_not_compiled_error,
};

const MERCURY_KEY: &str = "INCEPTION_API_KEY";
const MISTRAL_KEY: &str = "MISTRAL_API_KEY";

fn default_key() -> Option<&'static str> {
    if cfg!(feature = "mercury") {
        Some(MERCURY_KEY)
    } else if cfg!(feature = "mistral") {
        Some(MISTRAL_KEY)
    } else {
        None
    }
}

// --- Feature surface (pure, no I/O) ---

#[test]
fn vendors_list_reflects_the_compiled_features() {
    assert_eq!(
        VENDORS.contains(&"mercury"),
        cfg!(feature = "mercury"),
        "VENDORS must track the `mercury` feature"
    );
    assert_eq!(
        VENDORS.contains(&"mistral"),
        cfg!(feature = "mistral"),
        "VENDORS must track the `mistral` feature"
    );
}

#[test]
fn vendor_not_compiled_error_names_the_feature_and_the_rebuild() {
    let msg = vendor_not_compiled_error("mercury");
    assert!(
        msg.contains("not compiled into this build"),
        "must say the vendor is absent: {msg}"
    );
    assert!(
        msg.contains("`mercury`"),
        "must name the cargo feature: {msg}"
    );
    assert!(
        msg.contains("--features mercury"),
        "must name the rebuild command: {msg}"
    );
    assert!(
        msg.contains("no LLM calls") && msg.contains("no API key"),
        "must state what a vendor-free build does: {msg}"
    );
    for vendor in VENDORS {
        assert!(
            msg.contains(vendor),
            "must list the vendors that ARE compiled in: {msg}"
        );
    }
}

#[test]
fn unknown_provider_error_lists_the_compiled_vendors() {
    let msg = unknown_provider_error("bogus");
    assert!(msg.contains("bogus"), "must echo the bad name: {msg}");
    assert!(
        msg.contains("unknown LLM provider"),
        "must name the failure: {msg}"
    );
    assert!(
        msg.contains("--provider"),
        "must name the flag that carries it: {msg}"
    );
    for vendor in VENDORS {
        assert!(
            msg.contains(vendor),
            "must list the compiled vendors: {msg}"
        );
    }
}

/// `MercuryProvider` is not `Debug`, so assert the error by hand rather than
/// through `expect_err`.
fn provider_err(name: Option<&str>) -> String {
    match provider_for(name) {
        Ok(_) => panic!("provider {name:?} must be refused in this build"),
        Err(e) => format!("{e:#}"),
    }
}

#[test]
fn unknown_provider_is_refused() {
    let msg = provider_err(Some("bogus"));
    assert!(msg.contains("bogus"), "{msg}");
    assert!(msg.contains("unknown LLM provider"), "{msg}");
}

#[cfg(not(any(feature = "mercury", feature = "mistral")))]
#[test]
fn default_provider_lookup_reports_the_missing_build_not_a_missing_key() {
    let msg = provider_err(None);
    assert!(
        msg.contains("not compiled into this build"),
        "must report the build, not a key: {msg}"
    );
    assert!(
        !msg.contains(MERCURY_KEY),
        "a vendor-free build must not ask for a key: {msg}"
    );
}

#[cfg(not(feature = "mistral"))]
#[test]
fn mistral_lookup_reports_the_missing_feature() {
    let msg = provider_err(Some("mistral"));
    assert!(msg.contains("not compiled into this build"), "{msg}");
    assert!(msg.contains("--features mistral"), "{msg}");
}

// --- Fixture + process helpers ---
//
// The scratch directories themselves live in `tests/common/scratch.rs`, shared
// with the rest of the suite: one implementation, named per call, so a tag can
// never make two live tests share a directory. `scratch` is target-local
// because no child ever runs in it; `child_cwd` is the bare `temp_dir()` variant
// used for the children's working directories, where a `.env` above the
// directory would mean live vendor API calls.

const SESSION_ID: &str = "51a9645a";

/// A vibe session dir with two user messages and one assistant reply, so the
/// LLM-backed paths get past session resolution and reach provider creation.
fn make_session(root: &Path) {
    let dir = root.join("session_20260915_095955_51a9645a");
    std::fs::create_dir_all(&dir).unwrap();
    let lines = [
        r#"{"role":"user","content":"build the vendor feature gate","timestamp":"2026-09-15T09:59:55Z","injected":false}"#,
        r#"{"role":"assistant","content":"on it","timestamp":"2026-09-15T09:59:56Z","injected":false}"#,
        r#"{"role":"user","content":"keep recall working","timestamp":"2026-09-15T09:59:57Z","injected":false}"#,
    ];
    std::fs::write(dir.join("messages.jsonl"), lines.join("\n") + "\n").unwrap();
    std::fs::write(
        dir.join("meta.json"),
        r#"{"session_id":"uuid-vendor","start_time":"2026-09-15T09:59:55+00:00","end_time":"2026-09-15T10:00:00+00:00","title":"vendor","total_messages":3}"#,
    )
    .unwrap();
}

/// Run the CLI with the vendor keys removed and an empty CWD (so no `.env`).
fn run_cli(tag: &str, root: &Path, args: &[&str]) -> std::process::Output {
    let empty_cwd = child_cwd(tag);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_total-recall"));
    cmd.args(args)
        .current_dir(&empty_cwd)
        .env("TOTAL_RECALL_VIBE_ROOT", root)
        .env_remove(MERCURY_KEY)
        .env_remove(MISTRAL_KEY);
    let out = cmd.output().expect("failed to spawn total-recall binary");
    // `output()` has joined, so this child is gone and its scratch dir is ours
    // to clear. Unique names mean this cannot touch another test's directory.
    let _ = std::fs::remove_dir_all(&empty_cwd);
    out
}

// --- Log mining is unaffected by the vendor features (all configurations) ---

#[test]
fn list_and_user_messages_work_without_any_vendor() {
    let root = scratch("tools");
    make_session(&root);

    let out = run_cli(
        "list",
        &root,
        &["--harness", "vibe", "--session", SESSION_ID, "list"],
    );
    assert!(
        out.status.success(),
        "list must work in every build: stderr {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains(SESSION_ID),
        "list must report the fixture session: {stdout}"
    );

    let out = run_cli(
        "umsg",
        &root,
        &[
            "--harness",
            "vibe",
            "--session",
            SESSION_ID,
            "user-messages",
        ],
    );
    assert!(
        out.status.success(),
        "user-messages must work in every build: stderr {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("keep recall working"),
        "user-messages must still mine the log: {stdout}"
    );
}

#[test]
fn extract_by_type_works_without_any_vendor() {
    let root = scratch("bytype");
    make_session(&root);
    let out = run_cli(
        "bytype",
        &root,
        &[
            "--harness",
            "vibe",
            "--session",
            SESSION_ID,
            "extract-by-type",
            "--type",
            "user",
        ],
    );
    assert!(
        out.status.success(),
        "extract-by-type must work in every build: stderr {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("keep recall working"),
        "must still mine the log: {stdout}"
    );
}

// --- CLI LLM paths: explicit vendor error, never a key error, no network ---

// --- CLI summary paths: the key or feature error wins before session resolution ---

fn run_summary_without_key(tag: &str, args: &[&str]) -> std::process::Output {
    // Deliberately no fixture and no sessions: the opt-in guard must fail
    // before adapter/session work with the actionable setup error.
    run_cli(tag, Path::new("/path/that/does/not/exist"), args)
}

fn assert_cli_guard_error(stderr: &str, expected_key: Option<&str>) {
    if let Some(key) = expected_key {
        assert!(
            stderr.contains(key),
            "stderr must name the required env var {key}: {stderr}"
        );
        assert!(
            stderr.contains("export "),
            "stderr must tell the user how to set it: {stderr}"
        );
        assert!(
            !stderr.contains("not compiled into this build"),
            "a compiled vendor needs its key, not a rebuild: {stderr}"
        );
    } else {
        assert!(
            stderr.contains("not compiled into this build")
                && stderr.contains("--features mercury"),
            "stderr must name the missing vendor feature and rebuild: {stderr}"
        );
        assert!(
            !stderr.contains(MERCURY_KEY),
            "a vendor-free build must not ask for a key: {stderr}"
        );
    }
    assert!(
        !stderr.contains("No sessions found"),
        "the key guard must run before session resolution: {stderr}"
    );
}

#[test]
fn cli_chat_with_summary_llm_guard_names_the_selected_key_or_feature() {
    let out = run_summary_without_key(
        "cli-chat-guard",
        &["--harness", "vibe", "chat-with-summary-llm", "hello"],
    );
    assert!(!out.status.success(), "chat-with-summary-llm must fail");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_cli_guard_error(&stderr, default_key());
}

#[test]
fn cli_summarise_from_guard_names_the_selected_key_or_feature() {
    let out = run_summary_without_key(
        "cli-summarise-guard",
        &["--harness", "vibe", "summarise-from", "--from-id", "1"],
    );
    assert!(!out.status.success(), "summarise-from must fail");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_cli_guard_error(&stderr, default_key());
}

#[test]
fn cli_prior_period_guard_names_the_selected_key_or_feature() {
    let out = run_summary_without_key(
        "cli-prior-guard",
        &["--harness", "vibe", "prior-period-summary"],
    );
    assert!(!out.status.success(), "prior-period-summary must fail");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_cli_guard_error(&stderr, default_key());
}

#[cfg(feature = "mistral")]
#[test]
fn cli_mistral_selection_names_the_mistral_key() {
    let out = run_summary_without_key(
        "cli-mistral-guard",
        &[
            "--harness",
            "vibe",
            "--provider",
            "mistral",
            "prior-period-summary",
        ],
    );
    assert!(!out.status.success(), "prior-period-summary must fail");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_cli_guard_error(&stderr, Some(MISTRAL_KEY));
}

#[test]
fn cli_lossless_help_needs_no_key_or_session() {
    let cwd = child_cwd("cli-lossless-help");
    let help = Command::new(env!("CARGO_BIN_EXE_total-recall"))
        .arg("--help")
        .current_dir(&cwd)
        .env_remove(MERCURY_KEY)
        .env_remove(MISTRAL_KEY)
        .output()
        .expect("spawn help");
    let _ = std::fs::remove_dir_all(&cwd);
    assert!(help.status.success(), "help must always succeed");
    let stdout = String::from_utf8_lossy(&help.stdout);
    for name in [
        "list",
        "summary-cache",
        "line-histogram",
        "skill",
        "chat-with-summary-llm",
    ] {
        assert!(
            stdout.contains(name),
            "help must still describe the full CLI: missing {name}: {stdout}"
        );
    }
}

#[test]
fn cli_lossless_skill_needs_no_key_or_session() {
    let cwd = child_cwd("cli-lossless-skill");
    let skill = Command::new(env!("CARGO_BIN_EXE_total-recall"))
        .arg("skill")
        .current_dir(&cwd)
        .env_remove(MERCURY_KEY)
        .env_remove(MISTRAL_KEY)
        .output()
        .expect("spawn skill");
    let _ = std::fs::remove_dir_all(&cwd);
    assert!(skill.status.success(), "skill must always succeed");
    let stdout = String::from_utf8_lossy(&skill.stdout);
    assert!(
        stdout.contains("line_histogram") || stdout.contains("summarise_from"),
        "skill must serve the usage guide: {stdout}"
    );
}

#[cfg(not(any(feature = "mercury", feature = "mistral")))]
#[test]
fn vendor_free_prior_period_explains_the_build() {
    let root = scratch("prior-period");
    make_session(&root);
    let out = run_cli(
        "prior-period",
        &root,
        &["--harness", "vibe", "prior-period-summary"],
    );
    assert!(
        !out.status.success(),
        "prior-period-summary must exit non-zero"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("not compiled into this build"),
        "must explain the missing feature: {stderr}"
    );
    assert!(
        !stderr.contains(MERCURY_KEY),
        "a vendor-free build must not ask for a key: {stderr}"
    );
}

#[cfg(any(feature = "mercury", feature = "mistral"))]
#[test]
fn compiled_default_prior_period_reports_the_missing_key() {
    let root = scratch("keyed");
    make_session(&root);
    let out = run_cli(
        "keyed",
        &root,
        &["--harness", "vibe", "prior-period-summary"],
    );
    assert!(
        !out.status.success(),
        "prior-period-summary must exit non-zero"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    let key = default_key().expect("this test only runs with a compiled vendor");
    assert!(
        stderr.contains(key),
        "a vendor build with no key must name the key {key}: {stderr}"
    );
    assert!(
        !stderr.contains("not compiled into this build"),
        "a vendor build must not claim the feature is missing: {stderr}"
    );
}

#[cfg(not(feature = "mistral"))]
#[test]
fn vendor_free_mistral_selection_explains_the_feature() {
    let root = scratch("mistral");
    make_session(&root);
    let out = run_cli(
        "mistral",
        &root,
        &[
            "--harness",
            "vibe",
            "--provider",
            "mistral",
            "prior-period-summary",
        ],
    );
    assert!(
        !out.status.success(),
        "prior-period-summary must exit non-zero"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("--features mistral"),
        "must name the feature to rebuild with: {stderr}"
    );
}

// --- MCP: the lossless inventory is unconditional; the lossy surface is key-gated ---

/// An MCP child, plus the scratch working directory it was spawned in.
///
/// The directory is returned because the child outlives this function: it must
/// stay on disk until the caller has killed the child. Only the caller, which
/// owns the `Child`, can safely clear it.
fn spawn_mcp(
    root: &Path,
) -> (
    std::process::Child,
    std::io::BufReader<std::process::ChildStdout>,
    std::process::ChildStdin,
    PathBuf,
) {
    let empty_cwd = child_cwd("mcp");
    let mut child = Command::new(env!("CARGO_BIN_EXE_total-recall"))
        .args(["--harness", "vibe", "mcp"])
        .current_dir(&empty_cwd)
        .env("TOTAL_RECALL_VIBE_ROOT", root)
        .env_remove(MERCURY_KEY)
        .env_remove(MISTRAL_KEY)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn mcp");
    let stdout = child.stdout.take().unwrap();
    let stdin = child.stdin.take().unwrap();
    (child, std::io::BufReader::new(stdout), stdin, empty_cwd)
}

/// Clear a child's scratch working directory, once that child has been killed.
fn reap_mcp(child: &mut std::process::Child, cwd: &Path) {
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

// Used by the vendor-free and both vendor-matrix call tests (#138: the
// matrix tests must not assume Mercury is the default).
#[cfg(any(
    feature = "mercury",
    feature = "mistral",
    not(any(feature = "mercury", feature = "mistral"))
))]
fn call_tool(
    reader: &mut std::io::BufReader<std::process::ChildStdout>,
    stdin: &mut std::process::ChildStdin,
    id: i64,
    name: &str,
) -> serde_json::Value {
    // Only the fields every tool takes: a tool rejects a parameter it does not
    // accept by name, so a shared argument soup would test the rejection, not
    // the vendor.
    send(
        stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":{"session_id":SESSION_ID}}}),
    );
    read_id(reader, id)
}

fn tool_names(resp: &serde_json::Value) -> Vec<String> {
    resp.pointer("/result/tools")
        .and_then(|t| t.as_array())
        .map(|tools| {
            tools
                .iter()
                .filter_map(|t| t.get("name").and_then(|n| n.as_str()))
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn lossless_tools_are_registered_in_every_build() {
    let root = scratch("tools_list");
    make_session(&root);
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&root);
    init(&mut reader, &mut stdin);

    send(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    );
    let names = tool_names(&read_id(&mut reader, 2));
    reap_mcp(&mut child, &cwd);

    // These tools return lossless source material or help: they need neither
    // a compiled vendor nor a key and must always be discoverable.
    for expected in [
        "help",
        "skill",
        "line_histogram",
        "summary_cache",
        "cache_delete_latest",
        "list_sessions",
        "profile_session",
        "extract_messages",
        "extract_user_messages",
        "extract_by_type",
        "search",
        "he_said_she_said_they_did",
    ] {
        assert!(
            names.iter().any(|n| n == expected),
            "tools/list must advertise lossless tool {expected}, got {names:?}"
        );
    }

    let llm_tools: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|name| {
            [
                "summarise_from",
                "prior_period_summary",
                "chat_with_summary_llm",
            ]
            .contains(name)
        })
        .collect();
    if total_recall::mercury::VENDORS.is_empty() {
        assert!(
            llm_tools.is_empty(),
            "a vendor-free build must hide summary-LLM tools, got {llm_tools:?}"
        );
    } else {
        assert!(
            llm_tools.is_empty(),
            "without the default provider key the summary tools must be hidden, got {llm_tools:?}"
        );
    }
}

/// The server is built with a harness only: no provider argument can reach it,
/// so a tool description that advertises `--provider` is promising a selector
/// the agent does not have. The CLI flag is honest where it is documented.
#[test]
fn no_mcp_tool_description_advertises_the_provider_flag() {
    let root = scratch("tools_list_provider");
    make_session(&root);
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&root);
    init(&mut reader, &mut stdin);

    send(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    );
    let tools = read_id(&mut reader, 2);
    reap_mcp(&mut child, &cwd);

    let tools = tools
        .pointer("/result/tools")
        .and_then(|t| t.as_array())
        .expect("tools/list response must contain result.tools");
    assert!(!tools.is_empty(), "tools/list returned no tools");
    for tool in tools {
        let name = tool.get("name").and_then(|n| n.as_str()).unwrap_or("");
        let desc = tool
            .get("description")
            .and_then(|d| d.as_str())
            .unwrap_or("");
        assert!(
            !desc.contains("--provider"),
            "tool {name} advertises --provider, which the MCP server cannot read: {desc}"
        );
    }
}

#[cfg(not(any(feature = "mercury", feature = "mistral")))]
#[test]
fn vendor_free_direct_mcp_call_reports_the_build() {
    let root = scratch("mcp_call");
    make_session(&root);
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&root);
    init(&mut reader, &mut stdin);

    let resp = call_tool(&mut reader, &mut stdin, 2, "prior_period_summary");
    reap_mcp(&mut child, &cwd);
    let text = serde_json::to_string(&resp).unwrap();
    assert!(
        text.contains("not compiled into this build"),
        "the tool must report the missing feature: {text}"
    );
    assert!(
        resp.pointer("/result/isError") == Some(&serde_json::Value::Bool(true)),
        "a direct call to a hidden tool must still be a tool error, not a protocol error: {text}"
    );
}

#[cfg(feature = "mistral")]
#[test]
fn mistral_build_direct_mcp_call_reports_the_missing_mistral_key() {
    let root = scratch("mcp_key_mistral");
    make_session(&root);
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&root);
    init(&mut reader, &mut stdin);

    let resp = call_tool(&mut reader, &mut stdin, 2, "prior_period_summary");
    reap_mcp(&mut child, &cwd);
    let text = serde_json::to_string(&resp).unwrap();
    assert!(
        text.contains("MISTRAL_API_KEY"),
        "a mistral-only build must name the Mistral key, not Mercury's: {text}"
    );
    assert!(
        !text.contains("INCEPTION_API_KEY"),
        "the error must not label the provider that is not in this build: {text}"
    );
}

#[cfg(feature = "mercury")]
#[test]
fn vendor_build_direct_mcp_call_reports_the_missing_key() {
    let root = scratch("mcp_key");
    make_session(&root);
    let (mut child, mut reader, mut stdin, cwd) = spawn_mcp(&root);
    init(&mut reader, &mut stdin);

    let resp = call_tool(&mut reader, &mut stdin, 2, "prior_period_summary");
    reap_mcp(&mut child, &cwd);
    let text = serde_json::to_string(&resp).unwrap();
    assert!(
        text.contains(MERCURY_KEY),
        "with no key the tool must name the key: {text}"
    );
}
