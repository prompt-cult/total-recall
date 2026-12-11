use std::io::Write;
use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};
use tracing_subscriber::EnvFilter;

use total_recall::{
    LISTING_ROW_CAP, ListingRow, RolloutAdapter, RolloutMessage,
    harness::{make_adapter, resolve_harness, resolve_session},
    index,
    mercury::provider_for,
    recall::{
        CHURN_STEER_COUNT, GOALS_SYSTEM_PROMPT, STATE_SYSTEM_PROMPT, build_commits_section,
        build_compaction_footer, build_goals_prompt, build_plan_files_section,
        build_prior_period_output, build_recent_rollouts_table, build_state_prompt,
        build_todo_log_section, build_todo_log_unavailable, recent_steers,
    },
    todo_history::{diff_todo_states, opened_closed_counts},
};

#[derive(Parser)]
#[command(
    name = "total-recall",
    version = total_recall::VERSION,
    help_template = "{name} {version}\n\n{about-with-newline}\n{usage-heading} {usage}\n\n{all-args}{after-help}"
)]
#[command(about = "Total-recall MCP tool for log mining of session rollouts")]
#[command(
    long_about = "Total-recall MCP tool and CLI for log mining of session rollouts as a long-term memory store.

This tool is intended to be run as an MCP server in a harness (`total-recall mcp`): \
MCP is the preferred mode. The core session-mining actions are also available \
through the CLI; MCP publishes bare tool names and record-shaped tools return \
compact JSON arrays.

Run `total-recall skill` (CLI) or the `skill` MCP tool for the full usage guide."
)]
#[command(
    after_help = "Run `total-recall skill` (CLI) or the `skill` MCP tool for the full tool-surface and usage guide. The `mcp` subcommand is the preferred mode: run as an MCP server in a harness."
)]
pub struct Cli {
    /// Select the harness (`vibe`, `opencode`, `codex`, or `pi`;
    /// `mistral-vibe` aliases `vibe`). Required for store-backed CLI commands;
    /// MCP falls back to `HARNESS`.
    #[arg(long, global = true)]
    pub harness: Option<String>,

    /// Storage root for the selected harness. Overrides its environment
    /// override and built-in default.
    #[arg(long, global = true, value_name = "PATH")]
    pub root: Option<PathBuf>,

    /// Session ID (partial match). Defaults to most recent.
    #[arg(long, global = true)]
    pub session: Option<String>,

    /// Output as JSON where supported. CLI output is command-specific.
    #[arg(long, global = true)]
    pub json: bool,

    /// Output as Markdown where supported. CLI output is command-specific.
    #[arg(long, global = true)]
    pub markdown: bool,

    /// Process the entire rollout
    #[arg(long, global = true)]
    pub full: bool,

    /// Trace-level logging
    #[arg(long, global = true)]
    pub verbose: bool,

    /// LLM provider for the summary-LLM commands (`chat-with-summary-llm`,
    /// `summarise-from`, `prior-period-summary`): `mercury` or `mistral`.
    /// The default is the provider compiled into this build. Providers not
    /// compiled into this build fail with an explicit error.
    #[arg(long, global = true)]
    pub provider: Option<String>,

    /// Bound extract/user-messages/extract-by-type to at most N records.
    /// 0 = unbounded (default; stdout is a stream). Notice goes to stderr.
    #[arg(long, global = true, default_value_t = 0)]
    pub limit: usize,

    /// Start record index for extraction commands (omit = most recent `limit`).
    #[arg(long, global = true)]
    pub offset: Option<usize>,

    /// Byte cap on extraction/report output. 0 = unbounded (default).
    #[arg(long, global = true, default_value_t = 0)]
    pub max_bytes: usize,

    /// Per-record clamp for extraction commands, bytes. 0 = no clamp.
    #[arg(long, global = true, default_value_t = 0)]
    pub max_record_bytes: usize,

    /// Include injected (synthetic) user records in extract-by-type. Default false.
    #[arg(long, global = true, default_value_t = false)]
    pub include_injected: bool,

    /// On-disk profile cache for `profile`, on by default: serve from
    /// <shadow_root>/tr_<session-id>_meta.json when fresh (15 s staleness
    /// tolerance); recompute and rewrite otherwise. --no-cache forces a
    /// recompute without touching the cache.
    #[arg(long = "no-cache", global = true)]
    pub no_cache: bool,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// List session rollouts.
    ///
    /// `--hours N >= 1` applies a time window and the 200-row cap where the
    /// data lives, reporting the held-back count on stderr. `--hours 0` (the
    /// default) streams every matching rollout.
    List {
        /// Hours back (mtime window) for the scoped listing. 0 = unbounded
        /// (the default; stdout is a stream). N >= 1: at most the 200 most
        /// recent rows of the window.
        #[arg(long, default_value_t = 0)]
        hours: u64,
    },
    /// Profile a specific rollout (file size, counts, events)
    Profile,
    /// Extract what the user said verbatim
    UserMessages,
    /// Extract raw entries by type as `type,timestamp,json` records.
    ///
    /// Repeat `--type` with user, assistant, tool, thinking, todo, compaction,
    /// questions, model_change, or all. Useful for recovering large or damaged sessions.
    #[command(name = "extract-by-type")]
    ExtractByType {
        /// Entry type to include (repeatable): user|assistant|tool|thinking|todo|compaction|questions|model_change, or "all"
        #[arg(long = "type", value_name = "kind")]
        types: Vec<String>,
    },
    /// Inspect a rollout's summary cache.
    ///
    /// Shows cached blocks (id ranges, type counts, chars, token estimates)
    /// and the unsummarised tail. Read-only; never calls the LLM.
    #[command(name = "summary-cache")]
    SummaryCache,
    /// Summarise a rollout from an explicit 1-based message id.
    ///
    /// The id must be the first unsummarised id: one past the last cached
    /// block's `to_id`, or 1 with no blocks. Other values produce an error
    /// naming the expected id.
    #[command(name = "summarise-from")]
    SummariseFrom {
        /// 1-based message id to summarise from (summary-cache reports it
        /// as tail.from_id)
        #[arg(long)]
        from_id: u64,
    },
    /// Roll the summary cache back one block.
    ///
    /// Deletes the newest ledger row and its part file, then prints the new
    /// cache status.
    #[command(name = "cache-delete-latest")]
    CacheDeleteLatest,
    /// Build an orientation summary of the period since the last compaction.
    ///
    /// Includes state, user goals, the period's todo log, commits, recent
    /// rollouts, and plan files. The period covers the work after the last
    /// compaction boundary, or the whole session when none exists.
    #[command(name = "prior-period-summary")]
    PriorPeriodSummary,
    /// Chat once with the summary LLM as a one-call key check.
    ///
    /// Prints the reply, elapsed time, and token counts. A missing or empty
    /// key for the selected provider (the global `--provider` flag; default
    /// is the provider compiled into this build) fails before any request is
    /// attempted.
    #[command(name = "chat-with-summary-llm")]
    ChatWithSummaryLlm {
        /// The text to send to the summary LLM
        message: String,
        /// The completion budget for the reply, tokens (default 4000,
        /// ceiling 32000 — a reasoning model draws from the budget first)
        #[arg(long)]
        max_tokens: Option<u32>,
        /// Optional system prompt
        #[arg(long)]
        system: Option<String>,
    },
    /// Build/refresh per-session tantivy shadow indexes
    Index {
        /// Session ID (partial match, repeatable). Empty = all rollouts within --hours.
        #[arg(long, value_name = "id", conflicts_with = "session")]
        sessions: Vec<String>,
        /// Hours back when no sessions are given (default 0 = no bound)
        #[arg(long, default_value_t = 0)]
        hours: u64,
        /// Directory substring filter (empty-session-list mode)
        #[arg(long)]
        directory: Option<String>,
    },
    /// Full-text search across per-session tantivy shadow indexes
    #[command(name = "tantivy-ranked-search")]
    RankedSearch {
        /// Tantivy query syntax (required)
        #[arg(long, required = true)]
        query: String,
        /// Session ID (partial match, repeatable). Empty = all rollouts within --hours.
        #[arg(long, value_name = "id", conflicts_with = "session")]
        sessions: Vec<String>,
        /// Hours back when no sessions are given (default 48; 0 = no bound)
        #[arg(long, default_value_t = 48)]
        hours: u64,
        /// Directory substring filter (empty-session-list mode)
        #[arg(long)]
        directory: Option<String>,
    },
    /// Explicitly rebuild per-session tantivy shadow indexes. This (and
    /// `index`) is the only writer; `tantivy-ranked-search` is read-only and
    /// reports not-indexed/stale/corrupt instead of rebuilding.
    #[command(name = "rebuild-tantivy-index")]
    RebuildTantivyIndex {
        /// Session ID (partial match, repeatable). Empty = all rollouts within --hours.
        #[arg(long, value_name = "id", conflicts_with = "session")]
        sessions: Vec<String>,
        /// Hours back when no sessions are given (default 0 = no bound)
        #[arg(long, default_value_t = 0)]
        hours: u64,
        /// Directory substring filter (empty-session-list mode)
        #[arg(long)]
        directory: Option<String>,
    },
    /// Report what the participants said and did in a session.
    ///
    /// Returns a compact JSON record array covering the period, compaction
    /// points, summary-cache blocks, watermark, and the conversation/actions.
    /// On overflow, an EOF marker names a JSONL file with the remaining records.
    #[command(name = "he-said-she-said-they-did")]
    HeSaidSheSaidTheyDid,
    /// Parity placeholder: the CLI surface of the MCP `extract_messages`
    /// tool. NOT IMPLEMENTED — invoking this subcommand panics with `todo!()`.
    /// The CLI/MCP selector parity work (one shared selector set:
    /// `--directory`, `--sessions`, `--hours`, `--session` on every read
    /// command) is deferred until after the read-pipeline rewrite (GH #135).
    /// Do not document this subcommand as working.
    #[command(name = "extract-messages")]
    ExtractMessages {
        /// Parity placeholder selector (accepted, unused until the parity
        /// work lands).
        #[arg(long, value_name = "SUBSTR")]
        directory: Option<String>,
        /// Parity placeholder selector (accepted, unused until the parity
        /// work lands).
        #[arg(long, value_name = "id", conflicts_with = "session")]
        sessions: Vec<String>,
        /// Parity placeholder selector (accepted, unused until the parity
        /// work lands).
        #[arg(long, default_value_t = 0)]
        hours: u64,
    },
    /// Parity placeholder: the CLI surface of the MCP `line_histogram` tool.
    /// NOT IMPLEMENTED — invoking this subcommand panics with `todo!()`.
    /// Deferred with the parity work (GH #135). Do not document this
    /// subcommand as working.
    #[command(name = "line-histogram")]
    LineHistogram {
        /// File to profile (parity placeholder arg; unused until the parity
        /// work lands).
        file_path: String,
    },
    /// Print the bundled skill guide.
    ///
    /// The guide documents the tool surface and usage; the MCP `skill` tool
    /// serves the same content.
    Skill {
        /// Byte cap on the output. 0 = unbounded (default; stdout is a
        /// stream). Over the cap the text is cut at a line boundary and the
        /// overflow file (with its line histogram) is named on stdout.
        #[arg(long, default_value_t = 0)]
        max_bytes: usize,
    },
    /// Start as an MCP server on stdio
    Mcp,
}

/// Read messages respecting --full vs --from-compaction flags.
/// Default (neither flag): from compaction point.
/// --full: entire session.
/// A payload that cannot be read exits 2 with the path named on stderr: an
/// unreadable rollout must never print as an empty session.
fn read_messages(
    adapter: &dyn RolloutAdapter,
    session_id: &str,
    full: bool,
) -> Vec<RolloutMessage> {
    let result = if full {
        adapter.read_session_mmap(session_id)
    } else {
        adapter.read_session_from_compaction(session_id)
    };
    unwrap_read(result)
}

fn unwrap_read<T>(result: Result<T, String>) -> T {
    match result {
        Ok(m) => m,
        Err(e) => {
            eprintln!("error: {}", e);
            std::process::exit(2);
        }
    }
}

/// CLI-side bounding: unbounded by default. When `limit` or `max_bytes` is
/// given, apply the same window/fit/clamp primitives as the MCP envelope and
/// emit a truncation notice to stderr (stdout stays machine-parseable).
fn bound_cli_messages(
    mut messages: Vec<RolloutMessage>,
    limit: usize,
    offset: Option<usize>,
    max_bytes: usize,
    max_record_bytes: usize,
) -> Vec<RolloutMessage> {
    if limit == 0 && max_bytes == 0 && max_record_bytes == 0 {
        return messages;
    }
    let total = messages.len();
    let limit = if limit == 0 { total.max(1) } else { limit };
    let (start, end) = total_recall::bound::window(total, offset, limit);
    let mut windowed: Vec<RolloutMessage> = messages.drain(start..end).collect();
    let max_record_bytes = total_recall::bound::normalize_max_record_bytes(max_record_bytes);
    let mut clamped = 0usize;
    for m in windowed.iter_mut() {
        if total_recall::bound::clamp_message(m, max_record_bytes) {
            clamped += 1;
        }
    }
    if max_bytes > 0 {
        let sized: Vec<total_recall::bound::SizedRecord> = windowed
            .iter()
            .map(|m| {
                let json = serde_json::to_string(m).unwrap_or_default();
                let bytes = json.len();
                total_recall::bound::SizedRecord { json, bytes }
            })
            .collect();
        // Even one record must fit; otherwise stdout would break the cap.
        if sized
            .first()
            .is_some_and(|r| r.bytes.saturating_add(1) > max_bytes)
        {
            eprintln!(
                "error: even one record ({}) exceeds --max-bytes ({}); raise --max-bytes or set --max-record-bytes to enable the clamp",
                sized[0].bytes, max_bytes
            );
            std::process::exit(2);
        }
        let keep = total_recall::bound::fit_count(&sized, max_bytes);
        windowed.truncate(keep);
    }
    let returned = windowed.len();
    // An empty result window (paging past the end) cut nothing; never signal
    // truncation for it.
    if returned == 0 {
        return windowed;
    }
    if returned < total || clamped > 0 {
        eprintln!(
            "TRUNCATED: returned records {}..{} of {}{}{}. Use --offset/--limit/--max-bytes to page.",
            start,
            start + returned,
            total,
            if clamped > 0 {
                format!(", {} records clamped", clamped)
            } else {
                String::new()
            },
            if start + returned < total {
                format!(", next_offset={}", start + returned)
            } else {
                String::new()
            }
        );
    }
    windowed
}

/// String variant for user-messages.
fn bound_cli_strings(
    messages: Vec<String>,
    limit: usize,
    offset: Option<usize>,
    max_bytes: usize,
    max_record_bytes: usize,
) -> Vec<String> {
    let wrapped: Vec<RolloutMessage> = messages
        .into_iter()
        .map(|content| RolloutMessage {
            role: "user".to_string(),
            content,
            thinking: None,
            tool_calls_summary: Vec::new(),
            tool_call_details: Vec::new(),
            tool_call_input: None,
            tool_call_id: None,
            tool_call_name: None,
            tool_call_output: None,
            model: None,
            timestamp: None,
            injected: false,
        })
        .collect();
    bound_cli_messages(wrapped, limit, offset, max_bytes, max_record_bytes)
        .into_iter()
        .map(|m| m.content)
        .collect()
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    let level = if cli.verbose { "trace" } else { "warn" };
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::new(level))
        .with_writer(std::io::stderr)
        .init();

    if let Command::Mcp = cli.command {
        use rmcp::{ServiceExt, transport::stdio};

        let harness = match resolve_harness(cli.harness.as_deref()) {
            Ok(h) => h,
            Err(msg) => {
                println!("{}", msg);
                eprintln!("{}", msg);
                std::process::exit(2);
            }
        };
        let cli_help = {
            use clap::CommandFactory;
            Cli::command().render_help().to_string()
        };
        let server = total_recall::mcp::TotalRecallServer::with_harness(harness)
            .with_root(cli.root)
            .with_cli_help(cli_help);
        let service = server.serve(stdio()).await?;
        service.waiting().await?;
        return Ok(());
    }

    // `chat-with-summary-llm` is harness-free: it never touches the rollout
    // stores, so it sits beside `mcp` and ahead of the --harness requirement.
    if let Some((message, max_tokens, system)) = match &cli.command {
        Command::ChatWithSummaryLlm {
            message,
            max_tokens,
            system,
        } => Some((message.clone(), *max_tokens, system.clone())),
        _ => None,
    } {
        let max_tokens = match max_tokens {
            Some(n) if n > 32000 => {
                eprintln!("error: max_tokens {n} exceeds the 32000 ceiling");
                std::process::exit(2);
            }
            other => other.unwrap_or(4000),
        };
        if let Err(e) = total_recall::mercury::check_provider_key(cli.provider.as_deref()) {
            eprintln!("error: {e}");
            std::process::exit(2);
        }
        let provider = provider_for(cli.provider.as_deref()).unwrap_or_else(|e| {
            eprintln!("error: {e:#}");
            std::process::exit(2);
        });
        match provider
            .chat_once(system.as_deref().unwrap_or(""), &message, max_tokens)
            .await
        {
            Ok(outcome) => {
                println!("{}", outcome.text);
                println!(
                    "--- {}s elapsed, {} prompt + {} completion = {} tokens, finish_reason: {}",
                    format_args!("{:.2}", outcome.elapsed_s),
                    outcome.usage.as_ref().map(|u| u.prompt_tokens).unwrap_or(0),
                    outcome
                        .usage
                        .as_ref()
                        .map(|u| u.completion_tokens)
                        .unwrap_or(0),
                    outcome.usage.as_ref().map(|u| u.total_tokens).unwrap_or(0),
                    outcome.finish_reason.as_deref().unwrap_or("unknown"),
                );
            }
            Err(e) => {
                eprintln!("error: {e:#}");
                std::process::exit(2);
            }
        }
        return Ok(());
    }

    // `skill` is harness-free too: it prints the usage guide, never touches
    // the rollout stores.
    if let Command::Skill { max_bytes } = cli.command {
        let env = std::env::var("TOTAL_RECALL_SKILL_PATH").ok();
        let exe = std::env::current_exe().unwrap_or_default();
        let home = std::env::var("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        let path = total_recall::mcp::resolve_skill_path(env.as_deref(), &exe, &home)
            .unwrap_or_else(|p| {
                eprintln!(
                    "error: cannot find the skill at {}: install skills/total-recall/SKILL.md there or set TOTAL_RECALL_SKILL_PATH to the skill file's location",
                    p.display()
                );
                std::process::exit(2);
            });
        let md = match std::fs::read_to_string(&path) {
            Ok(md) => md,
            Err(_) => {
                eprintln!("error: cannot read the skill at {}", path.display());
                std::process::exit(2);
            }
        };
        if max_bytes == 0 {
            print!("{md}");
        } else {
            print!(
                "{}",
                total_recall::report_cap::cap_report("skill", "", md, max_bytes)
            );
        }
        return Ok(());
    }

    // The summary-LLM commands are opt-in twice: the vendor must be compiled
    // in and its key must be configured. Check both before resolving a
    // session, so the command fails with the env var (or the cargo feature)
    // rather than an unrelated "No sessions found" or a mid-flow API error.
    if matches!(
        cli.command,
        Command::SummariseFrom { .. }
            | Command::PriorPeriodSummary
            | Command::ChatWithSummaryLlm { .. }
    ) && let Err(e) = total_recall::mercury::check_provider_key(cli.provider.as_deref())
    {
        eprintln!("error: {e}");
        std::process::exit(2);
    }

    let harness_name = match cli.harness.as_deref() {
        Some(name) => name,
        None => {
            eprintln!(
                "error: --harness is required ({})",
                total_recall::harness::valid_harnesses()
            );
            std::process::exit(2);
        }
    };
    let adapter = make_adapter(harness_name, cli.root.as_deref()).unwrap_or_else(|e| {
        eprintln!("error: {}", e);
        std::process::exit(2);
    });
    let session_id = if matches!(
        cli.command,
        Command::Index { .. } | Command::RebuildTantivyIndex { .. } | Command::RankedSearch { .. }
    ) {
        String::new()
    } else {
        resolve_session(adapter.as_ref(), cli.session.as_deref().unwrap_or("")).unwrap_or_else(
            || {
                eprintln!("No sessions found");
                std::process::exit(1);
            },
        )
    };

    match cli.command {
        Command::List { hours } => {
            // The CLI doctrine: stdout is a stream, `0` means unbounded, and
            // the command typed is the scope asked for. `--hours N >= 1` is
            // the scoped listing: the window and the row cap are applied
            // where the data lives, and the held-back count goes to stderr
            // so stdout stays machine-parseable.
            let (mut sessions, window_count) = match hours {
                0 => (adapter.list_sessions(), None),
                n => {
                    let listing = adapter.list_sessions_scoped(n, None);
                    (listing.sessions, Some(listing.window_count))
                }
            };
            index::annotate_sessions(&mut sessions, adapter.as_ref());
            if let Some(window) = window_count
                && window > sessions.len()
            {
                eprintln!(
                    "TRUNCATED: {} sessions in the {}h window, {} printed (cap {}). Use --hours 0 for the unbounded stream.",
                    window,
                    hours,
                    sessions.len(),
                    LISTING_ROW_CAP
                );
            }
            if cli.markdown {
                println!("| Session | Title | Lines | User | Assistant | Tool | Compaction |");
                println!("|---------|-------|-------|------|-----------|------|------------|");
                for s in &sessions {
                    println!(
                        "| {} | {} | {} | {} | {} | {} | {} |",
                        s.session_id,
                        s.title,
                        s.line_count,
                        s.user_count,
                        s.assistant_count,
                        s.tool_count,
                        s.has_compaction
                    );
                }
            } else if cli.json {
                // The JSON rows are rendered ListingRows with the
                // summary_cache marker set by this render pass (reading each
                // session's ledger's last row — the adapters stay untouched).
                let root = adapter.shadow_index_root();
                let rows: Vec<ListingRow> = sessions
                    .iter()
                    .map(|s| {
                        let mut row = ListingRow::new(s);
                        row.summary_cache =
                            total_recall::summary_cache::through_marker(&root, &s.session_id);
                        row
                    })
                    .collect();
                let json = match window_count {
                    Some(window) => serde_json::to_string_pretty(&serde_json::json!({
                        "sessions": rows,
                        "window_count": window,
                    }))?,
                    None => serde_json::to_string_pretty(&rows)?,
                };
                println!("{json}");
            } else {
                for s in &sessions {
                    println!(
                        "{}  {}  lines={}  user={}  asst={}  tool={}  compaction={}",
                        s.session_id,
                        s.title,
                        s.line_count,
                        s.user_count,
                        s.assistant_count,
                        s.tool_count,
                        s.has_compaction
                    );
                }
            }
        }

        Command::Profile => {
            let mut profile = match adapter.profile_session_opts(&session_id, !cli.no_cache) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("error: {}", e);
                    std::process::exit(2);
                }
            };
            profile.has_tantivy_index = index::index_exists(adapter.as_ref(), &session_id);
            if cli.json {
                let json = serde_json::to_string_pretty(&profile)?;
                println!("{}", json);
            } else {
                println!("Session: {}", profile.session_id);
                println!("File size: {} bytes", profile.file_size);
                println!("Line count: {}", profile.line_count);
                if let Some(ts) = &profile.first_ts {
                    println!("First TS: {}", ts);
                }
                if let Some(ts) = &profile.last_ts {
                    println!("Last TS: {}", ts);
                }
                println!("\nRole counts:");
                for (role, count) in &profile.role_counts {
                    println!("  {}: {}", role, count);
                }
                println!("\nInteresting events:");
                for event in &profile.interesting_events {
                    println!(
                        "  line {} (gap {}): {:?} — {}",
                        event.line_number, event.gap_lines, event.event_type, event.summary
                    );
                }
            }
        }

        Command::UserMessages => {
            let messages = unwrap_read(adapter.extract_user_messages(&session_id));
            let messages = bound_cli_strings(
                messages,
                cli.limit,
                cli.offset,
                cli.max_bytes,
                cli.max_record_bytes,
            );
            if cli.json || !cli.markdown {
                let json = serde_json::to_string_pretty(&messages)?;
                println!("{}", json);
            } else {
                for (i, msg) in messages.iter().enumerate() {
                    println!("{}. {}", i + 1, msg);
                    println!();
                }
            }
        }

        Command::ExtractByType { types } => {
            const VALID: [&str; 8] = total_recall::rollout::EXTRACT_TYPES;
            let want_all = types.is_empty() || types.iter().any(|t| t == "all");
            if !want_all {
                for t in &types {
                    if !VALID.contains(&t.as_str()) {
                        eprintln!(
                            "error: unknown type '{}'; valid: {} or \"all\"",
                            t,
                            VALID.join("|")
                        );
                        std::process::exit(2);
                    }
                }
            }
            let mut entries =
                match adapter.read_session_entries(&session_id, cli.full, cli.include_injected) {
                    Ok(e) => e,
                    Err(e) => {
                        eprintln!("error: {}", e);
                        std::process::exit(2);
                    }
                };
            // The folded derived kinds (todo|compaction|questions) come from
            // the adapter's accessors, appended after the message-derived
            // entries.
            let kinds: Vec<&str> = if want_all {
                VALID
                    .iter()
                    .filter(|t| !["user", "assistant", "tool", "thinking"].contains(t))
                    .copied()
                    .collect()
            } else {
                types.iter().map(|t| t.as_str()).collect()
            };
            let derived = total_recall::rollout::derived_entries(
                adapter.as_ref(),
                &session_id,
                cli.full,
                &kinds,
            );
            for notice in &derived.notices {
                eprintln!("note: {notice}");
            }
            entries.extend(derived.entries);
            let filtered: Vec<&total_recall::rollout::RolloutEntry> = entries
                .iter()
                .filter(|e| want_all || types.contains(&e.entry_type))
                .collect();
            // Report the compaction window for a non-full extract (#87): the
            // slice is never silent.
            if !cli.full
                && let Ok(w) = adapter.compaction_window(&session_id)
                && w.begins_at_compaction
            {
                eprintln!(
                    "note: extract-by-type begins at the last compaction ({} pre-compaction message(s) elided); pass --full for the whole session",
                    w.elided_messages
                );
            }
            // CLI: unbounded unless --limit/--max-bytes given.
            let limit = if cli.limit == 0 {
                filtered.len().max(1)
            } else {
                cli.limit
            };
            let total = filtered.len();
            let (start, end) = total_recall::bound::window(total, cli.offset, limit);
            let max_record_bytes =
                total_recall::bound::normalize_max_record_bytes(cli.max_record_bytes);
            let mut sized: Vec<total_recall::bound::SizedRecord> = Vec::with_capacity(end - start);
            for e in &filtered[start..end] {
                let (record, _) = total_recall::bound::clamp_record(&e.record, max_record_bytes);
                let rec = serde_json::to_string(&record).unwrap_or_else(|_| "{}".to_string());
                let line = format!(
                    "{},{},{}",
                    e.entry_type,
                    total_recall::rollout::entry_timestamp(e.timestamp.as_deref()),
                    rec
                );
                let bytes = line.len();
                sized.push(total_recall::bound::SizedRecord { json: line, bytes });
            }
            // Even one record must fit; otherwise stdout would break the cap.
            if cli.max_bytes > 0
                && sized
                    .first()
                    .is_some_and(|r| r.bytes.saturating_add(1) > cli.max_bytes)
            {
                eprintln!(
                    "error: even one record ({}) exceeds --max-bytes ({}); raise --max-bytes or set --max-record-bytes to enable the clamp",
                    sized[0].bytes, cli.max_bytes
                );
                std::process::exit(2);
            }
            let kept = if cli.max_bytes > 0 {
                &sized[..total_recall::bound::fit_count(&sized, cli.max_bytes)]
            } else {
                &sized[..]
            };
            let returned = kept.len();
            // An empty result window (paging past the end) cut nothing; never
            // signal truncation for it.
            if returned > 0 && (start > 0 || start + returned < total) {
                eprintln!(
                    "TRUNCATED: returned records {}..{} of {}. Use --offset/--limit/--max-bytes to page.",
                    start,
                    start + returned,
                    total
                );
            }
            for r in kept {
                println!("{}", r.json);
            }
            let _ = std::io::stdout().flush();
        }

        Command::SummaryCache => {
            let session_id =
                total_recall::harness::canonical_session_id(adapter.as_ref(), &session_id);
            let messages = read_messages(adapter.as_ref(), &session_id, true);
            let status = total_recall::summary_cache::status(
                &adapter.shadow_index_root(),
                &session_id,
                &messages,
            );
            println!("{}", serde_json::to_string_pretty(&status)?);
        }

        Command::SummariseFrom { from_id } => {
            let session_id =
                total_recall::harness::canonical_session_id(adapter.as_ref(), &session_id);
            let text = total_recall::summary_cache::summarise_from_id(
                adapter.as_ref(),
                &session_id,
                from_id,
                cli.provider.as_deref(),
            )
            .await
            .map_err(|e| anyhow::anyhow!(e))?;
            print!("{text}");
            let _ = std::io::stdout().flush();
        }

        Command::CacheDeleteLatest => {
            let session_id =
                total_recall::harness::canonical_session_id(adapter.as_ref(), &session_id);
            let root = adapter.shadow_index_root();
            let blocks = total_recall::summary_cache::read_ledger(
                &total_recall::summary_cache::ledger_path(&root, &session_id),
            );
            if blocks.is_empty() {
                eprintln!(
                    "cache-delete-latest: no cached blocks to delete — nothing has been summarised for this session (summary-cache shows what is cached)"
                );
                std::process::exit(1);
            }
            if let Err(e) = total_recall::summary_cache::delete_latest(&root, &session_id) {
                eprintln!("error: cache-delete-latest: {e}");
                std::process::exit(2);
            }
            let messages = read_messages(adapter.as_ref(), &session_id, true);
            let status = total_recall::summary_cache::status(&root, &session_id, &messages);
            println!("{}", serde_json::to_string_pretty(&status)?);
        }

        Command::PriorPeriodSummary => {
            // The full session feeds the compaction footer; the slice since
            // the session's last compaction boundary — the context a
            // compaction consumed — feeds the state summary, the commits and
            // the todo log. The boundary is the adapter's own: on opencode
            // that is the typed compaction part, which prose quoting the
            // marker text cannot forge.
            let full_messages = unwrap_read(adapter.read_session_mmap(&session_id));
            if full_messages.is_empty() {
                eprintln!("No messages found in session {}", session_id);
                std::process::exit(1);
            }
            let markers = adapter.compaction_markers(&full_messages);
            let compaction_footer = build_compaction_footer(&full_messages, &markers);
            let has_compaction = !markers.is_empty();
            let messages = unwrap_read(adapter.read_session_from_compaction(&session_id));
            tracing::info!("Read {} period messages", messages.len());

            let user_messages = unwrap_read(adapter.extract_user_messages(&session_id));
            tracing::info!("Extracted {} user messages", user_messages.len());

            let state_prompt = build_state_prompt(&messages);
            let goals_prompt = build_goals_prompt(&user_messages);

            let provider = provider_for(cli.provider.as_deref())?;
            let t0 = std::time::Instant::now();
            let batch_results = provider
                .compact_batch_pairs(vec![
                    (STATE_SYSTEM_PROMPT.to_string(), state_prompt),
                    (GOALS_SYSTEM_PROMPT.to_string(), goals_prompt),
                ])
                .await?;
            let total_time = t0.elapsed();

            let [state_summary, goals_summary] = batch_results
                .try_into()
                .expect("compact_batch_pairs returns one result per call");

            let (todo_log, todo_opens, todo_closes) =
                match adapter.read_todo_writes(&session_id, false) {
                    Ok(writes) => {
                        let restatement = has_compaction;
                        let (opened, closed) = opened_closed_counts(&writes, restatement);
                        let events = diff_todo_states(&writes);
                        let steers = recent_steers(&user_messages, CHURN_STEER_COUNT);
                        let baseline = if restatement && !writes.is_empty() {
                            writes[0].todos.len()
                        } else {
                            0
                        };
                        (
                            build_todo_log_section(&events, opened, closed, baseline, &steers),
                            opened,
                            closed,
                        )
                    }
                    Err(e) => (build_todo_log_unavailable(adapter.name(), &e), 0, 0),
                };

            let hours_back: u64 = 24;
            let listing = adapter.list_sessions_scoped(hours_back, None);
            let rollouts_table =
                build_recent_rollouts_table(&listing, Some(&session_id), hours_back);
            let plan_files = build_plan_files_section();
            let commits = build_commits_section(&messages);
            let output = build_prior_period_output(
                &state_summary,
                &goals_summary,
                &rollouts_table,
                &plan_files,
                &todo_log,
                &commits,
                &compaction_footer,
            );

            eprintln!(
                "prior_period_summary: {} period messages, {} user msgs, {} todo opens, {} todo closes, {} recent sessions, {:.1}s",
                messages.len(),
                user_messages.len(),
                todo_opens,
                todo_closes,
                listing.window_count,
                total_time.as_secs_f64()
            );
            print!("{}", output);
            let _ = std::io::stdout().flush();
        }

        Command::Index {
            sessions,
            hours,
            directory,
        } => {
            if let Some(session) = cli.session.as_deref() {
                match index::index_session(adapter.as_ref(), session) {
                    Ok(stats) => {
                        println!("indexed {} docs={}", stats.session_id, stats.doc_count)
                    }
                    Err(e) => {
                        eprintln!("error: {}", e);
                        std::process::exit(1);
                    }
                }
            } else {
                let (selected, unmatched) = index::select_sessions(
                    adapter.as_ref(),
                    &sessions,
                    hours,
                    directory.as_deref(),
                );
                if !unmatched.is_empty() {
                    eprintln!("error: unmatched session ids: {}", unmatched.join(", "));
                    std::process::exit(1);
                }
                for summary in &selected {
                    match index::index_session(adapter.as_ref(), &summary.session_id) {
                        Ok(stats) => {
                            println!("indexed {} docs={}", stats.session_id, stats.doc_count)
                        }
                        Err(e) => {
                            eprintln!("error: {}", e);
                            std::process::exit(1);
                        }
                    }
                }
            }
        }

        Command::RebuildTantivyIndex {
            sessions,
            hours,
            directory,
        } => {
            if let Some(session) = cli.session.as_deref() {
                match index::index_session(adapter.as_ref(), session) {
                    Ok(stats) => {
                        println!("rebuilt {} docs={}", stats.session_id, stats.doc_count)
                    }
                    Err(e) => {
                        eprintln!("error: {}", e);
                        std::process::exit(1);
                    }
                }
            } else {
                let (selected, unmatched) = index::select_sessions(
                    adapter.as_ref(),
                    &sessions,
                    hours,
                    directory.as_deref(),
                );
                if !unmatched.is_empty() {
                    eprintln!("error: unmatched session ids: {}", unmatched.join(", "));
                    std::process::exit(1);
                }
                for summary in &selected {
                    match index::index_session(adapter.as_ref(), &summary.session_id) {
                        Ok(stats) => {
                            println!("rebuilt {} docs={}", stats.session_id, stats.doc_count)
                        }
                        Err(e) => {
                            eprintln!("error: {}", e);
                            std::process::exit(1);
                        }
                    }
                }
            }
        }

        Command::RankedSearch {
            query,
            sessions,
            hours,
            directory,
        } => {
            let sessions = if let Some(session) = cli.session.as_deref() {
                vec![session.to_string()]
            } else {
                sessions
            };
            match index::search(
                adapter.as_ref(),
                &sessions,
                &query,
                hours,
                directory.as_deref(),
            ) {
                Ok(outcome) => {
                    let mut out = format!("# tantivy-ranked-search — query: {}\n", outcome.query);
                    let mut header = format!(
                        "{} sessions searched, {} with hits, {} not indexed (run rebuild-tantivy-index first)",
                        outcome.sessions_searched,
                        outcome.sessions_with_hits,
                        outcome.not_indexed.len()
                    );
                    if !outcome.stale.is_empty() {
                        header += &format!(
                            ", {} stale (run rebuild-tantivy-index): {}",
                            outcome.stale.len(),
                            outcome.stale.join(", ")
                        );
                    }
                    if !outcome.unmatched.is_empty() {
                        header += &format!(
                            ", {} unmatched session ids: {}",
                            outcome.unmatched.len(),
                            outcome.unmatched.join(", ")
                        );
                    }
                    for line in &outcome.corrupt {
                        header += &format!("\ncorrupt index: {line}");
                    }
                    out += &header;
                    out.push('\n');
                    for hit in &outcome.hits {
                        let role = if hit.in_thinking {
                            format!("{} (thinking)", hit.role.to_uppercase())
                        } else {
                            hit.role.to_uppercase()
                        };
                        out += &format!(
                            "{} | {:.4} | {} | {} | {}\n",
                            hit.session_id, hit.score, hit.timestamp, role, hit.fragment
                        );
                    }
                    print!("{out}");
                    let _ = std::io::stdout().flush();
                }
                Err(e) => {
                    eprintln!("error: {}", e);
                    std::process::exit(1);
                }
            }
        }

        Command::Mcp => {}
        Command::ChatWithSummaryLlm { .. } => {}
        // Parity placeholders (GH #135): the CLI surfaces of the MCP
        // `extract_messages` and `line_histogram` tools are deliberately
        // unimplemented `todo!()` stubs until the selector parity work
        // lands after the read-pipeline rewrite.
        Command::ExtractMessages { .. } | Command::LineHistogram { .. } => {
            todo!(
                "parity placeholder (GH #135): not implemented until after the read-pipeline rewrite"
            )
        }
        Command::HeSaidSheSaidTheyDid => {
            let session_id =
                total_recall::harness::canonical_session_id(adapter.as_ref(), &session_id);
            let messages = unwrap_read(adapter.read_session_mmap(&session_id));
            let markers = adapter.compaction_markers(&messages);
            let status = total_recall::summary_cache::status(
                &adapter.shadow_index_root(),
                &session_id,
                &messages,
            );
            // 0 = the tool's default cap; the CLI stream is capped the same
            // way the MCP envelope is.
            let max_bytes = if cli.max_bytes == 0 {
                total_recall::report_cap::DEFAULT_MAX_BYTES
            } else {
                cli.max_bytes
            };
            let report = total_recall::mcp::he_said_she_said_they_did_report(
                &session_id,
                adapter.name(),
                &messages,
                &markers,
                &status,
                max_bytes,
            );
            println!("{report}");
        }

        Command::Skill { .. } => {}
    }

    Ok(())
}
