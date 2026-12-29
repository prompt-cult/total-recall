//! The CLI↔MCP parity audit (RED-first): every CLI subcommand maps to its
//! MCP tool and every MCP tool maps back to its CLI command, with the
//! intentional asymmetries NAMED here and in the docs rather than silently
//! dropped. Proven against the real MCP stdio server's `tools/list` and the
//! CLI's generated help page.

mod common;

use common::scratch::child_cwd;
use serde_json::{Value, json};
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

    fn tools_list(&mut self) -> Vec<String> {
        let id = self.next;
        self.next += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": "tools/list"}));
        let tools = self.read_until_id(id)["result"]["tools"].clone();
        tools
            .as_array()
            .expect("tools array")
            .iter()
            .filter_map(|t| t["name"].as_str().map(String::from))
            .collect()
    }
}

fn spawn() -> Mcp {
    let cwd = child_cwd("mcp_parity_audit");
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_total-recall"))
        .args(["--harness", "opencode", "mcp"])
        .current_dir(&cwd)
        .env_remove("GROQ_API_KEY")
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
    mcp.send(&json!({
        "jsonrpc": "2.0", "id": 0, "method": "initialize",
        "params": {"protocolVersion": "2024-11-05", "capabilities": {},
                   "clientInfo": {"name": "parity-audit", "version": "0"}}
    }));
    let _ = mcp.read_until_id(0);
    mcp.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    mcp
}

fn reap(mcp: &mut Mcp) {
    mcp.child.kill().ok();
    mcp.child.wait().ok();
    let _ = std::fs::remove_dir_all(&mcp.cwd);
}

fn cli_help() -> String {
    let cwd = child_cwd("mcp_parity_help");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_total-recall"))
        .arg("--help")
        .current_dir(&cwd)
        .env_remove("GROQ_API_KEY")
        .env_remove("MISTRAL_API_KEY")
        .output()
        .expect("run --help");
    let _ = std::fs::remove_dir_all(&cwd);
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).expect("UTF-8 help")
}

/// The CLI command name → MCP tool name map. Every CLI subcommand and every
/// MCP tool is covered here or in the named asymmetry tables below.
const CLI_TO_MCP: &[(&str, &str)] = &[
    ("list", "list_sessions"),
    ("profile", "profile_session"),
    ("user-messages", "extract_user_messages"),
    ("extract-by-type", "extract_by_type"),
    ("summary-cache", "summary_cache"),
    ("summarise-from", "summarise_from"),
    ("cache-delete-latest", "cache_delete_latest"),
    ("prior-period-summary", "prior_period_summary"),
    ("chat", "chat"),
    ("search", "search"),
    ("fast-check", "fast_check"),
    ("transfer-ticket", "transfer_ticket"),
    ("he-said-she-said-they-did", "he_said_she_said_they_did"),
    ("extract-messages", "extract_messages"),
    ("line-histogram", "line_histogram"),
    ("skill", "skill"),
    ("help", "help"),
];

/// The intentional asymmetries, named. Everything not in these sets must map
/// both ways; a new one-sided surface fails this test until it is either
/// closed or named here (and in docs/src/tools.md + tools-CN.md + SKILL.md).
const CLI_ONLY: &[(&str, &str)] = &[(
    "mcp",
    "server bootstrap: run as an MCP server on stdio; there is no `mcp` tool because the server is the tool surface",
)];
const MCP_ONLY: &[(&str, &str)] = &[(
    "harness",
    "reports the bound harness as `harness: <name>`; the CLI has no `harness` command — the binding is the `--harness` flag / HARNESS env",
)];

/// The lossless MCP inventory a vendor-free build always exposes. The three
/// lossy LLM tools are key-gated and hidden without a key, so they are
/// asserted separately.
const LOSSLESS_MCP_TOOLS: &[&str] = &[
    "harness",
    "help",
    "skill",
    "list_sessions",
    "profile_session",
    "extract_messages",
    "extract_user_messages",
    "extract_by_type",
    "search",
    "summary_cache",
    "cache_delete_latest",
    "he_said_she_said_they_did",
    "line_histogram",
    "fast_check",
    "transfer_ticket",
];

/// Parse the CLI `Commands:` block into its subcommand names (the leading
/// token of each `  name …` line under `Commands:`, stopping at `Options:`).
fn cli_subcommands(help: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_commands = false;
    for line in help.lines() {
        let t = line.trim();
        if t == "Commands:" {
            in_commands = true;
            continue;
        }
        if in_commands && (t == "Options:" || t.is_empty()) {
            break;
        }
        if in_commands
            && line.starts_with("  ")
            && let Some(name) = t.split_whitespace().next()
        {
            out.push(name.to_string());
        }
    }
    out
}

#[test]
fn every_mcp_tool_has_a_cli_command_except_the_named_asymmetry() {
    let mut mcp = spawn();
    let tools = mcp.tools_list();
    reap(&mut mcp);
    let mcp_named: Vec<&str> = MCP_ONLY.iter().map(|(n, _)| *n).collect();
    let mapped: Vec<&str> = CLI_TO_MCP.iter().map(|(_, m)| *m).collect();
    for tool in &tools {
        if mcp_named.contains(&tool.as_str()) {
            continue;
        }
        assert!(
            mapped.contains(&tool.as_str()),
            "MCP tool `{tool}` must map to a CLI command in CLI_TO_MCP or be named in MCP_ONLY: {tools:?}"
        );
    }
    for (name, why) in MCP_ONLY {
        assert!(
            why.len() > 10,
            "the asymmetry `{name}` is named with a reason"
        );
    }
}

#[test]
fn every_cli_subcommand_has_an_mcp_tool_except_the_named_asymmetry() {
    let mut mcp = spawn();
    reap(&mut mcp);
    let help = cli_help();
    let cmds = cli_subcommands(&help);
    assert!(
        cmds.contains(&"fast-check".to_string()),
        "the CLI help lists fast-check: {cmds:?}"
    );
    let cli_named: Vec<&str> = CLI_ONLY.iter().map(|(n, _)| *n).collect();
    for cmd in &cmds {
        if cli_named.contains(&cmd.as_str()) {
            continue;
        }
        let mapped: Vec<&str> = CLI_TO_MCP.iter().map(|(c, _)| *c).collect();
        assert!(
            mapped.contains(&cmd.as_str()),
            "CLI command `{cmd}` must map to an MCP tool in CLI_TO_MCP or be named in CLI_ONLY: {cmds:?}"
        );
    }
    for (name, why) in CLI_ONLY {
        assert!(
            why.len() > 10,
            "the asymmetry `{name}` is named with a reason"
        );
    }
}

#[test]
fn the_cli_to_mcp_map_covers_both_surfaces_exactly() {
    let mut mcp = spawn();
    let tools = mcp.tools_list();
    reap(&mut mcp);
    let help = cli_help();
    let cmds = cli_subcommands(&help);
    // The three lossy LLM tools are key-gated and hidden without a key, so
    // only the lossless ones are asserted to be registered here.
    let key_gated = ["summarise_from", "prior_period_summary", "chat"];
    // Every mapped MCP tool is registered (lossless) or key-gated (lossy).
    for (_, tool) in CLI_TO_MCP {
        assert!(
            tools.contains(&tool.to_string()) || key_gated.contains(tool),
            "CLI_TO_MCP names the tool `{tool}` as registered or key-gated: {tools:?}"
        );
    }
    // Every mapped CLI command appears in the help.
    for (cmd, _) in CLI_TO_MCP {
        assert!(
            cmds.contains(&cmd.to_string()),
            "CLI_TO_MCP names the real CLI command `{cmd}`: {cmds:?}"
        );
    }
    // fast_check maps both ways.
    assert!(
        CLI_TO_MCP.contains(&("fast-check", "fast_check")),
        "fast-check ↔ fast_check is in the map"
    );
    assert!(tools.contains(&"fast_check".to_string()), "{tools:?}");
}

#[test]
fn the_lossless_inventory_is_complete_in_a_vendor_free_build() {
    let mut mcp = spawn();
    let tools = mcp.tools_list();
    reap(&mut mcp);
    for tool in LOSSLESS_MCP_TOOLS {
        assert!(
            tools.contains(&tool.to_string()),
            "the lossless tool `{tool}` is registered in a vendor-free build: {tools:?}"
        );
    }
    for hidden in ["summarise_from", "prior_period_summary", "chat"] {
        assert!(
            !tools.contains(&hidden.to_string()),
            "{hidden} must be hidden without a summary provider key: {tools:?}"
        );
    }
}
