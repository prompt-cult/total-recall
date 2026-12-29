use std::io::Write;
use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};
use tracing_subscriber::EnvFilter;

use total_recall::{
    LISTING_ROW_CAP, ListingRow, RolloutAdapter, RolloutMessage,
    harness::{make_adapter, resolve_harness, resolve_session},
    llm::provider_for,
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

## Defaults Law
Every rule here is a DEFAULT. The user may override any rule, but an override
is scoped to the ticket it was given on — when that ticket ends, the defaults
reset. Additional or follow-on work does NOT inherit an override. When the
user's words suggest an override was meant to cover a batch of work and it is
ambiguous, ASK (Q&A) before acting; otherwise revert to the defaults.

Run `total-recall skill` (CLI) or the `skill` MCP tool for the full usage guide."
)]
#[command(
    after_help = "Run `total-recall skill` (CLI) or the `skill` MCP tool for the full tool-surface and usage guide. The `mcp` subcommand is the preferred mode: run as an MCP server in a harness.\n\nDefaults Law\nEvery rule here is a DEFAULT. The user may override any rule, but an override is scoped to the ticket it was given on — when that ticket ends, the defaults reset. Additional or follow-on work does NOT inherit an override. When the user's words suggest an override was meant to cover a batch of work and it is ambiguous, ASK (Q&A) before acting; otherwise revert to the defaults."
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

    /// Process the entire rollout
    #[arg(long, global = true)]
    pub full: bool,

    /// Trace-level logging
    #[arg(long, global = true)]
    pub verbose: bool,

    /// LLM provider for the summary-LLM commands (`chat`,
    /// `summarise-from`, `prior-period-summary`): `groq`, `mistral` or
    /// `ollama`. The default is the provider selected from the environment:
    /// whichever vendor key (GROQ_API_KEY, MISTRAL_API_KEY or
    /// OLLAMA_API_KEY) is configured.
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
    /// is the provider selected from the environment) fails before any request is
    /// attempted.
    #[command(name = "chat")]
    Chat {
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
    /// Full-text search across sessions in the indexed store (unindexed
    /// sessions fail: see fast-check)
    #[command(name = "search")]
    Search {
        /// Search query: whitespace/punctuation-separated tokens, matched
        /// case-insensitively against message content and thinking (required)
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
    /// Time-bounded exact-literal scan over a harness's session store (fast
    /// pre-filter: finds hits without indexing and without extraction).
    ///
    /// Same scan the MCP `fast_check` tool serves. Returns a header line
    /// (literal, window, cutoff, harness), one hit bullet per match, and a
    /// trailer with the hit count. Over `--max-bytes` the text is cut at a
    /// line boundary and the `--- [EOF-TRUNCATED] ---` marker naming the
    /// overflow file follows — the WHOLE report as a mode-600 plain-text
    /// `.txt` under `$TMPDIR/total-recall/`, with `next_offset`.
    #[command(name = "fast-check")]
    FastCheck {
        /// The exact literal to find (case-sensitive, no regex).
        #[arg(long, required = true)]
        literal: String,
        /// Hours back on the record clock. 0 = unbounded. Default 48.
        #[arg(long, default_value_t = 48)]
        hours: u64,
    },
    /// Novate or adopt a ticket between sessions (the shared ticket store).
    ///
    /// Moves ticket --id to a new owner session id and records the novation
    /// as a comment naming the before owner + ticket and the after owner +
    /// ticket. Owner-gated like every ticket mutation: --from-session must
    /// name the ticket's current owner — a mismatch is refused and names the
    /// true owner. The ticket body and history are untouched.
    #[command(name = "transfer-ticket")]
    TransferTicket {
        /// Ticket number in the shared ticket store.
        #[arg(long)]
        id: i64,
        /// The ticket's current owning session id (the owner gate).
        #[arg(long)]
        from_session: String,
        /// The target owner session id the ticket is novated to.
        #[arg(long)]
        to_session: String,
    },
    /// Report what the participants said and did in a session.
    ///
    /// Prints the text report covering the period, compaction points,
    /// summary-cache blocks, watermark, and the conversation/actions: a
    /// header line plus the HE SAID / SHE SAID / THEY DID bullet sections.
    /// On overflow the text is cut at a line boundary and the
    /// `--- [EOF-TRUNCATED] ---` marker naming the overflow file follows —
    /// the WHOLE report as a mode-600 plain-text `.txt` under
    /// `$TMPDIR/total-recall/`, with `next_offset`.
    #[command(name = "he-said-she-said-they-did")]
    HeSaidSheSaidTheyDid,
    /// Extract messages from the selected session as delimited text.
    #[command(name = "extract-messages")]
    ExtractMessages,
    /// Show a file's line-size histogram or extract selected lines.
    #[command(name = "line-histogram")]
    LineHistogram {
        /// File to profile or extract lines from.
        file_path: String,
        /// histogram (default) or extract.
        #[arg(long)]
        mode: Option<String>,
        /// Extract this 1-based line (requires --mode extract).
        #[arg(long)]
        line: Option<i64>,
        /// Extract this inclusive 1-based range start (requires --mode extract).
        #[arg(long)]
        start: Option<i64>,
        /// Extract this inclusive 1-based range end (requires --mode extract).
        #[arg(long)]
        end: Option<i64>,
    },
    /// Print the bundled skill guide.
    ///
    /// The guide documents the tool surface and usage; the MCP `skill` tool
    /// serves the same content.
    Skill {
        /// Byte cap on the output. 0 = unbounded (default; stdout is a
        /// stream). Over the cap the text is cut at a line boundary and the
        /// `--- [EOF-TRUNCATED] ---` marker naming the overflow file follows
        /// on stdout — the WHOLE guide as a mode-600 plain-text `.txt` under
        /// `$TMPDIR/total-recall/`. The line histogram is a separate
        /// `line-histogram` call, never part of the marker.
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
/// Print a command's text output; `--max-bytes` caps it fail-closed through
/// the text path (overflow file + file:// pointer + next_offset marker).
fn print_capped(tool: &str, scope: &str, text: String, max_bytes: usize) {
    let output = if max_bytes > 0 {
        match total_recall::report_cap::cap_text(tool, scope, text, max_bytes) {
            Ok(output) => output,
            Err(e) => {
                eprintln!("error: {e}");
                std::process::exit(2);
            }
        }
    } else {
        text
    };
    print!("{output}");
    if !output.ends_with('\n') {
        println!();
    }
    let _ = std::io::stdout().flush();
}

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

    // `chat` is harness-free: it never touches the rollout
    // stores, so it sits beside `mcp` and ahead of the --harness requirement.
    if let Some((message, max_tokens, system)) = match &cli.command {
        Command::Chat {
            message,
            max_tokens,
            system,
        } => Some((message.clone(), *max_tokens, system.clone())),
        _ => None,
    } {
        // #138: the CLI bound matches the MCP bound exactly (1..=32000) —
        // 0 must not reach the provider.
        let max_tokens = match max_tokens {
            Some(0) => {
                eprintln!("error: max_tokens 0 is out of range — pass 1 to 32000");
                std::process::exit(2);
            }
            Some(n) if n > 32000 => {
                eprintln!("error: max_tokens {n} exceeds the 32000 ceiling");
                std::process::exit(2);
            }
            other => other.unwrap_or(4000),
        };
        if let Err(e) = total_recall::llm::check_provider_key(cli.provider.as_deref()) {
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
                match total_recall::report_cap::cap_text("skill", "", md, max_bytes) {
                    Ok(t) => t,
                    Err(e) => {
                        eprintln!("error: {e}");
                        std::process::exit(2);
                    }
                }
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
        Command::SummariseFrom { .. } | Command::PriorPeriodSummary | Command::Chat { .. }
    ) && let Err(e) = total_recall::llm::check_provider_key(cli.provider.as_deref())
    {
        eprintln!("error: {e}");
        std::process::exit(2);
    }

    // `line-histogram` reads an arbitrary file and is independent of harness
    // storage, like the MCP tool with the same name.
    if let Command::LineHistogram {
        ref file_path,
        ref mode,
        line,
        start,
        end,
    } = cli.command
    {
        let output =
            total_recall::mcp::line_histogram_output(file_path, mode.as_deref(), line, start, end)
                .unwrap_or_else(|e| {
                    eprintln!("error: {e}");
                    std::process::exit(2);
                });
        print_capped("line_histogram", file_path, output, cli.max_bytes);
        return Ok(());
    }

    // `fast-check` is the time-bounded exact-literal scan: its own dual-needle
    // match — SQL over the opencode store, a raw-line scan over the vibe,
    // codex and pi file stores — one redacted line per hit, straight to the
    // capped print path. It takes no session. The harness is required and is
    // dispatched through the shared `fast_check::run_harness` path (the MCP
    // `fast_check` tool serves the same scan).
    if let Command::FastCheck { ref literal, hours } = cli.command {
        // `--harness` is required and dispatched by the shared run_harness;
        // a missing one is refused before any store is read.
        if cli.harness.is_none() {
            eprintln!(
                "error: --harness is required ({})",
                total_recall::harness::valid_harnesses()
            );
            std::process::exit(2);
        }
        let report = total_recall::fast_check::run_harness(
            cli.harness.as_deref().unwrap_or_default(),
            literal,
            hours,
            cli.root.as_deref(),
        )
        .unwrap_or_else(|e| {
            eprintln!("error: {e}");
            std::process::exit(2);
        });
        // 0 = the 16 KiB house flood-control default (the he-said precedent),
        // never the unbounded doctrine. The overflow scope is the window
        // shape — never the query text (the scope is rendered into the
        // overflow FILENAME).
        let max_bytes = if cli.max_bytes == 0 {
            total_recall::report_cap::DEFAULT_MAX_BYTES
        } else {
            cli.max_bytes
        };
        print_capped(
            "fast-check",
            &total_recall::fast_check::overflow_scope(hours),
            report.text,
            max_bytes,
        );
        if report.hit_count == 0 {
            std::process::exit(1);
        }
        return Ok(());
    }

    // `transfer-ticket` is harness-free: it moves a ticket to a new owner
    // session id in the shared ticket store (the sqlite DB behind the ticket
    // tools) and records the novation as one comment — never a rollout store.
    if let Command::TransferTicket {
        id,
        ref from_session,
        ref to_session,
    } = cli.command
    {
        match total_recall::ticket_store::transfer_ticket(
            &total_recall::ticket_store::ticket_db_path(),
            id,
            from_session,
            to_session,
        ) {
            Ok(novation) => {
                println!("{}", novation.summary());
            }
            Err(e) => {
                eprintln!("error: {e}");
                std::process::exit(2);
            }
        }
        return Ok(());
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
    let session_id = if matches!(cli.command, Command::Search { .. }) {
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
            let (sessions, window_count) = match hours {
                0 => (adapter.list_sessions(), None),
                n => {
                    let listing = adapter.list_sessions_scoped(n, None);
                    (listing.sessions, Some(listing.window_count))
                }
            };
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
            // Law 5: the CLI's listing is the same markdown bullet list the
            // MCP tool returns. stdout is a stream; --max-bytes caps it
            // fail-closed through the text path.
            let rows: Vec<ListingRow> = sessions.iter().map(ListingRow::new).collect();
            let text = total_recall::output::render_listing(
                window_count.unwrap_or(rows.len()),
                hours,
                hours == 0,
                None,
                &rows,
                0,
                usize::MAX,
            );
            print_capped("list", "list", text, cli.max_bytes);
        }

        Command::Profile => {
            // Routed through the read pipeline end-to-end (laws 1-3, 6-7):
            // live session map, clock-checked per-harness columnar
            // read-through, then the fresh profile off the store — the
            // on-disk profile cache is gone.
            let profile = unwrap_read(total_recall::mcp::profile_session_via_pipeline(
                adapter.as_ref(),
                &session_id,
            ));
            let text = total_recall::output::render_profile(adapter.name(), &profile);
            print_capped("profile", &profile.session_id.clone(), text, cli.max_bytes);
        }

        Command::UserMessages => {
            // Read through the columnar pipeline (laws 1-3, 6-7) before the
            // store read; the delimited text view keeps each user message's
            // real stream index for its sid:// clip pointer.
            let pipeline = total_recall::read_pipeline::ReadPipeline::new(adapter.as_ref());
            let through = unwrap_read(pipeline.read_through(&session_id));
            let record_keys: Vec<String> = through
                .records
                .iter()
                .map(|r| r.record_key.clone())
                .collect();
            let session_id = through.session_id;
            let all = unwrap_read(adapter.read_session_mmap(&session_id));
            let mut user: Vec<(usize, RolloutMessage)> = Vec::new();
            for (i, m) in all.iter().enumerate() {
                if m.role == "user" && !m.injected && !m.content.is_empty() {
                    user.push((i, m.clone()));
                }
            }
            let total = user.len();
            let limit = if cli.limit == 0 {
                total.max(1)
            } else {
                cli.limit
            };
            let (start, end) = total_recall::bound::window(total, cli.offset, limit);
            let messages: Vec<RolloutMessage> =
                user[start..end].iter().map(|(_, m)| m.clone()).collect();
            let keys: Vec<String> = user[start..end]
                .iter()
                .map(|(i, _)| {
                    record_keys
                        .get(*i)
                        .cloned()
                        .unwrap_or_else(|| i.to_string())
                })
                .collect();
            let max_record_bytes =
                total_recall::bound::normalize_max_record_bytes(cli.max_record_bytes);
            let text = total_recall::output::render_messages(
                "user-messages",
                &session_id,
                adapter.name(),
                true,
                total,
                &messages,
                &keys,
                0,
                0,
                messages.len(),
                max_record_bytes,
            );
            print_capped("user-messages", &session_id, text, cli.max_bytes);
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
            // Read through the columnar pipeline (laws 1-3, 6-7) before the
            // store read.
            let pipeline = total_recall::read_pipeline::ReadPipeline::new(adapter.as_ref());
            let session_id = unwrap_read(pipeline.read_through(&session_id)).session_id;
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
            // CLI: the same delimited text view as the MCP tool. Unbounded
            // unless --limit/--max-bytes given; clips carry sid:// pointers.
            let limit = if cli.limit == 0 {
                filtered.len().max(1)
            } else {
                cli.limit
            };
            let total = filtered.len();
            let (start, end) = total_recall::bound::window(total, cli.offset, limit);
            let max_record_bytes =
                total_recall::bound::normalize_max_record_bytes(cli.max_record_bytes);
            let pipeline2 = total_recall::read_pipeline::ReadPipeline::new(adapter.as_ref());
            let record_keys: Vec<String> = pipeline2
                .read_through(&session_id)
                .map(|t| t.records.iter().map(|r| r.record_key.clone()).collect())
                .unwrap_or_default();
            let selected: Vec<String> = if want_all {
                VALID.iter().map(|s| s.to_string()).collect()
            } else {
                types.clone()
            };
            let window = if cli.full {
                total_recall::rollout::CompactionWindow {
                    begins_at_compaction: false,
                    elided_messages: 0,
                }
            } else {
                adapter.compaction_window(&session_id).unwrap_or(
                    total_recall::rollout::CompactionWindow {
                        begins_at_compaction: false,
                        elided_messages: 0,
                    },
                )
            };
            let text = total_recall::output::render_entries(
                &session_id,
                adapter.name(),
                cli.full,
                &selected,
                &derived.notices,
                &window,
                &filtered,
                &record_keys,
                start,
                end,
                max_record_bytes,
            );
            print_capped("extract-by-type", &session_id, text, cli.max_bytes);
        }

        Command::SummaryCache => {
            // Routed through the read pipeline (laws 1-3, 6-7): live session
            // map, clock-checked per-harness columnar read-through, then the
            // store read; the ledger is law-2-checked against the source clock.
            let pipeline = total_recall::read_pipeline::ReadPipeline::new(adapter.as_ref());
            let through = unwrap_read(pipeline.read_through(&session_id));
            let session_id = through.session_id;
            let messages = read_messages(adapter.as_ref(), &session_id, true);
            let status = total_recall::summary_cache::status(
                &adapter.cache_root(),
                &session_id,
                &messages,
                through.source_max,
            );
            let text = total_recall::output::render_cache_status("summary-cache", &status);
            print_capped("summary-cache", &session_id, text, cli.max_bytes);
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
            // Routed through the read pipeline (laws 1-3, 6-7); the ledger is
            // law-2-checked against the source clock before anything is
            // deleted — a stale ledger reads as absent.
            let pipeline = total_recall::read_pipeline::ReadPipeline::new(adapter.as_ref());
            let through = unwrap_read(pipeline.read_through(&session_id));
            let session_id = through.session_id;
            let root = adapter.cache_root();
            let blocks = total_recall::summary_cache::read_valid_ledger(
                &root,
                &session_id,
                through.source_max,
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
            let status = total_recall::summary_cache::status(
                &root,
                &session_id,
                &messages,
                through.source_max,
            );
            let text = total_recall::output::render_cache_status("cache-delete-latest", &status);
            print_capped("cache-delete-latest", &session_id, text, cli.max_bytes);
        }

        Command::PriorPeriodSummary => {
            // Routed through the read pipeline (laws 1-3, 6-7): live session
            // map, clock-checked per-harness columnar read-through, then the
            // store reads below.
            let pipeline = total_recall::read_pipeline::ReadPipeline::new(adapter.as_ref());
            let through = unwrap_read(pipeline.read_through(&session_id));
            let session_id = through.session_id;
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

        Command::Search {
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
            // Over the indexed store: live session selection, then each
            // selected session gated on its per-harness columnar
            // intermediate (the law-2 clock check — no auto-indexing on the
            // search pass) before the store scan. A session out of the
            // indexed store fails with `unindexed session … - see fast-check
            // (or index it)` instead of empty results (GH #170).
            match total_recall::search::search(
                adapter.as_ref(),
                &sessions,
                &query,
                hours,
                directory.as_deref(),
            ) {
                Ok(outcome) => {
                    let mut out = format!("# search — query: {}\n", outcome.query);
                    let mut header = format!(
                        "{} selected, {} searched, {} with hits",
                        outcome.sessions_selected,
                        outcome.sessions_searched,
                        outcome.sessions_with_hits
                    );
                    if !outcome.unmatched.is_empty() {
                        header += &format!(
                            ", {} unmatched session ids: {}",
                            outcome.unmatched.len(),
                            outcome.unmatched.join(", ")
                        );
                    }
                    if !outcome.unreadable.is_empty() {
                        header += &format!(
                            ", {} unreadable: {}",
                            outcome.unreadable.len(),
                            outcome.unreadable.join(", ")
                        );
                    }
                    if !outcome.unindexed.is_empty() {
                        header += &format!(
                            ", {} unindexed: {} - see fast-check",
                            outcome.unindexed.len(),
                            outcome.unindexed.join(", ")
                        );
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
        Command::Chat { .. } => {}
        Command::FastCheck { .. } => {}
        Command::ExtractMessages => {
            let limit = if cli.limit == 0 {
                usize::MAX
            } else {
                cli.limit
            };
            let (session_id, text) = unwrap_read(total_recall::mcp::extract_messages_via_pipeline(
                adapter.as_ref(),
                adapter.name(),
                &session_id,
                cli.full,
                cli.offset,
                limit,
                total_recall::bound::normalize_max_record_bytes(cli.max_record_bytes),
            ));
            print_capped("extract_messages", &session_id, text, cli.max_bytes);
        }
        Command::LineHistogram { .. } => unreachable!("handled before harness setup"),
        Command::TransferTicket { .. } => unreachable!("handled before harness setup"),
        Command::HeSaidSheSaidTheyDid => {
            // 0 = the tool's default cap; the CLI stream is capped the same
            // way the MCP envelope is.
            let max_bytes = if cli.max_bytes == 0 {
                total_recall::report_cap::DEFAULT_MAX_BYTES
            } else {
                cli.max_bytes
            };
            // Routed through the read pipeline end-to-end (laws 1-3, 6-7):
            // live session map, clock-checked per-harness columnar
            // read-through, then the report off the store.
            let report = unwrap_read(total_recall::mcp::he_said_she_said_they_did_via_pipeline(
                adapter.as_ref(),
                &session_id,
                max_bytes,
            ));
            println!("{report}");
        }

        Command::Skill { .. } => {}
    }

    Ok(())
}
