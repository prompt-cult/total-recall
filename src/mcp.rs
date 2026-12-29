use std::path::PathBuf;

use rmcp::{
    ErrorData as McpError, RoleServer, ServerHandler,
    handler::server::{tool::ToolCallContext, wrapper::Parameters},
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ServerCapabilities,
        ServerInfo,
    },
    schemars,
    service::RequestContext,
    tool, tool_handler, tool_router,
};

use crate::{
    RolloutAdapter,
    harness::{canonical_session_id, make_adapter},
    llm::provider_for,
    recall::{
        CHURN_STEER_COUNT, GOALS_SYSTEM_PROMPT, MAX_GOALS_BYTES, MAX_STATE_BYTES,
        STATE_SYSTEM_PROMPT, build_commits_section, build_compaction_footer,
        build_goals_prompt_bounded, build_plan_files_section, build_recent_rollouts_table,
        build_state_prompt_bounded, build_todo_log_section, build_todo_log_unavailable,
        prior_period_sections, recent_steers,
    },
};

// --- Tool parameter structs ---
//
// Every struct here denies unknown fields and states its numeric bounds in the
// schema, because the handler enforces both: a typo (`hour_back`,
// `directorys`) is a silently unscoped call, and a bound the schema does not
// state is a bound the caller has to discover by being rejected. The numerics
// are signed so a negative arrives as a value the shared validator answers in
// the house form instead of dying mid-parse as a serde type error.

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListSessionsParams {
    #[schemars(
        description = "Only include sessions updated within this many hours. A window in hours, 1 or more; omitted or 0 = the default window (Default: 240 = 10 days).",
        range(min = 1)
    )]
    #[serde(default)]
    pub hours_back: Option<i64>,
    #[schemars(
        description = "The whole store, explicitly: every session of every project. Default false; with hours_back set it is rejected — pass one, not both."
    )]
    #[serde(default)]
    pub all: bool,
    #[schemars(description = "Only include sessions whose directory contains this substring.")]
    pub directory: Option<String>,
    #[schemars(
        description = "Flood-control cap on the returned listing, bytes: 1 or more, up to the 8 MiB ceiling. Default: 16384. The listing renders as many of the most recent rows of the window as this budget holds and states how many rows it held back.",
        range(min = 1, max = "crate::bound::MAX_BYTES_CEILING")
    )]
    #[serde(default = "default_max_bytes")]
    pub max_bytes: i64,
    #[schemars(
        description = "Paging: 0-based row offset into the listed rows. Omitted or 0 = the first page. Pass the header's next_offset to continue.",
        range(min = 0)
    )]
    #[serde(default)]
    pub offset: Option<i64>,
    #[schemars(
        description = "Paging: max rows to return, 1..=1000; 0 or omitted = all listed rows (the window is already capped at the source).",
        range(min = 1, max = 1000)
    )]
    #[serde(default)]
    pub limit: Option<i64>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileParams {
    #[schemars(description = "Session ID (partial match). Empty = most recent.")]
    #[serde(default)]
    pub session_id: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExtractParams {
    #[schemars(description = "Session ID (partial match). Empty = most recent.")]
    #[serde(default)]
    pub session_id: String,
    #[schemars(
        description = "If true, read entire session. If false, read from last compaction point."
    )]
    #[serde(default)]
    pub full: bool,
    #[schemars(
        description = "Max records to return. 0 = default 100, 1 to 1000. Larger values rejected; page with offset/limit.",
        range(min = 0, max = "crate::bound::MAX_RECORD_LIMIT")
    )]
    #[serde(default)]
    pub limit: i64,
    #[schemars(
        description = "0-based start index into the chronological list. Omit = most recent `limit`; set 0 and advance offset by the number of returned data records (or the EOF marker's records_returned).",
        range(min = 0)
    )]
    #[serde(default)]
    pub offset: Option<i64>,
    #[schemars(
        description = "Hard byte cap on the returned payload. 0 = default, clamped to the 8 MiB ceiling.",
        range(min = 0, max = "crate::bound::MAX_BYTES_CEILING")
    )]
    #[serde(default)]
    pub max_bytes: i64,
    #[schemars(
        description = "Per-record clamp for content/thinking, bytes. 0 = no per-record clamp; otherwise 1..=8388608.",
        range(min = 0, max = "crate::bound::MAX_BYTES_CEILING")
    )]
    #[serde(default)]
    pub max_record_bytes: i64,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UserMessagesParams {
    #[schemars(description = "Session ID (partial match). Empty = most recent.")]
    #[serde(default)]
    pub session_id: String,
    #[schemars(
        description = "Max records to return. 0 = default 100, 1 to 1000.",
        range(min = 0, max = "crate::bound::MAX_RECORD_LIMIT")
    )]
    #[serde(default)]
    pub limit: i64,
    #[schemars(
        description = "0-based start index. Omit = most recent `limit`; advance offset by the number of returned data records (or the EOF marker's records_returned).",
        range(min = 0)
    )]
    #[serde(default)]
    pub offset: Option<i64>,
    #[schemars(
        description = "Hard byte cap on the returned payload. 0 = default 8 MiB ceiling.",
        range(min = 0, max = "crate::bound::MAX_BYTES_CEILING")
    )]
    #[serde(default)]
    pub max_bytes: i64,
    #[schemars(
        description = "Per-record clamp, bytes. 0 = no per-record clamp; otherwise 1..=8388608.",
        range(min = 0, max = "crate::bound::MAX_BYTES_CEILING")
    )]
    #[serde(default)]
    pub max_record_bytes: i64,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExtractByTypeParams {
    #[schemars(description = "Session ID (partial match). Empty = most recent.")]
    #[serde(default)]
    pub session_id: String,
    #[schemars(
        description = "If true, read entire session. If false, read from last compaction point."
    )]
    #[serde(default)]
    pub full: bool,
    #[schemars(
        description = "Entry types to include: any of user|assistant|tool|thinking|todo|compaction|questions|model_change, or \"all\". Empty = all."
    )]
    #[serde(default)]
    pub types: Vec<String>,
    #[schemars(
        description = "Include injected (synthetic) user records. Default false: they are skipped as in user-message extraction."
    )]
    #[serde(default)]
    pub include_injected: bool,
    #[schemars(
        description = "Max records to return. 0 = default 100, 1 to 1000.",
        range(min = 0, max = "crate::bound::MAX_RECORD_LIMIT")
    )]
    #[serde(default)]
    pub limit: i64,
    #[schemars(
        description = "0-based start index. Omit = most recent `limit`; advance offset by the number of returned data records (or the EOF marker's records_returned).",
        range(min = 0)
    )]
    #[serde(default)]
    pub offset: Option<i64>,
    #[schemars(
        description = "Hard byte cap on the returned payload. 0 = default 8 MiB ceiling.",
        range(min = 0, max = "crate::bound::MAX_BYTES_CEILING")
    )]
    #[serde(default)]
    pub max_bytes: i64,
    #[schemars(
        description = "Per-record clamp, bytes. 0 = no per-record clamp; otherwise 1..=8388608.",
        range(min = 0, max = "crate::bound::MAX_BYTES_CEILING")
    )]
    #[serde(default)]
    pub max_record_bytes: i64,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SummaryCacheParams {
    #[schemars(description = "Session ID (partial match). Empty = most recent.")]
    #[serde(default)]
    pub session_id: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SummariseFromParams {
    #[schemars(description = "Session ID (partial match). Empty = most recent.")]
    #[serde(default)]
    pub session_id: String,
    #[schemars(
        description = "1-based message id to summarise from. Must be the first unsummarised id — one past the last cached block's to_id, or 1 with no blocks; summary_cache reports it as tail.from_id.",
        range(min = 1)
    )]
    pub from_id: i64,
    #[schemars(
        description = "Optional LLM provider name: `groq`, `mistral` or `ollama`. Omit for the provider selected from the environment (whichever vendor key is configured)."
    )]
    #[serde(default)]
    pub provider: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChatParams {
    #[schemars(description = "The text to send to the summary LLM.")]
    pub message: String,
    #[schemars(
        description = "The completion budget for the reply, tokens (a reasoning model draws from it first). Default 4000; ceiling 32000.",
        range(min = 1, max = 32000)
    )]
    #[serde(default)]
    pub max_tokens: Option<i64>,
    #[schemars(description = "Optional system prompt.")]
    #[serde(default)]
    pub system: String,
    #[schemars(
        description = "Optional summary-LLM provider name: `groq`, `mistral` or `ollama`. Omit for the provider selected from the environment."
    )]
    #[serde(default)]
    pub provider: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CacheDeleteLatestParams {
    #[schemars(description = "Session ID (partial match). Empty = most recent.")]
    #[serde(default)]
    pub session_id: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PriorPeriodSummaryParams {
    #[schemars(description = "Session ID (partial match). Empty = most recent.")]
    #[serde(default)]
    pub session_id: String,
    #[schemars(
        description = "Hours back to include in the recent rollouts table. A window in hours, 1 or more; omitted or 0 = the default window (Default: 24).",
        range(min = 1)
    )]
    #[serde(default = "default_hours")]
    pub hours_back: i64,
    #[schemars(
        description = "Optional LLM provider name: `groq`, `mistral` or `ollama`. Omit for the provider selected from the environment (whichever vendor key is configured)."
    )]
    #[serde(default)]
    pub provider: String,
    #[schemars(
        description = "Flood-control cap on the returned text, bytes: 1 or more, up to the 8 MiB ceiling. Default: 16384. Over the cap the text is cut at a line boundary and followed by the `--- [EOF-TRUNCATED] ---` marker (tool, returned_bytes, total_bytes, total_lines, full_report: file://<path>, next_offset, note); the WHOLE text is the mode-600 plain-text `.txt` overflow file under `$TMPDIR/total-recall/`, pruned after 24 hours. Continue with line_histogram mode=extract start=next_offset; the line histogram is a separate line_histogram call, never part of the marker.",
        range(min = 1, max = "crate::bound::MAX_BYTES_CEILING")
    )]
    #[serde(default = "default_max_bytes")]
    pub max_bytes: i64,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkillParams {
    #[schemars(
        description = "Flood-control cap on the returned skill text, bytes: 1 or more, up to the 8 MiB ceiling. Default: 16384.",
        range(min = 1, max = "crate::bound::MAX_BYTES_CEILING")
    )]
    #[serde(default = "default_max_bytes")]
    pub max_bytes: i64,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TransferTicketParams {
    #[schemars(
        description = "Ticket number in the shared ticket store.",
        range(min = 1)
    )]
    pub id: i64,
    #[schemars(
        description = "The ticket's CURRENT owning session id (the owner gate): a mismatch is refused and names the true owner."
    )]
    pub from_session: String,
    #[schemars(description = "The target owner session id the ticket is novated to.")]
    pub to_session: String,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HeSaidSheSaidTheyDidParams {
    #[schemars(description = "Session ID (partial match). Empty = most recent.")]
    #[serde(default)]
    pub session_id: String,
    #[schemars(
        description = "Flood-control cap on the returned text, bytes: 1 or more, up to the 8 MiB ceiling. Default: 16384. Over the cap the text is cut at a line boundary and followed by the `--- [EOF-TRUNCATED] ---` marker (tool, returned_bytes, total_bytes, total_lines, full_report: file://<path>, next_offset, note); the WHOLE text is the mode-600 plain-text `.txt` overflow file under `$TMPDIR/total-recall/`, pruned after 24 hours. Continue with line_histogram mode=extract start=next_offset; the line histogram is a separate line_histogram call, never part of the marker.",
        range(min = 1, max = "crate::bound::MAX_BYTES_CEILING")
    )]
    #[serde(default = "default_max_bytes")]
    pub max_bytes: i64,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FastCheckParams {
    #[schemars(
        description = "The exact literal to find (case-sensitive, no regex). Required. An empty literal matches every record and is refused before any store is read."
    )]
    pub literal: String,
    #[schemars(
        description = "Hours back on the record clock. 0 or omitted = unbounded (the whole store); 1 or more bounds the scan to the last N hours. Unlike the window tools this is the scan's own window, so 0 is unbounded here."
    )]
    #[serde(default)]
    pub hours: i64,
    #[schemars(
        description = "Flood-control cap on the returned text, bytes: 1 or more, up to the 8 MiB ceiling. Default: 16384. Over the cap the text is cut at a line boundary and followed by the `--- [EOF-TRUNCATED] ---` marker (tool, returned_bytes, total_bytes, total_lines, full_report: file://<path>, next_offset, note); the WHOLE text is the mode-600 plain-text `.txt` overflow file under `$TMPDIR/total-recall/`, pruned after 24 hours. Continue with line_histogram mode=extract start=next_offset; the line histogram is a separate line_histogram call, never part of the marker.",
        range(min = 1, max = "crate::bound::MAX_BYTES_CEILING")
    )]
    #[serde(default = "default_max_bytes")]
    pub max_bytes: i64,
}

fn default_hours() -> i64 {
    24
}

/// The natural search call covers the last two days, not the whole store;
/// whole-store search is `all: true`, explicit.
fn default_search_hours() -> u64 {
    48
}

fn default_list_hours() -> u64 {
    240
}

fn default_max_bytes() -> i64 {
    crate::report_cap::DEFAULT_MAX_BYTES as i64
}

/// Resolve the path to the release's `skills/total-recall/SKILL.md`.
///
/// Pure: takes the env override (already read by the caller), the exe path and
/// the home directory. Resolution order:
///   1. env override (`TOTAL_RECALL_SKILL_PATH`) — the escape hatch;
///   2. the canonical skills location — `<home>/.config/opencode/skills/`
///      `total-recall/SKILL.md` — the directory OpenCode itself loads skills
///      from, so `skill` serves the same file the plugin surface serves;
///   3. a walk-up from the executable (dev builds: `target/{debug,release}`
///      find the repo's skills tree).
///
/// Returns `Ok(path)` when a candidate exists on disk; `Err(path)` names the
/// canonical location when nothing is found, so the caller can render the
/// house-form error.
pub fn resolve_skill_path(
    env: Option<&str>,
    exe: &std::path::Path,
    home: &std::path::Path,
) -> Result<std::path::PathBuf, std::path::PathBuf> {
    if let Some(v) = env
        && !v.is_empty()
    {
        return Ok(std::path::PathBuf::from(v));
    }
    let canonical = home
        .join(".config")
        .join("opencode")
        .join("skills")
        .join("total-recall")
        .join("SKILL.md");
    if canonical.is_file() {
        return Ok(canonical);
    }
    let mut cur = exe.parent();
    for _ in 0..4 {
        if let Some(p) = cur {
            let candidate = p.join("skills").join("total-recall").join("SKILL.md");
            if candidate.is_file() {
                return Ok(candidate);
            }
            cur = p.parent();
        } else {
            break;
        }
    }
    Err(canonical)
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchParams {
    #[schemars(
        description = "Search query: whitespace/punctuation-separated tokens, matched case-insensitively against message content and thinking. Required."
    )]
    pub query: String,
    #[schemars(
        description = "Session ID (partial match). Empty = the window (hours_back / directory / all)."
    )]
    #[serde(default)]
    pub session_id: String,
    #[schemars(
        description = "Hours back when session_id is empty. A window in hours, 1 or more; omitted or 0 = the default window (Default: 48).",
        range(min = 1)
    )]
    #[serde(default)]
    pub hours_back: Option<i64>,
    #[schemars(
        description = "The whole store, explicitly: every session of every project. Default false; with hours_back set it is rejected — pass one, not both."
    )]
    #[serde(default)]
    pub all: bool,
    #[schemars(description = "Optional directory substring filter (empty-session-id mode).")]
    pub directory: Option<String>,
    #[schemars(
        description = "Flood-control cap on the returned text, bytes: 1 or more, up to the 8 MiB ceiling. Default: 16384. Over the cap the text is cut at a line boundary and followed by the `--- [EOF-TRUNCATED] ---` marker (tool, returned_bytes, total_bytes, total_lines, full_report: file://<path>, next_offset, note); the WHOLE text is the mode-600 plain-text `.txt` overflow file under `$TMPDIR/total-recall/`, pruned after 24 hours. Continue with line_histogram mode=extract start=next_offset; the line histogram is a separate line_histogram call, never part of the marker.",
        range(min = 1, max = "crate::bound::MAX_BYTES_CEILING")
    )]
    #[serde(default = "default_max_bytes")]
    pub max_bytes: i64,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LineHistogramParams {
    #[schemars(description = "Path of the file to profile. Required.")]
    pub file_path: String,
    #[schemars(
        description = "histogram (default) or extract: line-size distribution, or the line at `line` / the inclusive range `start`..=`end`. The line selectors need mode: extract; extract needs one of them."
    )]
    pub mode: Option<String>,
    #[schemars(
        description = "extract mode: single 1-based line number.",
        range(min = 1)
    )]
    pub line: Option<i64>,
    #[schemars(
        description = "extract mode: inclusive 1-based range start (with end).",
        range(min = 1)
    )]
    pub start: Option<i64>,
    #[schemars(
        description = "extract mode: inclusive 1-based range end (with start).",
        range(min = 1)
    )]
    pub end: Option<i64>,
}

// --- MCP Server ---

#[derive(Clone)]
pub struct TotalRecallServer {
    harness: String,
    root: Option<PathBuf>,
    /// The CLI's rendered clap help page, injected by `main` (the binary is
    /// also the MCP server, so it can hand the page over at startup). The
    /// `help` tool serves it; a server built without the injection serves
    /// the fallback below.
    cli_help: String,
}

/// The `help` fallback for a server constructed without
/// [`TotalRecallServer::with_cli_help`]: the same orientation, without the
/// generated page.
const CLI_HELP_FALLBACK: &str = "\
Total-recall: log mining of agent session rollouts as a long-term memory store.

Run as an MCP server in a harness (the `mcp` subcommand). MCP publishes \
harness, skill, help, list_sessions, profile_session, extract_messages, \
extract_user_messages, extract_by_type, search, fast_check, \
he_said_she_said_they_did, summary_cache, \
summarise_from, cache_delete_latest, prior_period_summary, line_histogram, \
transfer_ticket, and chat.

Run the `skill` tool (or `total-recall skill` on the CLI) for the full usage guide.
";

impl TotalRecallServer {
    pub fn with_harness(harness: String) -> Self {
        Self {
            harness,
            root: None,
            cli_help: format!("total-recall {}\n\n{}", crate::VERSION, CLI_HELP_FALLBACK),
        }
    }

    pub fn with_root(mut self, root: Option<PathBuf>) -> Self {
        self.root = root;
        self
    }

    pub fn with_cli_help(mut self, cli_help: String) -> Self {
        self.cli_help = cli_help;
        self
    }

    pub fn harness(&self) -> &str {
        &self.harness
    }

    fn adapter(&self) -> Result<Box<dyn RolloutAdapter>, McpError> {
        make_adapter(&self.harness, self.root.as_deref())
            .map_err(|e| McpError::internal_error(e, None))
    }
}

/// The scope contract, enforced at the tool layer: validate `hours_back` in
/// the house form, then return the hours to hand the adapter — `0` means
/// unbounded at that mechanism layer and is reachable only through
/// `all: true` — or the rejection text.
///
/// `hours_back` is normalised after validation: `0` means "omitted" and takes
/// the tool's default window, because a client that serialises an unset
/// window as zero is asking the cheap question, not for the whole store. The
/// contradiction check runs on the normalised value, so `all: true` alongside
/// a filled-in `0` is the whole store the caller explicitly asked for, while
/// `all: true` with a real window is still rejected. The adapter's
/// `0` = unbounded stays the mechanism layer's own — the MCP layer never
/// passes `0` except through `all: true`.
fn window_hours(
    tool: &str,
    hours_back: Option<i64>,
    all: bool,
    default_hours: u64,
) -> Result<u64, String> {
    let hours_back = match hours_back {
        Some(hours) => Some(number(tool, "hours_back", hours, 0, i64::MAX, HOURS_CHEAP)?),
        None => None,
    };
    let hours_back = hours_back.filter(|h| *h >= 1);
    if all && hours_back.is_some() {
        return Err(
            "all: true is the whole store; hours_back is a window — pass one, not both".to_string(),
        );
    }
    Ok(if all {
        0
    } else {
        hours_back.map(|h| h as u64).unwrap_or(default_hours)
    })
}

/// The house form for a numeric input, one helper for every numeric parameter
/// of every tool: a value outside `[min, max]` is rejected by name, with the
/// cheap form spelled out, before any work starts. `cheap` is the caller's way
/// forward; `min`/`max` are the same bounds the schema states, so what a
/// client can send and what a handler accepts cannot drift. The value arrives
/// signed, so a negative is an answer rather than a serde type error.
fn number(
    tool: &str,
    field: &str,
    value: i64,
    min: i64,
    max: i64,
    cheap: &str,
) -> Result<i64, String> {
    if value < min || value > max {
        return Err(format!("{tool}: `{field}` is out of range — {cheap}"));
    }
    Ok(value)
}

/// `0` is "omitted" for the window, so the schema states `minimum: 1` and the
/// handler normalises instead of detonating: the caller gets the default
/// window it would have got by omitting the field.
const HOURS_CHEAP: &str = "pass hours_back >= 1, or omit it — 0 means the tool's default window, never the whole store (all: true is the whole store)";
const LIMIT_CHEAP: &str =
    "pass limit from 1 to 1000, or omit it for the default 100, and page with offset/limit";
const OFFSET_CHEAP: &str = "pass offset >= 0, or omit it for the most recent page";
const REPORT_MAX_BYTES_CHEAP: &str =
    "pass max_bytes from 1 to 8388608, or omit it for the default 16384";
const ENVELOPE_MAX_BYTES_CHEAP: &str =
    "pass max_bytes from 0 to 8388608, or omit it for the default 8 MiB ceiling";
const MAX_RECORD_BYTES_CHEAP: &str =
    "pass max_record_bytes from 1 to 8388608, or omit it (0 = no per-record clamp)";
const LINE_CHEAP: &str = "pass line >= 1 (1-based), or mode: extract with start and end";
const START_CHEAP: &str = "pass start >= 1 (1-based) with end, or mode: extract with line";
const END_CHEAP: &str = "pass end >= 1 (1-based) with start";
const FROM_ID_CHEAP: &str = "pass from_id >= 1 (1-based message id) — the first unsummarised id, which summary_cache reports as tail.from_id";
const ID_CHEAP: &str = "pass id >= 1 (the ticket number in the shared ticket store)";

/// The bounded-extraction bounds of `extract_messages`,
/// `extract_user_messages` and `extract_by_type`, validated in the house form
/// and then normalised: `0` takes each bound's default, an over-ceiling value
/// is rejected rather than silently clamped down to a cap the caller never
/// asked for. Every numeric input is checked BEFORE the session is resolved, so
/// a bad bound is answered as a bound and never as "no sessions found".
fn envelope_bounds(
    tool: &str,
    limit: i64,
    offset: Option<i64>,
    max_bytes: i64,
    max_record_bytes: i64,
) -> Result<(usize, Option<usize>, usize, usize), String> {
    let limit = number(
        tool,
        "limit",
        limit,
        0,
        crate::bound::MAX_RECORD_LIMIT as i64,
        LIMIT_CHEAP,
    )
    .and_then(|l| crate::bound::normalize_limit(l as usize))?;
    let offset = match offset {
        Some(offset) => Some(number(tool, "offset", offset, 0, i64::MAX, OFFSET_CHEAP)? as usize),
        None => None,
    };
    let max_bytes = number(
        tool,
        "max_bytes",
        max_bytes,
        0,
        crate::bound::MAX_BYTES_CEILING as i64,
        ENVELOPE_MAX_BYTES_CHEAP,
    )
    .map(|v| crate::bound::normalize_max_bytes(v as usize))?;
    let max_record_bytes = number(
        tool,
        "max_record_bytes",
        max_record_bytes,
        0,
        crate::bound::MAX_BYTES_CEILING as i64,
        MAX_RECORD_BYTES_CHEAP,
    )
    .map(|v| crate::bound::normalize_max_record_bytes(v as usize))?;
    Ok((limit, offset, max_bytes, max_record_bytes))
}

/// The TEXT path's success route (laws 4-5): every tool returns text, capped
/// by [`crate::report_cap::cap_text`] — fail-closed on overflow publication,
/// `file://` pointer + `next_offset` in the marker. A publication failure is
/// a tool error, never a marker pointing at a missing file.
fn capped_text(
    tool: &str,
    scope: &str,
    text: String,
    max_bytes: usize,
) -> Result<CallToolResult, McpError> {
    match crate::report_cap::cap_text(tool, scope, text, max_bytes) {
        Ok(t) => Ok(CallToolResult::success(vec![ContentBlock::text(t)])),
        Err(e) => Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
    }
}

#[tool_router(router = tool_router_all)]
impl TotalRecallServer {
    /// The lossy, key-bearing tools (#139, #156): every one of them selects its
    /// provider from the environment (any configured key works for all), so all
    /// three are discoverable as soon as ANY vendor key is configured.
    const LLM_TOOLS: &'static [&'static str] = &["summarise_from", "prior_period_summary", "chat"];

    fn any_vendor_key_ok() -> bool {
        crate::llm::VENDORS
            .iter()
            .any(|v| crate::llm::check_provider_key(Some(v)).is_ok())
            || crate::llm::check_provider_key(None).is_ok()
    }

    fn tool_router() -> rmcp::handler::server::router::tool::ToolRouter<Self> {
        let mut router = Self::tool_router_all();
        if !Self::any_vendor_key_ok() {
            for name in Self::LLM_TOOLS {
                router.disable_route(*name);
            }
        }
        router
    }

    #[tool(
        name = "harness",
        description = "Total-recall MCP tool: report which harness this server is bound to as a single text line (\"harness: <name>\"); the binding is the whole payload."
    )]
    async fn harness_tool(&self) -> Result<CallToolResult, McpError> {
        Ok(CallToolResult::success(vec![ContentBlock::text(
            crate::output::render_harness(self.harness()),
        )]))
    }

    #[tool(
        name = "skill",
        description = "Total-recall MCP tool: return the release's skills/total-recall/SKILL.md (the tool surface and usage guide) through the text flood-control path — capped at max_bytes, cut at a line boundary, overflow to a text file named by the EOF marker with its line histogram. Resolution: TOTAL_RECALL_SKILL_PATH if set and non-empty, else <HOME>/.config/opencode/skills/total-recall/SKILL.md, else walk up from the server binary looking for skills/total-recall/SKILL.md. A missing skill returns a descriptive error. The `help` tool carries help and version details instead."
    )]
    async fn skill_tool(
        &self,
        Parameters(params): Parameters<SkillParams>,
    ) -> Result<CallToolResult, McpError> {
        let max_bytes = match number(
            "skill",
            "max_bytes",
            params.max_bytes,
            1,
            crate::bound::MAX_BYTES_CEILING as i64,
            REPORT_MAX_BYTES_CHEAP,
        ) {
            Ok(v) => v as usize,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        let env = std::env::var("TOTAL_RECALL_SKILL_PATH").ok();
        let exe = std::env::current_exe().unwrap_or_default();
        let home = std::env::var("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        let path = match resolve_skill_path(env.as_deref(), &exe, &home) {
            Ok(p) => p,
            Err(p) => {
                return Ok(CallToolResult::error(vec![ContentBlock::text(format!(
                    "cannot find the skill at {}: install skills/total-recall/SKILL.md there or set TOTAL_RECALL_SKILL_PATH to the skill file's location",
                    p.display()
                ))]));
            }
        };
        match std::fs::read_to_string(&path) {
            Ok(md) => capped_text("skill", "", md, max_bytes),
            Err(_) => Ok(CallToolResult::error(vec![ContentBlock::text(format!(
                "cannot find the skill at {}: install skills/total-recall/SKILL.md there or set TOTAL_RECALL_SKILL_PATH to the skill file's location",
                path.display()
            ))])),
        }
    }

    #[tool(
        name = "help",
        description = "Total-recall MCP tool: return help and version details — the built release version on the first line, followed by the CLI's generated help page (clap) as text. MCP is the preferred mode for harness agents; the core session-mining actions are also available through the CLI. Points to the `skill` tool (or `total-recall skill` on the CLI) for the full tool surface and usage guide. No parameters.\n\n## Defaults Law\nEvery rule here is a DEFAULT. The user may override any rule, but an override\nis scoped to the ticket it was given on — when that ticket ends, the defaults\nreset. Additional or follow-on work does NOT inherit an override. When the\nuser's words suggest an override was meant to cover a batch of work and it is\nambiguous, ASK (Q&A) before acting; otherwise revert to the defaults."
    )]
    async fn help_tool(&self) -> Result<CallToolResult, McpError> {
        capped_text(
            "help",
            "",
            self.cli_help.clone(),
            crate::report_cap::DEFAULT_MAX_BYTES,
        )
    }

    #[tool(
        description = "Total-recall MCP tool: list the harness's session rollouts as a markdown bullet list, one line per session (id | title | start → end | user/assistant/tool counts | compaction | model | directory), most recent first, under a header stating the window, window_count, and the exact row range shown with its next_offset continuation. Bounded by hours_back (default 240h) and a directory substring filter; all: true lists the whole store. Page with offset/limit (real paging). Over max_bytes the text overflows to a private file named by the EOF marker's file:// pointer."
    )]
    async fn list_sessions(
        &self,
        Parameters(params): Parameters<ListSessionsParams>,
    ) -> Result<CallToolResult, McpError> {
        let max_bytes = match number(
            "list_sessions",
            "max_bytes",
            params.max_bytes,
            1,
            crate::bound::MAX_BYTES_CEILING as i64,
            REPORT_MAX_BYTES_CHEAP,
        ) {
            Ok(v) => v as usize,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        let adapter = self.adapter()?;
        let hours = match window_hours(
            "list_sessions",
            params.hours_back,
            params.all,
            default_list_hours(),
        ) {
            Ok(h) => h,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        // The scoped listing: the window and the directory substring are
        // applied where the data lives, at most the 200 most recent rows of the
        // window reach this layer (#140: paging is real — offset/limit over
        // those rows, and the header states the range and next_offset).
        let offset = match number(
            "list_sessions",
            "offset",
            params.offset.unwrap_or(0),
            0,
            i64::MAX,
            "pass offset >= 0 (0-based row offset); continue with the header's next_offset",
        ) {
            Ok(v) => v as usize,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        let limit = match params.limit {
            None | Some(0) => usize::MAX,
            Some(l) => match number(
                "list_sessions",
                "limit",
                l,
                1,
                crate::bound::MAX_RECORD_LIMIT as i64,
                "pass limit from 1 to 1000, or omit it for all listed rows",
            ) {
                Ok(v) => v as usize,
                Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
            },
        };
        let listing = adapter.list_sessions_scoped(hours, params.directory.as_deref());
        let rows: Vec<crate::ListingRow> = listing
            .sessions
            .iter()
            .map(crate::ListingRow::new)
            .collect();
        let text = crate::output::render_listing(
            listing.window_count,
            hours,
            params.all,
            params.directory.as_deref(),
            &rows,
            offset,
            limit,
        );
        capped_text("list_sessions", "list", text, max_bytes)
    }

    #[tool(
        name = "search",
        description = "Total-recall MCP tool: full-text search across sessions in the indexed store — live session selection, then each selected session gated on its per-harness columnar intermediate (the clock check; the search pass never builds one). A session that is not in the indexed store fails with `unindexed session <id> - see fast-check (or index it)` instead of empty results — use the `fast_check` MCP tool (CLI `fast-check`) with simple literal strings for unindexed or live sessions. Returns TEXT: a header with the query, scope and the sessions searched/with-hits counts (plus unmatched and unreadable id lists), then one bullet per hit (score | session_id | ts | ROLE | fragment), relevance-ordered by token-occurrence score (top 10 per session merged). The session_id (partial match) selects one session, or, when empty, the window (hours_back, default 48; directory; or all: true). Over max_bytes the text overflows to a file named by the EOF marker's file:// pointer."
    )]
    async fn search(
        &self,
        Parameters(params): Parameters<SearchParams>,
    ) -> Result<CallToolResult, McpError> {
        let max_bytes = match number(
            "search",
            "max_bytes",
            params.max_bytes,
            1,
            crate::bound::MAX_BYTES_CEILING as i64,
            REPORT_MAX_BYTES_CHEAP,
        ) {
            Ok(v) => v as usize,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        let adapter = self.adapter()?;
        if params.query.trim().is_empty() {
            return Ok(CallToolResult::error(vec![ContentBlock::text(
                "search requires a non-empty `query`".to_string(),
            )]));
        }
        let hours = match window_hours(
            "search",
            params.hours_back,
            params.all,
            default_search_hours(),
        ) {
            Ok(h) => h,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        let sessions: Vec<String> = if params.session_id.is_empty() {
            Vec::new()
        } else {
            vec![params.session_id.clone()]
        };
        let scope = if params.session_id.is_empty() {
            "window"
        } else {
            params.session_id.as_str()
        };
        match crate::search::search(
            adapter.as_ref(),
            &sessions,
            &params.query,
            hours,
            params.directory.as_deref(),
        ) {
            Ok(outcome) => capped_text(
                "search",
                scope,
                crate::output::render_search(&outcome),
                max_bytes,
            ),
            Err(e) => Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        }
    }

    #[tool(
        description = "Total-recall MCP tool: profile a session as a markdown card — a header line with the session and harness, the file_size/line_count/first_ts/last_ts line, role_counts, the session-level model when recorded, and one bullet per interesting event (line | type | summary | gap). Computed fresh on every call, routed through the columnar read pipeline. Over max_bytes the text overflows to a file named by the EOF marker's file:// pointer."
    )]
    async fn profile_session(
        &self,
        Parameters(params): Parameters<ProfileParams>,
    ) -> Result<CallToolResult, McpError> {
        let adapter = self.adapter()?;
        match profile_session_via_pipeline(adapter.as_ref(), &params.session_id) {
            Ok(profile) => {
                let session_id = profile.session_id.clone();
                capped_text(
                    "profile_session",
                    &session_id,
                    crate::output::render_profile(self.harness(), &profile),
                    crate::report_cap::DEFAULT_MAX_BYTES,
                )
            }
            Err(e) => Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        }
    }

    #[tool(
        description = "Total-recall MCP tool: extract messages from a session as a delimited TEXT view — a `# extract_messages` header (session, harness, full flag) carrying the paging line `records start..end of total` and `next_offset`, then one `--- #N [ROLE] ts ---` block per message with its content, `model: …` when its own harness record provides it, call summaries/details and native tool_call_input (OpenCode keeps native input and current text/file result content), result_of linkage, and a `[thinking]` line when present. max_record_bytes 0 disables content/thinking clamping and is the exact-fidelity setting; a clamped record carries its sid://<session>?record=<key> pointer to the full record (law 3). Bounded extraction (default most-recent-100, 8 MiB ceiling): page with offset, continuing at the header's next_offset. Over max_bytes the text is cut at a line boundary and followed by the `--- [EOF-TRUNCATED] ---` marker (tool, returned_bytes, total_bytes, total_lines, full_report: file://<path>, next_offset, note); the WHOLE text is the mode-600 plain-text `.txt` overflow file under `$TMPDIR/total-recall/`, pruned after 24 hours. Continue with line_histogram mode=extract start=next_offset; the line histogram is a separate line_histogram call, never part of the marker."
    )]
    async fn extract_messages(
        &self,
        Parameters(params): Parameters<ExtractParams>,
    ) -> Result<CallToolResult, McpError> {
        let (limit, offset, max_bytes, max_record_bytes) = match envelope_bounds(
            "extract_messages",
            params.limit,
            params.offset,
            params.max_bytes,
            params.max_record_bytes,
        ) {
            Ok(bounds) => bounds,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        let adapter = self.adapter()?;
        let (session_id, text) = match extract_messages_via_pipeline(
            adapter.as_ref(),
            self.harness(),
            &params.session_id,
            params.full,
            offset,
            limit,
            max_record_bytes,
        ) {
            Ok(text) => text,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        capped_text("extract_messages", &session_id, text, max_bytes)
    }

    #[tool(
        description = "Total-recall MCP tool: extract verbatim user messages from a session as a delimited TEXT view — a `# extract_user_messages` header (session, harness, full flag) carrying the paging line `records start..end of total` and `next_offset`, then one `--- #N [USER] ts ---` block per user message with its content (injected synthetic records skipped). max_record_bytes 0 disables clamping and keeps messages exact; a clamped message carries its sid://<session>?record=<key> pointer to the full record (law 3). Bounded extraction (default most-recent-100, 8 MiB ceiling): page with offset, continuing at the header's next_offset. Over max_bytes the text is cut at a line boundary and followed by the `--- [EOF-TRUNCATED] ---` marker (tool, returned_bytes, total_bytes, total_lines, full_report: file://<path>, next_offset, note); the WHOLE text is the mode-600 plain-text `.txt` overflow file under `$TMPDIR/total-recall/`, pruned after 24 hours. Continue with line_histogram mode=extract start=next_offset; the line histogram is a separate line_histogram call, never part of the marker."
    )]
    async fn extract_user_messages(
        &self,
        Parameters(params): Parameters<UserMessagesParams>,
    ) -> Result<CallToolResult, McpError> {
        let (limit, offset, max_bytes, max_record_bytes) = match envelope_bounds(
            "extract_user_messages",
            params.limit,
            params.offset,
            params.max_bytes,
            params.max_record_bytes,
        ) {
            Ok(bounds) => bounds,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        let adapter = self.adapter()?;
        // Routed through the read pipeline (laws 1-3, 6-7): live session map,
        // clock-checked per-harness columnar read-through, then the store read.
        let pipeline = crate::read_pipeline::ReadPipeline::new(adapter.as_ref());
        let through = match pipeline.read_through(&params.session_id) {
            Ok(through) => through,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        let record_keys: Vec<String> = through
            .records
            .iter()
            .map(|r| r.record_key.clone())
            .collect();
        let session_id = through.session_id;

        // The user stream keeps each message's real stream index, so its
        // sid:// pointer resolves to the source record.
        let all = match adapter.read_session_mmap(&session_id) {
            Ok(m) => m,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        let mut user: Vec<(usize, crate::RolloutMessage)> = Vec::new();
        for (i, m) in all.iter().enumerate() {
            if m.role == "user" && !m.injected && !m.content.is_empty() {
                user.push((
                    i,
                    crate::RolloutMessage {
                        role: "user".to_string(),
                        content: m.content.clone(),
                        timestamp: m.timestamp.clone(),
                        ..Default::default()
                    },
                ));
            }
        }
        let total = user.len();
        let (start, end) = crate::bound::window(total, offset, limit);
        let messages: Vec<crate::RolloutMessage> =
            user[start..end].iter().map(|(_, m)| m.clone()).collect();
        // record_keys for the windowed user messages, aligned by stream index
        let keys: Vec<String> = user[start..end]
            .iter()
            .map(|(i, _)| {
                record_keys
                    .get(*i)
                    .cloned()
                    .unwrap_or_else(|| i.to_string())
            })
            .collect();
        // render_messages indexes record_keys by window position, so pass the
        // aligned slice with window_start = 0.
        let text = crate::output::render_messages(
            "extract_user_messages",
            &session_id,
            self.harness(),
            false,
            total,
            &messages,
            &keys,
            0,
            0,
            messages.len(),
            max_record_bytes,
        );
        capped_text("extract_user_messages", &session_id, text, max_bytes)
    }

    #[tool(
        name = "extract_by_type",
        description = "Total-recall MCP tool: extract a session's entries filtered by type (user|assistant|tool|thinking|todo|compaction|questions|model_change, or all) as a delimited TEXT view — a `# extract_by_type` header (session, harness, full flag, selected types) carrying the paging line `records start..end of total` and `next_offset`, plus `# note:` lines and the compaction-window note when the window begins at the last compaction, then one `--- #N type=… ts=… ---` block per entry carrying its record as compact JSON: public records omit the internal tool_calls_summary field; assistant entries carry model identity only when their own harness record provides it; tool entries carry tool_call_name, tool_call_input and tool_calls (OpenCode keeps native input and current text/file result content); model_change entries carry the explicit model and optional previous model. max_record_bytes 0 disables record clamping and is the exact-fidelity setting; a clamped record carries its sid://<session>?record=<key> pointer to the full record (law 3). Bounded extraction (default most-recent-100, 8 MiB ceiling): page with offset, continuing at the header's next_offset. Over max_bytes the text is cut at a line boundary and followed by the `--- [EOF-TRUNCATED] ---` marker (tool, returned_bytes, total_bytes, total_lines, full_report: file://<path>, next_offset, note); the WHOLE text is the mode-600 plain-text `.txt` overflow file under `$TMPDIR/total-recall/`, pruned after 24 hours. Continue with line_histogram mode=extract start=next_offset; the line histogram is a separate line_histogram call, never part of the marker."
    )]
    async fn extract_by_type(
        &self,
        Parameters(params): Parameters<ExtractByTypeParams>,
    ) -> Result<CallToolResult, McpError> {
        // Validate type selection up front.
        const VALID: [&str; 8] = crate::rollout::EXTRACT_TYPES;
        let want_all = params.types.is_empty() || params.types.iter().any(|t| t == "all");
        if !want_all {
            for t in &params.types {
                if !VALID.contains(&t.as_str()) {
                    return Ok(CallToolResult::error(vec![ContentBlock::text(format!(
                        "extract_by_type: unknown type '{}'; valid: {} or \"all\"",
                        t,
                        VALID.join("|")
                    ))]));
                }
            }
        }

        let (limit, offset, max_bytes, max_record_bytes) = match envelope_bounds(
            "extract_by_type",
            params.limit,
            params.offset,
            params.max_bytes,
            params.max_record_bytes,
        ) {
            Ok(bounds) => bounds,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        let adapter = self.adapter()?;
        // Routed through the read pipeline (laws 1-3, 6-7): live session map,
        // clock-checked per-harness columnar read-through, then the store read.
        let pipeline = crate::read_pipeline::ReadPipeline::new(adapter.as_ref());
        let through = match pipeline.read_through(&params.session_id) {
            Ok(through) => through,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        let record_keys: Vec<String> = through
            .records
            .iter()
            .map(|r| r.record_key.clone())
            .collect();
        let session_id = through.session_id;

        let mut entries =
            match adapter.read_session_entries(&session_id, params.full, params.include_injected) {
                Ok(e) => e,
                Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
            };
        let mut notes: Vec<String> = Vec::new();
        let selected: Vec<String> = if want_all {
            VALID.iter().map(|s| s.to_string()).collect()
        } else {
            params.types.clone()
        };
        // The folded derived kinds (todo|compaction|questions) come from the
        // adapter's accessors, appended after the message-derived entries
        //.
        let kinds: Vec<&str> = if want_all {
            crate::rollout::DERIVED_KINDS.to_vec()
        } else {
            params.types.iter().map(|t| t.as_str()).collect()
        };
        if !kinds.is_empty() {
            let derived =
                crate::rollout::derived_entries(adapter.as_ref(), &session_id, params.full, &kinds);
            entries.extend(derived.entries);
            if !derived.notices.is_empty() {
                notes = derived.notices;
            }
        }
        let filtered: Vec<&crate::rollout::RolloutEntry> = entries
            .iter()
            .filter(|e| want_all || params.types.contains(&e.entry_type))
            .collect();

        // Bounded extraction as a textual delimited view; per-record clamps
        // carry the sid:// pointer to the full record (law 3).
        let window = if params.full {
            crate::rollout::CompactionWindow {
                begins_at_compaction: false,
                elided_messages: 0,
            }
        } else {
            adapter
                .compaction_window(&session_id)
                .unwrap_or(crate::rollout::CompactionWindow {
                    begins_at_compaction: false,
                    elided_messages: 0,
                })
        };
        let total = filtered.len();
        let (start, end) = crate::bound::window(total, offset, limit);
        let text = crate::output::render_entries(
            &session_id,
            self.harness(),
            params.full,
            &selected,
            &notes,
            &window,
            &filtered,
            &record_keys,
            start,
            end,
            max_record_bytes,
        );
        capped_text("extract_by_type", &session_id, text, max_bytes)
    }

    #[tool(
        name = "summary_cache",
        description = "Total-recall MCP tool: inspect a session's summary cache as TEXT — a `# summary_cache` header with the clipping policy line, a `blocks:` list with one bullet per cached block (part N, id range, timestamps, raw chars/token estimate → prompt bytes/tokens actually sent → part size and part file), and a `tail:` line (the first uncovered id and what a summarise from there would cost, or `fully covered`). Read through the columnar pipeline: the ledger is valid only while the session's source clock is covered by the ledger's write clock — a stale ledger reads as absent. Read-only: never calls the LLM. A malformed, short, or stale ledger is dropped as empty. Over the 16384-byte cap the text is cut at a line boundary and followed by the `--- [EOF-TRUNCATED] ---` marker (tool, returned_bytes, total_bytes, total_lines, full_report: file://<path>, next_offset, note); the WHOLE text is the mode-600 plain-text `.txt` overflow file under `$TMPDIR/total-recall/`, pruned after 24 hours. Continue with line_histogram mode=extract start=next_offset; the line histogram is a separate line_histogram call, never part of the marker."
    )]
    async fn summary_cache(
        &self,
        Parameters(params): Parameters<SummaryCacheParams>,
    ) -> Result<CallToolResult, McpError> {
        let adapter = self.adapter()?;
        // Routed through the read pipeline (laws 1-3, 6-7): live session map,
        // clock-checked per-harness columnar read-through, then the store
        // read; the ledger's coverage is law-2-checked against the same
        // source clock (a stale ledger reads as absent).
        let pipeline = crate::read_pipeline::ReadPipeline::new(adapter.as_ref());
        let through = match pipeline.read_through(&params.session_id) {
            Ok(t) => t,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        let session_id = through.session_id;
        let messages = match adapter.read_session_mmap(&session_id) {
            Ok(m) => m,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        let status = crate::summary_cache::status(
            &adapter.cache_root(),
            &session_id,
            &messages,
            through.source_max,
        );
        capped_text(
            "summary_cache",
            &session_id,
            crate::output::render_cache_status("summary_cache", &status),
            crate::report_cap::DEFAULT_MAX_BYTES,
        )
    }

    #[tool(
        name = "summarise_from",
        description = "Total-recall MCP tool: summarise a session from an explicit 1-based message id as TEXT — a `# summarise_from` header (session, from_id), one `### part N: from_ts → to_ts (ids from..to)` markdown section per composed part, and the `summary cache:` footer stating per part the raw slice figures, the prompt bytes/tokens actually sent, the clipping policy, and the part size. Read through the columnar pipeline. The guard: from_id must be the first unsummarised id — one past the last valid cached block's to_id, or 1 with no valid blocks — anything else is an error naming the expected id, so run summary_cache first. On success the messages from from_id to the session's end are size-bounded into chunks (one LLM call per chunk, one append-only block per chunk — an over-cap slice is chunked, never a dead-end error); a tail that is already covered serves the cache without an LLM call. Uses the `provider` argument when given, otherwise the provider selected from the environment (whichever vendor key is configured). It is lossy and is advertised only when an LLM API key is configured. Over the 16384-byte cap the text is cut at a line boundary and followed by the `--- [EOF-TRUNCATED] ---` marker (tool, returned_bytes, total_bytes, total_lines, full_report: file://<path>, next_offset, note); the WHOLE text is the mode-600 plain-text `.txt` overflow file under `$TMPDIR/total-recall/`, pruned after 24 hours. Continue with line_histogram mode=extract start=next_offset; the line histogram is a separate line_histogram call, never part of the marker."
    )]
    async fn summarise_from(
        &self,
        Parameters(params): Parameters<SummariseFromParams>,
    ) -> Result<CallToolResult, McpError> {
        // The numeric bound is checked before the session is resolved, so a
        // bad bound is answered as a bound and never as "no sessions found".
        let from_id = match number(
            "summarise_from",
            "from_id",
            params.from_id,
            1,
            i64::MAX,
            FROM_ID_CHEAP,
        ) {
            Ok(v) => v as u64,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        let adapter = self.adapter()?;
        let session_id = canonical_session_id(adapter.as_ref(), &params.session_id);
        if session_id.is_empty() {
            return Ok(CallToolResult::error(vec![ContentBlock::text(
                "No sessions found".to_string(),
            )]));
        }
        let provider_name = (!params.provider.is_empty()).then_some(params.provider.as_str());
        match crate::summary_cache::summarise_from_sections(
            adapter.as_ref(),
            &session_id,
            from_id,
            provider_name,
        )
        .await
        {
            Ok(outcome) => capped_text(
                "summarise_from",
                &session_id,
                crate::output::render_summarise("summarise_from", &outcome, &session_id),
                crate::report_cap::DEFAULT_MAX_BYTES,
            ),
            Err(e) => Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        }
    }

    #[tool(
        name = "chat",
        description = "Total-recall MCP tool: THE one-call key check — chat once with the selected summary-LLM provider and get the reply as TEXT — a `# chat` header (model, max_tokens), the reply text, and a `---` footer line with elapsed_s, the prompt/completion/total token counts, and the finish_reason. The key guard runs FIRST: the selected provider's key (GROQ_API_KEY for Groq, MISTRAL_API_KEY for Mistral, OLLAMA_API_KEY for Ollama) missing or empty and the call is refused with the setup places named — the MCP environment block (docs/src/mcp-setup.md), an export in the shell, or a .env at/above the working directory — and the request is never attempted. Params: message (required), max_tokens (default 4000, ceiling 32000), system (optional), provider (optional; groq|mistral|ollama; default = the provider selected from the environment). Over the 16384-byte cap the text is cut at a line boundary and followed by the `--- [EOF-TRUNCATED] ---` marker (tool, returned_bytes, total_bytes, total_lines, full_report: file://<path>, next_offset, note); the WHOLE text is the mode-600 plain-text `.txt` overflow file under `$TMPDIR/total-recall/`, pruned after 24 hours. Continue with line_histogram mode=extract start=next_offset; the line histogram is a separate line_histogram call, never part of the marker."
    )]
    async fn chat(
        &self,
        Parameters(params): Parameters<ChatParams>,
    ) -> Result<CallToolResult, McpError> {
        // The provider selector first: a typo'd name is answered as unknown,
        // a vendor this build lacks as a build error, both before any key or
        // request work.
        let provider_name = (!params.provider.is_empty()).then_some(params.provider.as_str());
        // The key guard next: the request is never built without the key, so
        // the failure is always the front-door setup help, never mid-flow.
        if let Err(e) = crate::llm::check_provider_key(provider_name) {
            return Ok(CallToolResult::error(vec![ContentBlock::text(e)]));
        }
        let max_tokens = match number(
            "chat",
            "max_tokens",
            params.max_tokens.unwrap_or(4000),
            1,
            32000,
            "pass max_tokens from 1 to 32000, or omit it for the default 4000",
        ) {
            Ok(v) => v as u32,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        let provider = match provider_for(provider_name) {
            Ok(p) => p,
            Err(e) => {
                return Ok(CallToolResult::error(vec![ContentBlock::text(format!(
                    "{e:#}"
                ))]));
            }
        };
        match provider
            .chat_once(&params.system, &params.message, max_tokens)
            .await
        {
            Ok(outcome) => {
                let usage = outcome.usage;
                let usage_text = format!(
                    "prompt {} / completion {} / total {}",
                    usage.as_ref().map(|u| u.prompt_tokens).unwrap_or(0),
                    usage.as_ref().map(|u| u.completion_tokens).unwrap_or(0),
                    usage.as_ref().map(|u| u.total_tokens).unwrap_or(0),
                );
                capped_text(
                    "chat",
                    "chat",
                    crate::output::render_chat(
                        provider.model(),
                        max_tokens,
                        &outcome.text,
                        outcome.elapsed_s,
                        &usage_text,
                        outcome.finish_reason.as_deref().unwrap_or("-"),
                    ),
                    crate::report_cap::DEFAULT_MAX_BYTES,
                )
            }
            Err(e) => Ok(CallToolResult::error(vec![ContentBlock::text(format!(
                "{e:#}"
            ))])),
        }
    }

    #[tool(
        name = "cache_delete_latest",
        description = "Total-recall MCP tool: roll the summary cache back one block — the newest ledger row and its part file are deleted, then the rolled-back cache status is returned as the same TEXT as summary_cache: a `# cache_delete_latest` header with the clipping policy line, the surviving blocks as bullets, and the tail line. Call repeatedly to roll back several blocks. No blocks is a house-form error, not a no-op — an error never enters the output. Over the 16384-byte cap the text is cut at a line boundary and followed by the `--- [EOF-TRUNCATED] ---` marker (tool, returned_bytes, total_bytes, total_lines, full_report: file://<path>, next_offset, note); the WHOLE text is the mode-600 plain-text `.txt` overflow file under `$TMPDIR/total-recall/`, pruned after 24 hours. Continue with line_histogram mode=extract start=next_offset; the line histogram is a separate line_histogram call, never part of the marker."
    )]
    async fn cache_delete_latest(
        &self,
        Parameters(params): Parameters<CacheDeleteLatestParams>,
    ) -> Result<CallToolResult, McpError> {
        let adapter = self.adapter()?;
        // Routed through the read pipeline (laws 1-3, 6-7); the ledger is
        // law-2-checked against the source clock before anything is deleted —
        // a stale ledger reads as absent, so there is nothing to roll back.
        let pipeline = crate::read_pipeline::ReadPipeline::new(adapter.as_ref());
        let through = match pipeline.read_through(&params.session_id) {
            Ok(t) => t,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        let session_id = through.session_id;
        let root = adapter.cache_root();
        let blocks =
            crate::summary_cache::read_valid_ledger(&root, &session_id, through.source_max);
        if blocks.is_empty() {
            return Ok(CallToolResult::error(vec![ContentBlock::text(
                "cache_delete_latest: no cached blocks to delete — nothing has been summarised for this session (summary_cache shows what is cached)".to_string(),
            )]));
        }
        if let Err(e) = crate::summary_cache::delete_latest(&root, &session_id) {
            return Ok(CallToolResult::error(vec![ContentBlock::text(format!(
                "cache_delete_latest: {e}"
            ))]));
        }
        let messages = match adapter.read_session_mmap(&session_id) {
            Ok(m) => m,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        let status =
            crate::summary_cache::status(&root, &session_id, &messages, through.source_max);
        capped_text(
            "cache_delete_latest",
            &session_id,
            crate::output::render_cache_status("cache_delete_latest", &status),
            crate::report_cap::DEFAULT_MAX_BYTES,
        )
    }

    #[tool(
        name = "he_said_she_said_they_did",
        description = "Total-recall MCP tool: one full, per-session report answering what did we say and do — the surface for why/how/when/else and follow-ups — as TEXT: a header with the period the report covers, the message count, the compaction-point locations as 1-based message ids, the summary-cache block ranges and the high watermark (the first id a summarise_from may start at), then three named sections as timestamped bullets: `## HE SAID` (the user's messages verbatim, synthetic/injected parts skipped), `## SHE SAID` (the assistant's text parts only — explicitly not its thinking, explicitly not tool results), and `## THEY DID` (every action, kind-agnostic, each as call name + arguments with tool results excluded, with compaction boundaries inline at the point they occurred). Read-only, no LLM call. The session_id (partial match; empty = most recent) selects the session. Over max_bytes the text is cut at a line boundary and followed by the `--- [EOF-TRUNCATED] ---` marker (tool, returned_bytes, total_bytes, total_lines, full_report: file://<path>, next_offset, note); the WHOLE text is the mode-600 plain-text `.txt` overflow file under `$TMPDIR/total-recall/`, pruned after 24 hours. Continue with line_histogram mode=extract start=next_offset; the line histogram is a separate line_histogram call, never part of the marker."
    )]
    async fn he_said_she_said_they_did(
        &self,
        Parameters(params): Parameters<HeSaidSheSaidTheyDidParams>,
    ) -> Result<CallToolResult, McpError> {
        // The numeric bound is checked before the session is resolved, so a
        // bad bound is answered as a bound and never as "no sessions found".
        let max_bytes = match number(
            "he_said_she_said_they_did",
            "max_bytes",
            params.max_bytes,
            1,
            crate::bound::MAX_BYTES_CEILING as i64,
            REPORT_MAX_BYTES_CHEAP,
        ) {
            Ok(v) => v as usize,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        let adapter = self.adapter()?;
        match he_said_she_said_they_did_via_pipeline(
            adapter.as_ref(),
            &params.session_id,
            max_bytes,
        ) {
            Ok(report) => Ok(CallToolResult::success(vec![ContentBlock::text(report)])),
            Err(e) => Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        }
    }

    #[tool(
        name = "prior_period_summary",
        description = "Total-recall MCP tool: an orientation summary of a prior period of work as TEXT — a `# prior_period_summary` header (session), the timing map as `key: value` lines (hours_back, total_time_s, the message/user counts, the todo opens/closes/events/writes/baseline, commits_in_period, the recent-session and rollout-table counts, and what the prompt byte budgets dropped), then one `### name` markdown section per composed part in the deliberate order: recent_rollouts, plan_files, todo_log, commits, state_summary, goals_summary, compaction_footer, instructions, orientation_warning. The period is the work since the session's last compaction boundary — the work after that boundary; a session with no compaction points has no earlier period, so the summary covers the whole session up to now. Folds in the period's todo log (items opened and closed with timings, the state-change history, a churn note when items open faster than they close with the human's recent steers read into it; todo flushes are read through the shared adapter contract on every harness; a harness with no todo calls reports that), the commits made in the period, recent rollouts, and plan/todo files. Appends a compaction-points FYI footer and a fixed orientation warning: the summary does not attempt to show what was in-flight or the next steps — take stock and get your bearings before picking up the work. Makes two parallel LLM calls. Over max_bytes the text is cut at a line boundary and followed by the `--- [EOF-TRUNCATED] ---` marker (tool, returned_bytes, total_bytes, total_lines, full_report: file://<path>, next_offset, note); the WHOLE text is the mode-600 plain-text `.txt` overflow file under `$TMPDIR/total-recall/`, pruned after 24 hours. Continue with line_histogram mode=extract start=next_offset; the line histogram is a separate line_histogram call, never part of the marker."
    )]
    async fn prior_period_summary(
        &self,
        Parameters(params): Parameters<PriorPeriodSummaryParams>,
    ) -> Result<CallToolResult, McpError> {
        // The numeric bounds are checked before the session is resolved, so a
        // bad bound is answered as a bound and never as "no sessions found".
        let max_bytes = match number(
            "prior_period_summary",
            "max_bytes",
            params.max_bytes,
            1,
            crate::bound::MAX_BYTES_CEILING as i64,
            REPORT_MAX_BYTES_CHEAP,
        ) {
            Ok(v) => v as usize,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        // The rollouts table works a window like every other tool, so `0` here
        // means the default window and never the adapter's unbounded `0`.
        let hours = match window_hours(
            "prior_period_summary",
            Some(params.hours_back),
            false,
            default_hours() as u64,
        ) {
            Ok(h) => h,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        let adapter = self.adapter()?;
        // Routed through the read pipeline (laws 1-3, 6-7): live session map,
        // clock-checked per-harness columnar read-through, then the store
        // reads below.
        let pipeline = crate::read_pipeline::ReadPipeline::new(adapter.as_ref());
        let through = match pipeline.read_through(&params.session_id) {
            Ok(t) => t,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        let session_id = through.session_id;

        // The full session feeds the compaction footer; the slice since the
        // session's last compaction boundary — the context a compaction
        // consumed — feeds the state summary, the commits and the todo log.
        // The boundary is the adapter's own: on opencode that is the typed
        // compaction part, which prose quoting the marker text cannot forge.
        let full_messages = match adapter.read_session_mmap(&session_id) {
            Ok(m) => m,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        if full_messages.is_empty() {
            return Ok(CallToolResult::error(vec![ContentBlock::text(
                "No messages found in session".to_string(),
            )]));
        }
        let markers = adapter.compaction_markers(&full_messages);
        let compaction_footer = build_compaction_footer(&full_messages, &markers);
        let has_compaction = !markers.is_empty();
        let full_session_messages_count = full_messages.len();
        let period_messages = match adapter.read_session_from_compaction(&session_id) {
            Ok(m) => m,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };

        // Extract user messages from the full session
        let user_messages = match adapter.extract_user_messages(&session_id) {
            Ok(m) => m,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };

        // The period's todo log, when the harness can read todowrite flushes.
        // A read failure degrades to a stated-unavailable section, never a
        // silent empty list that reads as "no todos" and never a failed call.
        let (todo_log, todo_opens, todo_closes, todo_events, todo_writes, todo_baseline) =
            match adapter.read_todo_writes(&session_id, false) {
                Ok(writes) => {
                    let restatement = has_compaction;
                    let (opened, closed) =
                        crate::todo_history::opened_closed_counts(&writes, restatement);
                    let events = crate::todo_history::diff_todo_states(&writes);
                    let steers = recent_steers(&user_messages, CHURN_STEER_COUNT);
                    let baseline = if restatement && !writes.is_empty() {
                        writes[0].todos.len()
                    } else {
                        0
                    };
                    let section =
                        build_todo_log_section(&events, opened, closed, baseline, &steers);
                    let n_events = events.len();
                    let n_writes = writes.len();
                    (section, opened, closed, n_events, n_writes, baseline)
                }
                Err(e) => (
                    build_todo_log_unavailable(adapter.name(), &e),
                    0,
                    0,
                    0,
                    0,
                    0,
                ),
            };

        // Build prompts. Both are byte-bounded: the newest context is kept, the
        // oldest dropped, and the drop reported in the timing comment below.
        let state_prompt = build_state_prompt_bounded(&period_messages, MAX_STATE_BYTES);
        let goals_prompt = build_goals_prompt_bounded(&user_messages, MAX_GOALS_BYTES);
        let prompt_stats = serde_json::json!({
            "state_prompt_bytes": state_prompt.bytes,
            "state_prompt_dropped_bytes": state_prompt.dropped_bytes,
            "state_prompt_dropped_messages": state_prompt.dropped_items,
            "goals_prompt_bytes": goals_prompt.bytes,
            "goals_prompt_dropped_bytes": goals_prompt.dropped_bytes,
            "goals_prompt_dropped_messages": goals_prompt.dropped_items,
        });
        let prompt_stats = prompt_stats.as_object().cloned().unwrap_or_default();

        // Create provider: explicit `provider` argument, else env-selected.
        let provider_name = (!params.provider.is_empty()).then_some(params.provider.as_str());
        let provider = match provider_for(provider_name) {
            Ok(provider) => provider,
            Err(e) => {
                return Ok(CallToolResult::error(vec![ContentBlock::text(format!(
                    "{e:#}"
                ))]));
            }
        };

        // One bounded-concurrency batch call for both LLM calls
        let t0 = std::time::Instant::now();
        let batch_results = provider
            .compact_batch_pairs(vec![
                (STATE_SYSTEM_PROMPT.to_string(), state_prompt.text),
                (GOALS_SYSTEM_PROMPT.to_string(), goals_prompt.text),
            ])
            .await;
        let total_time = t0.elapsed();

        let [state_summary, goals_summary] = batch_results
            .map_err(|e| {
                McpError::internal_error(format!("{} API error: {e:#}", provider.vendor()), None)
            })?
            .try_into()
            .expect("compact_batch_pairs returns one result per call");

        // Build recent rollouts table from the scoped listing: the window is
        // applied where the data lives and the table holds the listing's
        // bounded rows plus the held-back count.
        let listing = adapter.list_sessions_scoped(hours, None);
        let rollouts_table = build_recent_rollouts_table(&listing, Some(&session_id), hours);
        let table_rows = listing.sessions.len();

        // Build plan files section
        let plan_files = build_plan_files_section();

        // The period's commits, detected like the profile's GitCommit events.
        let commits = build_commits_section(&period_messages);
        let commits_count = period_messages
            .iter()
            .flat_map(|m| &m.tool_calls_summary)
            .filter(|tc| tc.contains("git commit"))
            .count();

        // Assemble the record stream: the timing map is the meta record (the
        // `<!-- timing -->` comment is dead), the composition's sections are
        // `type=section` records in the deliberate order.
        let sections = prior_period_sections(
            &state_summary,
            &goals_summary,
            &rollouts_table,
            &plan_files,
            &todo_log,
            &commits,
            &compaction_footer,
        );

        let mut timing = serde_json::Map::from_iter([
            ("hours_back".to_string(), serde_json::json!(hours)),
            (
                "total_time_s".to_string(),
                serde_json::json!(total_time.as_secs_f64()),
            ),
            (
                "session_messages_count".to_string(),
                serde_json::json!(period_messages.len()),
            ),
            (
                "full_session_messages_count".to_string(),
                serde_json::json!(full_session_messages_count),
            ),
            (
                "user_messages_count".to_string(),
                serde_json::json!(user_messages.len()),
            ),
            ("todo_opens".to_string(), serde_json::json!(todo_opens)),
            ("todo_closes".to_string(), serde_json::json!(todo_closes)),
            ("todo_events".to_string(), serde_json::json!(todo_events)),
            (
                "todo_baseline".to_string(),
                serde_json::json!(todo_baseline),
            ),
            ("todo_writes".to_string(), serde_json::json!(todo_writes)),
            (
                "commits_in_period".to_string(),
                serde_json::json!(commits_count),
            ),
            (
                "recent_sessions_count".to_string(),
                serde_json::json!(listing.window_count),
            ),
            (
                "rollout_table_rows".to_string(),
                serde_json::json!(table_rows),
            ),
        ]);
        timing.extend(prompt_stats);

        let text = crate::output::render_prior_period(&session_id, &timing, &sections);
        capped_text("prior_period_summary", &session_id, text, max_bytes)
    }

    #[tool(
        name = "line_histogram",
        description = "Total-recall MCP tool: profile a file by line-size distribution (histogram mode, ten buckets), or extract a line range (mode=extract with line, or start and end). Runs the vendored line_histogram.awk with a direct awk -f spawn. The paging companion for flood-control overflow files and any large dump on disk."
    )]
    async fn line_histogram(
        &self,
        Parameters(params): Parameters<LineHistogramParams>,
    ) -> Result<CallToolResult, McpError> {
        match line_histogram_output(
            &params.file_path,
            params.mode.as_deref(),
            params.line,
            params.start,
            params.end,
        ) {
            Ok(out) => capped_text(
                "line_histogram",
                &params.file_path,
                out,
                crate::report_cap::DEFAULT_MAX_BYTES,
            ),
            Err(e) => Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        }
    }

    /// `fast_check`: the time-bounded exact-literal scan over the bound
    /// harness's store — the fast pre-filter that finds hits without indexing
    /// and without extraction. Wired to the SAME `total_recall::fast_check`
    /// code paths the CLI `fast-check` command uses (opencode columnar +
    /// per-harness jsonl), harness-bound like every MCP instance (the tool
    /// takes no harness parameter).
    #[tool(
        name = "fast_check",
        description = "Total-recall MCP tool: time-bounded exact-literal scan over the bound harness's session store — the fast pre-filter that finds hits without indexing and without extraction. Same code path as the CLI `fast-check` command (opencode columnar + per-harness jsonl); the harness is the server's binding, never a parameter. Returns TEXT: a `# fast-check — literal … | window … | cutoff … | harness …` header, one `- timestamp | session_id | message_id | excerpt` hit bullet per match (the raw literal or its JSON-body-escaped form), and a `# fast-check — hits … | elapsed_s …` trailer. Over max_bytes the text is cut at a line boundary and followed by the `--- [EOF-TRUNCATED] ---` marker (tool, returned_bytes, total_bytes, total_lines, full_report: file://<path>, next_offset, note); the WHOLE text is the mode-600 plain-text `.txt` overflow file under `$TMPDIR/total-recall/`, pruned after 24 hours. Continue with line_histogram mode=extract start=next_offset; the line histogram is a separate line_histogram call, never part of the marker."
    )]
    async fn fast_check(
        &self,
        Parameters(params): Parameters<FastCheckParams>,
    ) -> Result<CallToolResult, McpError> {
        let max_bytes = match number(
            "fast_check",
            "max_bytes",
            params.max_bytes,
            1,
            crate::bound::MAX_BYTES_CEILING as i64,
            REPORT_MAX_BYTES_CHEAP,
        ) {
            Ok(v) => v as usize,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        let hours = match number(
            "fast_check",
            "hours",
            params.hours,
            0,
            i64::MAX,
            HOURS_CHEAP,
        ) {
            Ok(v) => v as u64,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        match crate::fast_check::run_harness(
            &self.harness,
            &params.literal,
            hours,
            self.root.as_deref(),
        ) {
            Ok(report) => capped_text(
                "fast-check",
                &crate::fast_check::overflow_scope(hours),
                report.text,
                max_bytes,
            ),
            Err(e) => Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        }
    }

    #[tool(
        name = "transfer_ticket",
        description = "Total-recall MCP tool: novate or adopt a ticket between sessions — move ticket `id` to a new owner session id in the shared ticket store (the sqlite DB behind the ticket tools) and record the novation as a comment naming the before owner + ticket and the after owner + ticket. Owner-gated like every ticket mutation: `from_session` must name the ticket's current owner — a mismatch is refused and names the true owner. The ticket body and history are untouched. On success prints `transfer_ticket: ticket <id> novated from <from> to <to>`."
    )]
    async fn transfer_ticket(
        &self,
        Parameters(params): Parameters<TransferTicketParams>,
    ) -> Result<CallToolResult, McpError> {
        let id = match number("transfer_ticket", "id", params.id, 1, i64::MAX, ID_CHEAP) {
            Ok(v) => v,
            Err(e) => return Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        };
        match crate::ticket_store::transfer_ticket(
            &crate::ticket_store::ticket_db_path(),
            id,
            &params.from_session,
            &params.to_session,
        ) {
            Ok(novation) => Ok(CallToolResult::success(vec![ContentBlock::text(
                novation.summary(),
            )])),
            Err(e) => Ok(CallToolResult::error(vec![ContentBlock::text(e)])),
        }
    }
}

#[tool_handler(router = Self::tool_router())]
impl ServerHandler for TotalRecallServer {
    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(ServerCapabilities::builder().enable_tools().build())
    }

    /// The one boundary every call crosses, so the parameter errors are stated
    /// in one voice. rmcp answers a rejected argument set with serde's own
    /// message; a typo is a silently unscoped call otherwise, so the message is
    /// rewritten here to name the unrecognised field and the fields the tool
    /// does accept — read from the served schema, which is the same authority
    /// `tools/list` publishes, so the list cannot drift from the struct.
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        // Discovery is key-aware; a direct call still reaches the handler so
        // it can explain the missing key or cargo feature rather than return
        // an anonymous "tool not found".
        let router = Self::tool_router_all();
        let tool = request.name.to_string();
        let accepted = accepted_fields(&router, &tool);
        let response = router
            .call(ToolCallContext::new(self, request, context))
            .await?;
        let CallToolResponse::Complete(mut result) = response else {
            return Ok(response);
        };
        if result.is_error == Some(true)
            && let Some(ContentBlock::Text(text)) = result.content.first_mut()
            && let Some(house) = house_form_params(&tool, &accepted, &text.text)
        {
            text.text = house;
        }
        Ok(CallToolResponse::Complete(result))
    }
}

/// rmcp's prefix on a rejected argument set: everything after it is serde's
/// own message, which is written for a serde user rather than for the agent
/// holding the call.
const PARAM_ERROR_PREFIX: &str = "failed to deserialize parameters:";

/// The house form for a rejected argument set, or `None` when the error is
/// not a parameter error and must be left alone.
fn house_form_params(tool: &str, accepted: &[String], raw: &str) -> Option<String> {
    let message = raw.trim_start_matches(PARAM_ERROR_PREFIX).trim();
    if message.len() == raw.len() && !raw.starts_with(PARAM_ERROR_PREFIX) {
        return None;
    }
    // serde appends " at line 1 column 42" to every message it produces from a
    // `serde_json::Value`; the position is noise to a caller holding a tool
    // call, and the house errors carry the position nowhere.
    let message = message
        .rsplit_once(" at line ")
        .filter(|(_, tail)| {
            tail.trim_end()
                .chars()
                .all(|c| c.is_ascii_digit() || c == ' ')
        })
        .map_or(message, |(head, _)| head);
    let accepts = format!("{tool} accepts: {}", accepted.join("|"));
    if let Some(field) = message
        .strip_prefix("unknown field ")
        .and_then(|rest| rest.split('`').nth(1))
    {
        return Some(format!(
            "{tool}: unrecognised field `{field}` — a typo is a call run on the wrong scope; {accepts}"
        ));
    }
    Some(format!("{tool}: {message} — {accepts}"))
}

/// The parameter names a tool's served schema declares, sorted. Read from the
/// schema the server publishes rather than from a second list kept beside the
/// struct.
fn accepted_fields(
    router: &rmcp::handler::server::router::tool::ToolRouter<TotalRecallServer>,
    tool: &str,
) -> Vec<String> {
    let mut fields: Vec<String> = router
        .get(tool)
        .and_then(|tool| tool.input_schema.get("properties"))
        .and_then(|props| props.as_object())
        .map(|props| props.keys().cloned().collect())
        .unwrap_or_default();
    fields.sort();
    fields
}

/// The validated `line_histogram` selectors. `mode` is an enum, not a free
/// string (the awk treats anything that is not `extract` as a histogram, so a
/// typo silently answers a different question), the line numbers are 1-based,
/// and the selector set is coherent: `extract` needs one selector, a range
/// needs both ends, `start` may not sit past `end`, and a selector without
/// `mode: extract` is a request the histogram mode would ignore.
struct LineSelectors {
    mode: Option<String>,
    line: Option<u64>,
    start: Option<u64>,
    end: Option<u64>,
}

fn line_selectors(
    mode: Option<&str>,
    line: Option<i64>,
    start: Option<i64>,
    end: Option<i64>,
) -> Result<LineSelectors, String> {
    let mode = match mode {
        None | Some("") | Some("histogram") => "histogram",
        Some("extract") => "extract",
        Some(other) => {
            return Err(format!(
                "line_histogram: unknown mode `{other}` — pass histogram (the default) or extract"
            ));
        }
    };
    let line = line
        .map(|l| number("line_histogram", "line", l, 1, i64::MAX, LINE_CHEAP))
        .transpose()?
        .map(|l| l as u64);
    let start = start
        .map(|s| number("line_histogram", "start", s, 1, i64::MAX, START_CHEAP))
        .transpose()?
        .map(|s| s as u64);
    let end = end
        .map(|e| number("line_histogram", "end", e, 1, i64::MAX, END_CHEAP))
        .transpose()?
        .map(|e| e as u64);

    let extract = mode == "extract";
    if end.is_some() && start.is_none() {
        return Err(
            "line_histogram: `end` needs `start` — pass the inclusive range as start and end (start=1, end=40), or line for a single line"
                .to_string(),
        );
    }
    if let (Some(start), Some(end)) = (start, end)
        && start > end
    {
        return Err(format!(
            "line_histogram: `start` ({start}) is past `end` ({end}) — pass start <= end for an inclusive range"
        ));
    }
    if line.is_some() && start.is_some() {
        return Err(
            "line_histogram: `line` and `start`/`end` are two answers to one question — pass one: line for a single line, or start with end for a range"
                .to_string(),
        );
    }
    if extract && line.is_none() && start.is_none() {
        return Err(
            "line_histogram: mode: extract needs a line selector — pass line=42 for one line, or start=1 with end=40 for a range"
                .to_string(),
        );
    }
    if !extract && (line.is_some() || start.is_some()) {
        return Err(
            "line_histogram: `line`/`start`/`end` are extract-mode selectors — pass mode: extract with them, or drop them for the histogram"
                .to_string(),
        );
    }
    Ok(LineSelectors {
        mode: if extract {
            Some("extract".to_string())
        } else {
            None
        },
        line,
        start,
        end,
    })
}

/// Execute the shared line-histogram validation and rendering path for MCP
/// and CLI callers.
pub fn line_histogram_output(
    file_path: &str,
    mode: Option<&str>,
    line: Option<i64>,
    start: Option<i64>,
    end: Option<i64>,
) -> Result<String, String> {
    let selectors = line_selectors(mode, line, start, end)?;
    crate::report_cap::line_histogram(
        std::path::Path::new(file_path),
        selectors.mode.as_deref(),
        selectors.line,
        selectors.start,
        selectors.end,
    )
}

/// Extract the selected session's messages through the shared columnar
/// read-through and render the same delimited text used by the MCP tool.
#[allow(clippy::too_many_arguments)]
pub fn extract_messages_via_pipeline(
    adapter: &dyn crate::rollout::RolloutAdapter,
    harness: &str,
    session_id: &str,
    full: bool,
    offset: Option<usize>,
    limit: usize,
    max_record_bytes: usize,
) -> Result<(String, String), String> {
    let pipeline = crate::read_pipeline::ReadPipeline::new(adapter);
    let through = pipeline.read_through(session_id)?;
    let record_keys: Vec<String> = through
        .records
        .iter()
        .map(|record| record.record_key.clone())
        .collect();
    let session_id = through.session_id;
    let all = adapter.read_session_mmap(&session_id)?;
    let stream_total = all.len();
    let (messages, window_start) = if full {
        (all, 0)
    } else {
        let markers = adapter.compaction_markers(&all);
        let start = markers.last().copied().unwrap_or(0);
        (all[start..].to_vec(), start)
    };
    let total = messages.len();
    let (start, end) = crate::bound::window(total, offset, limit);
    let text = crate::output::render_messages(
        "extract_messages",
        &session_id,
        harness,
        full,
        stream_total,
        &messages,
        &record_keys,
        window_start,
        start,
        end,
        max_record_bytes,
    );
    Ok((session_id, text))
}

/// The `profile_session` command routed through the read pipeline end-to-end
/// (GH #89 laws 1-3, 6-7): the session is resolved against the live session
/// map and its per-harness columnar intermediate is clock-checked, rebuilt
/// whole when absent/stale and read back off the parquet; the profile itself
/// is then computed fresh off the store — the on-disk profile cache and its
/// staleness heuristic are gone, the law-2 clock check is the freshness
/// regime. Public: the CLI subcommand serves the same profile.
pub fn profile_session_via_pipeline(
    adapter: &dyn crate::rollout::RolloutAdapter,
    session_id: &str,
) -> Result<crate::rollout::SessionProfile, String> {
    let pipeline = crate::read_pipeline::ReadPipeline::new(adapter);
    let through = pipeline.read_through(session_id)?;
    adapter.profile_session(&through.session_id)
}

/// The `he_said_she_said_they_did` command routed through the read pipeline
/// end-to-end (GH #89 laws 1-3, 6-7): the session is resolved against the
/// live session map and its per-harness columnar intermediate is
/// clock-checked, rebuilt whole when absent/stale and read back off the
/// parquet; the report text then renders off the store as before. Public:
/// the CLI subcommand of the same name serves the identical stream.
pub fn he_said_she_said_they_did_via_pipeline(
    adapter: &dyn crate::rollout::RolloutAdapter,
    session_id: &str,
    max_bytes: usize,
) -> Result<String, String> {
    let pipeline = crate::read_pipeline::ReadPipeline::new(adapter);
    let through = pipeline.read_through(session_id)?;
    let session_id = through.session_id;
    let messages = adapter.read_session_mmap(&session_id)?;
    let markers = adapter.compaction_markers(&messages);
    let status = crate::summary_cache::status(
        &adapter.cache_root(),
        &session_id,
        &messages,
        through.source_max,
    );
    he_said_she_said_they_did_report(
        &session_id,
        adapter.name(),
        &messages,
        &markers,
        &status,
        max_bytes,
    )
}

/// One compaction-boundary stream record, inline at the point it occurred:
/// Assemble the `he_said_she_said_they_did` report as TEXT (laws 4-5): a
/// header with the period, compaction points, cache blocks and watermark, then
/// three named sections — HE SAID (user text verbatim), SHE SAID (assistant
/// text only), THEY DID (call name + args, compaction boundaries inline) — as
/// bullets. Capped by the text path (fail-closed overflow, file:// pointer).
pub fn he_said_she_said_they_did_report(
    session_id: &str,
    harness: &str,
    messages: &[crate::RolloutMessage],
    markers: &[usize],
    status: &crate::summary_cache::CacheStatus,
    max_bytes: usize,
) -> Result<String, String> {
    let n = messages.len();
    let (first, last) = crate::summary_cache::bounds(messages).unwrap_or_default();
    let mut out = format!(
        "# he_said_she_said_they_did — {session_id} ({harness})\nperiod: {first} → {last} | messages: {n}\ncompaction_points: [{}]\ncache_blocks: [{}] | watermark: {}\n",
        markers
            .iter()
            .map(|i| (i + 1).to_string())
            .collect::<Vec<_>>()
            .join(", "),
        status
            .blocks
            .iter()
            .map(|b| format!("{}..={}", b.from_id, b.to_id))
            .collect::<Vec<_>>()
            .join(", "),
        status.blocks.last().map(|b| b.to_id + 1).unwrap_or(1),
    );
    let zero = "-";
    out.push_str("\n## HE SAID\n");
    for m in messages {
        if m.role != "user" || m.injected || m.content.is_empty() {
            continue;
        }
        out.push_str(&format!(
            "- {} | {}\n",
            m.timestamp.as_deref().unwrap_or(zero),
            m.content.replace('\n', "\n  ")
        ));
    }
    out.push_str("\n## SHE SAID\n");
    for m in messages {
        if m.role != "assistant" || m.content.trim().is_empty() {
            continue;
        }
        out.push_str(&format!(
            "- {} | {}\n",
            m.timestamp.as_deref().unwrap_or(zero),
            m.content.replace('\n', "\n  ")
        ));
    }
    out.push_str("\n## THEY DID\n");
    for (i, m) in messages.iter().enumerate() {
        if markers.contains(&i) {
            out.push_str(&format!(
                "- {} | [compaction boundary at message {}]\n",
                m.timestamp.as_deref().unwrap_or(zero),
                i + 1
            ));
        }
        for call in &m.tool_calls_summary {
            out.push_str(&format!(
                "- {} | {}\n",
                m.timestamp.as_deref().unwrap_or(zero),
                call
            ));
        }
    }
    crate::report_cap::cap_text("he_said_she_said_they_did", session_id, out, max_bytes)
}
