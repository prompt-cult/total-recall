//! `chat_with_summary_llm` + CLI `chat-with-summary-llm` — THE one-call key
//! check. The key guard runs FIRST: the selected provider's key (`INCEPTION_API_KEY`
//! for the compiled-in default Mercury, `MISTRAL_API_KEY` for Mistral) missing or
//! EMPTY and a direct call is refused with the house error naming the three setup
//! places, and the request is never attempted (there is no network in the test
//! env; the guard's error must not depend on one). Written RED, before the
//! implementation existed. Without a key the lossy tools are hidden from
//! tools/list; the lossless inventory is unchanged. Direct calls still exercise
//! the guard, and vendor-free builds keep the shapes.

mod common;

use common::scratch::child_cwd;
use serde_json::{Map, Value, json};
use std::io::{BufRead, Write};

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

    fn tool(&mut self, name: &str) -> Value {
        self.tools_list()
            .as_array()
            .expect("tools array")
            .iter()
            .find(|t| t["name"].as_str() == Some(name))
            .unwrap_or_else(|| panic!("{name} is registered in tools/list"))
            .clone()
    }

    fn schema(&mut self, name: &str) -> Map<String, Value> {
        self.tool(name)["inputSchema"]["properties"]
            .as_object()
            .unwrap_or_else(|| panic!("{name} serves a properties object"))
            .clone()
    }
}

/// Spawn the MCP server in a working directory with no `.env` above it (the
/// child does not need the harness store: the guard fires before any adapter
/// work). When `keyed` is false the vendor keys are removed and the lossy tools
/// are hidden from discovery; when true a dummy key makes them discoverable
/// while direct-call tests override it with an empty or missing value.
fn spawn_mcp_with_key(keyed: bool) -> Mcp {
    let cwd = child_cwd("chat_summary_llm_mcp");
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_total-recall"));
    command
        .args(["--harness", "opencode", "mcp"])
        .current_dir(&cwd)
        .env_remove("INCEPTION_API_KEY")
        .env_remove("MISTRAL_API_KEY");
    if keyed {
        match total_recall::mercury::VENDORS.first() {
            Some(&"mercury") => command.env("INCEPTION_API_KEY", "test-key-not-used-for-network"),
            Some(&"mistral") => command.env("MISTRAL_API_KEY", "test-key-not-used-for-network"),
            _ => panic!("a keyed fixture needs a compiled vendor"),
        };
    }
    let mut child = command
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
                   "clientInfo": {"name": "chat-llm-test", "version": "0"}}
    }));
    let _ = mcp.read_until_id(0);
    mcp.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    mcp
}

fn spawn_mcp() -> Mcp {
    spawn_mcp_with_key(false)
}

fn reap(mcp: &mut Mcp) {
    mcp.child.kill().ok();
    mcp.child.wait().ok();
    let _ = std::fs::remove_dir_all(&mcp.cwd);
}

#[cfg(feature = "mercury")]
#[test]
fn missing_key_refuses_at_the_front_door_naming_the_setup_places() {
    let mut mcp = spawn_mcp();
    let started = std::time::Instant::now();
    let (is_error, text) = mcp.call("chat_with_summary_llm", json!({"message": "hello"}));
    reap(&mut mcp);
    assert!(is_error, "missing key must be a tool error");
    assert!(
        text.contains("INCEPTION_API_KEY"),
        "the error must name the key: {text}"
    );
    assert!(
        text.contains("environment") && text.contains(".env"),
        "the error must name the MCP environment block and the .env walk-up: {text}"
    );
    assert!(
        text.contains("export INCEPTION_API_KEY"),
        "the error must name the shell export: {text}"
    );
    assert!(
        text.contains("chat_with_summary_llm") && text.contains("chat-with-summary-llm"),
        "the error must name the verifying endpoint: {text}"
    );
    // The guard runs before anything network-shaped: a denial is instant.
    assert!(
        started.elapsed().as_secs() < 5,
        "the guard must fail before any request is attempted, took {:?}",
        started.elapsed()
    );
}

#[cfg(feature = "mercury")]
#[test]
fn empty_key_is_the_same_as_missing() {
    let cwd = child_cwd("chat_summary_llm_empty");
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_total-recall"))
        .args(["--harness", "opencode", "mcp"])
        .current_dir(&cwd)
        .env("INCEPTION_API_KEY", "   ")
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
        cwd: cwd.clone(),
        next: 1,
    };
    mcp.send(&json!({
        "jsonrpc": "2.0", "id": 0, "method": "initialize",
        "params": {"protocolVersion": "2024-11-05", "capabilities": {},
                   "clientInfo": {"name": "chat-llm-test", "version": "0"}}
    }));
    let _ = mcp.read_until_id(0);
    mcp.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let (is_error, text) = mcp.call("chat_with_summary_llm", json!({"message": "hello"}));
    reap(&mut mcp);
    assert!(is_error, "a whitespace-only key must be refused");
    assert!(
        text.contains("EMPTY"),
        "the error must say the key is present but EMPTY: {text}"
    );
}

#[cfg(feature = "mistral")]
#[test]
fn mistral_selection_without_a_key_names_the_mistral_key() {
    let mut mcp = spawn_mcp();
    let (is_error, text) = mcp.call(
        "chat_with_summary_llm",
        json!({"message": "hello", "provider": "mistral"}),
    );
    reap(&mut mcp);
    assert!(is_error, "a missing Mistral key must be a tool error");
    assert!(
        text.contains("MISTRAL_API_KEY"),
        "the error must name the selected provider's key: {text}"
    );
    assert!(
        text.contains("export MISTRAL_API_KEY"),
        "the error must name the shell export for the selected provider: {text}"
    );
}

#[test]
fn unknown_provider_is_refused_naming_the_known_providers() {
    let mut mcp = spawn_mcp();
    let started = std::time::Instant::now();
    let (is_error, text) = mcp.call(
        "chat_with_summary_llm",
        json!({"message": "hello", "provider": "bogus"}),
    );
    reap(&mut mcp);
    assert!(is_error, "an unknown provider must be a tool error");
    assert!(
        text.contains("unknown LLM provider") && text.contains("bogus"),
        "the error must name the failure and the bad value: {text}"
    );
    assert!(
        text.contains("mercury") && text.contains("mistral"),
        "the error must name the known providers: {text}"
    );
    assert!(
        started.elapsed().as_secs() < 5,
        "the provider check must fail before any request is attempted, took {:?}",
        started.elapsed()
    );
}

#[test]
fn tool_is_hidden_without_a_key_and_appears_with_one_when_compiled() {
    let mut unkeyed = spawn_mcp();
    let names = unkeyed.tools_list();
    reap(&mut unkeyed);
    let names: Vec<&str> = names
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(
        !names.contains(&"chat_with_summary_llm"),
        "the lossy chat tool must be hidden without a key: {names:?}"
    );
    for lossless in ["help", "skill", "line_histogram", "list_sessions"] {
        assert!(
            names.contains(&lossless),
            "lossless tool {lossless} must always be discoverable: {names:?}"
        );
    }

    if !total_recall::mercury::VENDORS.is_empty() {
        let mut keyed = spawn_mcp_with_key(true);
        let tool = keyed.tool("chat_with_summary_llm");
        reap(&mut keyed);
        assert_eq!(tool["name"], "chat_with_summary_llm");
    }
}

#[test]
fn tool_is_registered_describes_the_key_check_and_serves_the_provider_selector() {
    if total_recall::mercury::VENDORS.is_empty() {
        return;
    }
    let mut mcp = spawn_mcp_with_key(true);
    let tool = mcp.tool("chat_with_summary_llm");
    let schema = mcp.schema("chat_with_summary_llm");
    reap(&mut mcp);
    let description = tool["description"].as_str().unwrap_or_default();
    assert!(
        description.contains("key check") && description.contains("INCEPTION_API_KEY"),
        "the tool description must name the key check: {description}"
    );
    assert!(
        description.contains("MISTRAL_API_KEY"),
        "the tool description must name every provider key: {description}"
    );
    assert!(
        !description.contains("chat_with_mercury"),
        "the Mercury-only tool name is retired: {description}"
    );
    assert!(
        !description.contains("--provider"),
        "the description must not advertise the CLI flag the MCP server cannot read: {description}"
    );
    assert!(
        schema.contains_key("message") && schema.contains_key("max_tokens"),
        "the schema must serve message and max_tokens: {:?}",
        schema.keys().collect::<Vec<_>>()
    );
    assert!(
        schema.contains_key("provider"),
        "the schema must serve the provider selector: {:?}",
        schema.keys().collect::<Vec<_>>()
    );
}

#[allow(dead_code, unused_imports)]
mod cli {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/main.rs"));
}

/// The CLI subcommand parses:
/// `chat-with-summary-llm <message> [--max-tokens N] [--system …]`.
#[test]
fn cli_chat_with_summary_llm_subcommand_parses() {
    use clap::Parser;
    match cli::Cli::try_parse_from([
        "bin",
        "chat-with-summary-llm",
        "hello",
        "--max-tokens",
        "128",
        "--system",
        "s",
    ]) {
        Ok(parsed) => {
            assert_eq!(
                parsed.provider, None,
                "no provider means the compiled-in default"
            );
            match parsed.command {
                cli::Command::ChatWithSummaryLlm {
                    message,
                    max_tokens,
                    system,
                } => {
                    assert_eq!(message, "hello");
                    assert_eq!(max_tokens, Some(128));
                    assert_eq!(system.as_deref(), Some("s"));
                }
                other => panic!("expected ChatWithSummaryLlm, got {other:?}"),
            }
        }
        Err(e) => panic!("chat-with-summary-llm subcommand must parse: {e}"),
    }
}

/// The provider selector is the global `--provider` flag, before or after the
/// subcommand, and it reaches the chat command.
#[test]
fn cli_chat_with_summary_llm_takes_the_provider_selector() {
    use clap::Parser;
    let parsed = cli::Cli::try_parse_from([
        "bin",
        "chat-with-summary-llm",
        "hello",
        "--provider",
        "mistral",
    ])
    .expect("global --provider parses after the subcommand");
    assert_eq!(parsed.provider.as_deref(), Some("mistral"));
    assert!(matches!(
        parsed.command,
        cli::Command::ChatWithSummaryLlm { .. }
    ));

    let parsed = cli::Cli::try_parse_from([
        "bin",
        "--provider",
        "mistral",
        "chat-with-summary-llm",
        "hello",
    ])
    .expect("global --provider parses before the subcommand");
    assert_eq!(parsed.provider.as_deref(), Some("mistral"));
}

/// The retired names are gone: neither the CLI word nor the MCP tool name
/// parses/serves any more.
#[test]
fn the_mercury_only_names_are_retired() {
    use clap::Parser;
    let err = match cli::Cli::try_parse_from(["bin", "chat", "hello"]) {
        Ok(_) => panic!("the retired `chat` alias must not parse"),
        Err(e) => e,
    };
    assert!(
        matches!(
            err.kind(),
            clap::error::ErrorKind::InvalidSubcommand | clap::error::ErrorKind::UnknownArgument
        ),
        "`chat` must be an invalid subcommand, got: {err}"
    );
}
