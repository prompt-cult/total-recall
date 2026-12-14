//! The summary range ledger — a per-session record of what has already been
//! summarised, and the cached parts themselves.
//!
//! A summary is just a summary of the slice it names. The ledger names that
//! slice as a **block**: one CSV row per summarised part, 14 columns —
//! `from_id,from_ts,to_id,to_ts,user,assistant,tool,thinking,chars,
//! tokens_est,part_file` plus the honest-accounting trio
//! `prompt_chars,prompt_tokens_est,clip` recording what the LLM was actually
//! sent and the clipping policy in force (raw slice figures stay too, so the
//! compression factor is auditable from the row alone). The ids are 1-based
//! message sequence numbers in the session stream — computed by enumerating
//! the messages at read time, so no new field is needed on the message type
//! and every harness works. Legacy 11-column rows (no prompt columns) still
//! parse, with zero defaults.
//!
//! Freshness is law 2, not a ledger-internal regime: the ledger is valid iff
//! the session's source clock is covered by the ledger's write clock
//! (`source_max <= written_at`, from the `.meta.json` sidecar, or the ledger
//! file's own mtime for pre-sidecar ledgers). Invalid means absent — the
//! files are dropped, coverage restarts at id 1. A malformed or short
//! (v0.15.0-era) row invalidates the ledger the same way. Orphaned part files
//! may remain and may be clobbered later.
//!
//! Files live in the adapter's cache root beside the store
//! ([`crate::rollout::RolloutAdapter::cache_root`]): disposable, never
//! inside the session store, MUST NOT be committed.

use std::path::{Path, PathBuf};

/// One summarised block: the id range and timestamps it covers, the shape of
/// the slice it summarised, and the file holding its text.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Block {
    pub from_id: u64,
    pub from_ts: String,
    pub to_id: u64,
    pub to_ts: String,
    pub user: u64,
    pub assistant: u64,
    pub tool: u64,
    pub thinking: u64,
    pub chars: u64,
    pub tokens_est: u64,
    pub part_file: PathBuf,
    /// Bytes of the assembled prompt actually sent to the LLM for this block.
    pub prompt_chars: u64,
    /// ~4 chars/token estimate of that prompt.
    pub prompt_tokens_est: u64,
    /// The clipping policy in force when the prompt was built (ledger-safe
    /// token form, [`crate::prompt::CLIP_POLICY`]).
    pub clip: String,
}

/// The not-yet-summarised tail: the first uncovered id and the shape of the
/// slice a summarise from there would cover.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct TailInfo {
    pub from_id: u64,
    pub from_ts: Option<String>,
    pub count: usize,
    pub user: u64,
    pub assistant: u64,
    pub tool: u64,
    pub thinking: u64,
    pub chars: u64,
    pub tokens_est: u64,
}

/// The `summary_cache` introspection payload: the cached blocks and the tail.
#[derive(Debug, Clone, serde::Serialize)]
pub struct CacheStatus {
    pub session_id: String,
    pub blocks: Vec<Block>,
    pub tail: Option<TailInfo>,
    /// True when the ledger file exists but a row failed to parse. Reads are
    /// non-destructive (#154): the malformed file is KEPT and this flag
    /// surfaces it; it is treated as empty, never silently rewritten.
    pub ledger_corrupt: bool,
}

/// ISO-8601 timestamps sort lexicographically, so string comparison is a
/// total order over the session's messages.
pub fn bounds(messages: &[crate::RolloutMessage]) -> Option<(String, String)> {
    let ts: Vec<&str> = messages
        .iter()
        .filter_map(|m| m.timestamp.as_deref())
        .collect();
    let first = ts.first()?.to_string();
    let last = ts.last()?.to_string();
    Some((first, last))
}

pub fn ledger_path(cache_root: &Path, session_id: &str) -> PathBuf {
    cache_root.join(format!("tr_{session_id}_summary.csv"))
}

/// The ledger's clock sidecar: the wall clock the ledger was last written at
/// and the source clock it was written against (law 2).
pub fn meta_path(cache_root: &Path, session_id: &str) -> PathBuf {
    cache_root.join(format!("tr_{session_id}_summary.meta.json"))
}

fn parts_dir(cache_root: &Path, session_id: &str) -> PathBuf {
    cache_root.join(format!("tr_{session_id}_summary_parts"))
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
struct LedgerMeta {
    written_at: u64,
    source_max: u64,
}

/// Law 2 on the ledger: valid iff the session's source clock is covered by
/// the ledger's write clock. The write clock is the meta sidecar's
/// `written_at` when present, else the ledger file's own mtime (the files
/// carry timestamps, so this is one stat call). A ledger with no rows is
/// trivially valid. The check is PURE — it never deletes: invalid means
/// absent to READERS; the write path ([`append_block`]) resets the file.
pub fn ledger_valid(cache_root: &Path, session_id: &str, source_max: u64) -> bool {
    let ledger = ledger_path(cache_root, session_id);
    if !ledger.is_file() {
        return true; // nothing cached: trivially valid
    }
    let written_at = read_meta_written_at(cache_root, session_id)
        .or_else(|| {
            std::fs::metadata(&ledger)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
        })
        .unwrap_or(0);
    source_max <= written_at
}

fn read_meta_written_at(cache_root: &Path, session_id: &str) -> Option<u64> {
    let body = std::fs::read(meta_path(cache_root, session_id)).ok()?;
    serde_json::from_slice::<LedgerMeta>(&body)
        .ok()
        .map(|m| m.written_at)
}

fn write_meta(cache_root: &Path, session_id: &str, source_max: u64) -> std::io::Result<()> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let meta = LedgerMeta {
        written_at: now,
        source_max,
    };
    let path = meta_path(cache_root, session_id);
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(&meta)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// Read the ledger, law-2-checked against the session's source clock. An
/// invalid (stale) ledger reads as empty — coverage restarts at id 1 — but
/// the file is kept; only the write path resets it.
pub fn read_valid_ledger(cache_root: &Path, session_id: &str, source_max: u64) -> Vec<Block> {
    if !ledger_valid(cache_root, session_id, source_max) {
        return Vec::new();
    }
    read_ledger(&ledger_path(cache_root, session_id))
}

/// The checked, law-2-gated read behind `status`: blocks plus the corruption
/// flag.
pub fn read_valid_ledger_checked(
    cache_root: &Path,
    session_id: &str,
    source_max: u64,
) -> LedgerRead {
    if !ledger_valid(cache_root, session_id, source_max) {
        return LedgerRead {
            blocks: Vec::new(),
            corrupt: false,
        };
    }
    read_ledger_checked(&ledger_path(cache_root, session_id))
}

/// #133: size-bounded chunking of a slice — greedy message ranges whose
/// estimated rendered tokens stay within `target`, consecutive chunks
/// overlapping by `overlap` messages for context continuity. Every range
/// makes progress (start strictly advances), so a single over-target message
/// is its own chunk.
pub const CHUNK_TARGET_TOKENS: usize = 200_000;
pub const CHUNK_OVERLAP_MESSAGES: usize = 1;

pub fn chunk_ranges(tokens: &[usize], target: usize, overlap: usize) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut start = 0usize;
    while start < tokens.len() {
        let mut running = tokens[start];
        let mut end = start + 1;
        while end < tokens.len() && running + tokens[end] <= target {
            running += tokens[end];
            end += 1;
        }
        ranges.push((start, end));
        if end >= tokens.len() {
            break; // the last chunk already reaches the end
        }
        start = end.saturating_sub(overlap).max(start + 1);
    }
    ranges
}

/// The first id a summarise may start at: one past the last block's `to_id`,
/// or 1 with no blocks.
pub fn expected_from_id(blocks: &[Block]) -> u64 {
    blocks.last().map(|b| b.to_id + 1).unwrap_or(1)
}

/// The per-slice counts shared by `append_block` and the tail: role counts,
/// a thinking count, and the size the summarise reads (characters, and the
/// ~4 chars/token estimate the request guardrails use).
fn count_slice(slice: &[crate::RolloutMessage]) -> (u64, u64, u64, u64, u64, u64) {
    let mut user = 0u64;
    let mut assistant = 0u64;
    let mut tool = 0u64;
    let mut thinking = 0u64;
    let mut chars = 0u64;
    let mut tokens = 0u64;
    for m in slice {
        match m.role.as_str() {
            "user" => user += 1,
            "assistant" => assistant += 1,
            "tool" => tool += 1,
            _ => {}
        }
        if let Some(t) = &m.thinking {
            if !t.is_empty() {
                thinking += 1;
            }
            chars += t.chars().count() as u64;
            tokens += crate::estimate_tokens(t) as u64;
        }
        chars += m.content.chars().count() as u64;
        tokens += crate::estimate_tokens(&m.content) as u64;
    }
    (user, assistant, tool, thinking, chars, tokens)
}

/// One ledger row, exactly the 14 columns the parser reads back: the 11
/// legacy columns plus the prompt-accounting trio.
fn row_line(block: &Block) -> String {
    format!(
        "{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
        block.from_id,
        block.from_ts,
        block.to_id,
        block.to_ts,
        block.user,
        block.assistant,
        block.tool,
        block.thinking,
        block.chars,
        block.tokens_est,
        block.part_file.display(),
        block.prompt_chars,
        block.prompt_tokens_est,
        block.clip
    )
}

fn parse_row(line: &str) -> Option<Block> {
    let mut f = line.split(',');
    let from_id = f.next()?.parse().ok()?;
    let from_ts = f.next()?.to_string();
    let to_id = f.next()?.parse().ok()?;
    let to_ts = f.next()?.to_string();
    let user = f.next()?.parse().ok()?;
    let assistant = f.next()?.parse().ok()?;
    let tool = f.next()?.parse().ok()?;
    let thinking = f.next()?.parse().ok()?;
    let chars = f.next()?.parse().ok()?;
    let tokens_est = f.next()?.parse().ok()?;
    let part_file = PathBuf::from(f.next()?);
    // The prompt-accounting trio is optional: legacy 11-column rows parse
    // with zero/default values, anything beyond 14 columns is malformed.
    let prompt_chars = f.next().and_then(|v| v.parse().ok()).unwrap_or(0);
    let prompt_tokens_est = f.next().and_then(|v| v.parse().ok()).unwrap_or(0);
    let clip = f.next().unwrap_or(crate::prompt::CLIP_POLICY).to_string();
    if f.next().is_some() || to_id < from_id {
        return None;
    }
    Some(Block {
        from_id,
        from_ts,
        to_id,
        to_ts,
        user,
        assistant,
        tool,
        thinking,
        chars,
        tokens_est,
        part_file,
        prompt_chars,
        prompt_tokens_est,
        clip,
    })
}

/// Read the ledger. A missing file is "nothing summarised yet". Reads are
/// NON-DESTRUCTIVE (#154): a malformed or short (v0.15.0-era) row reads as
/// empty but the file is KEPT — a read-only path (the he_said report, the
/// summary_cache tool) must never destroy cache metadata; see
/// [`read_ledger_checked`], which surfaces the corruption to the caller.
/// Orphaned part files may remain and may be clobbered later.
pub fn read_ledger(path: &Path) -> Vec<Block> {
    read_ledger_checked(path).blocks
}

/// The checked read: the blocks plus whether the file was present but
/// unparseable (corrupt). Never deletes anything.
pub fn read_ledger_checked(path: &Path) -> LedgerRead {
    let Ok(body) = std::fs::read_to_string(path) else {
        return LedgerRead {
            blocks: Vec::new(),
            corrupt: false,
        };
    };
    let mut blocks = Vec::new();
    for line in body.lines().filter(|l| !l.trim().is_empty()) {
        match parse_row(line) {
            Some(block) => blocks.push(block),
            None => {
                return LedgerRead {
                    blocks: Vec::new(),
                    corrupt: true,
                };
            }
        }
    }
    LedgerRead {
        blocks,
        corrupt: false,
    }
}

/// The result of a checked ledger read.
pub struct LedgerRead {
    pub blocks: Vec<Block>,
    pub corrupt: bool,
}

/// Append one summarised block covering `from_id..=to_id` (the slice's last
/// message's id): write the part file, then the ledger row. The ledger write
/// happens last so a crash mid-way leaves a part file without a ledger row —
/// an orphan, never a lie.
pub fn append_block(
    cache_root: &Path,
    session_id: &str,
    source_max: u64,
    from_id: u64,
    slice: &[crate::RolloutMessage],
    summary: &str,
    prompt: Option<&crate::prompt::PromptStats>,
) -> std::io::Result<Block> {
    let dir = parts_dir(cache_root, session_id);
    std::fs::create_dir_all(&dir)?;
    if slice.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "block slice is empty",
        ));
    }
    // The ledger is keyed by message ids. Timestamps are descriptive metadata;
    // an untimestamped session leaves these two columns empty rather than
    // bypassing the cache and repeating the same LLM call.
    let (from_ts, to_ts) = bounds(slice).unwrap_or_default();
    let to_id = from_id + slice.len() as u64 - 1;
    let file = dir.join(format!("part_{from_id:03}_{to_id:03}.md"));
    std::fs::write(&file, summary)?;
    let (user, assistant, tool, thinking, chars, tokens_est) = count_slice(slice);
    let block = Block {
        from_id,
        from_ts,
        to_id,
        to_ts,
        user,
        assistant,
        tool,
        thinking,
        chars,
        tokens_est,
        part_file: file,
        prompt_chars: prompt.map(|p| p.prompt_bytes as u64).unwrap_or(0),
        prompt_tokens_est: prompt.map(|p| p.prompt_tokens_est as u64).unwrap_or(0),
        clip: crate::prompt::CLIP_POLICY.to_string(),
    };
    use std::io::Write;
    // The WRITE path may reset an invalid cache: a stale (law-2) or malformed
    // ledger is delete-then-write here — never on a read path (#154).
    let ledger_file = ledger_path(cache_root, session_id);
    if ledger_file.is_file()
        && (!ledger_valid(cache_root, session_id, source_max)
            || read_ledger_checked(&ledger_file).corrupt)
    {
        let _ = std::fs::remove_file(&ledger_file);
        let _ = std::fs::remove_file(meta_path(cache_root, session_id));
    }
    let mut ledger = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&ledger_file)?;
    writeln!(ledger, "{}", row_line(&block))?;
    // The ledger write happens last so a crash mid-way leaves a part file
    // without a ledger row — an orphan, never a lie. The sidecar carries the
    // clock pair the law-2 validity check reads back.
    write_meta(cache_root, session_id, source_max)?;
    Ok(block)
}

/// Delete the newest block: rewrite the ledger without its last row (dropping
/// the file when no rows remain) and remove that row's part file. A part file
/// that is already gone is gone as far as rollback cares.
pub fn delete_latest(cache_root: &Path, session_id: &str) -> std::io::Result<()> {
    let path = ledger_path(cache_root, session_id);
    let blocks = read_ledger(&path);
    let Some(last) = blocks.last() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "no cached blocks",
        ));
    };
    let kept = &blocks[..blocks.len() - 1];
    if kept.is_empty() {
        std::fs::remove_file(&path)?;
    } else {
        let mut body = String::new();
        for b in kept {
            body.push_str(&row_line(b));
            body.push('\n');
        }
        std::fs::write(&path, body)?;
    }
    match std::fs::remove_file(&last.part_file) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    Ok(())
}

/// The `summary_cache` introspection: the ledger's blocks and the
/// not-yet-summarised tail, or `tail: None` when every message is covered.
/// Read-only — no LLM provider, no writes.
pub fn status(
    cache_root: &Path,
    session_id: &str,
    messages: &[crate::RolloutMessage],
    source_max: u64,
) -> CacheStatus {
    let checked = read_valid_ledger_checked(cache_root, session_id, source_max);
    let blocks = checked.blocks;
    let expected = expected_from_id(&blocks);
    let tail = if expected <= messages.len() as u64 {
        let slice = &messages[(expected - 1) as usize..];
        let (user, assistant, tool, thinking, chars, tokens_est) = count_slice(slice);
        Some(TailInfo {
            from_id: expected,
            from_ts: bounds(slice).map(|(first, _)| first),
            count: slice.len(),
            user,
            assistant,
            tool,
            thinking,
            chars,
            tokens_est,
        })
    } else {
        None
    };
    CacheStatus {
        session_id: session_id.to_string(),
        blocks,
        tail,
        ledger_corrupt: checked.corrupt,
    }
}

/// One composed section of a summarise: the part's name (its ordinal and
/// the id range/ts it covers) and its text. The cache footer is a named
/// section too.
pub struct Section {
    pub name: String,
    pub text: String,
}

/// The structured summarise outcome behind `summarise_from`: the composed
/// sections plus the from_id the call ran with.
pub struct SummariseOutcome {
    pub from_id: u64,
    pub sections: Vec<Section>,
}

/// The ledger's blocks as composed sections, oldest first, each named by its
/// ordinal and the id range and timestamps it covers.
fn sections_from_ledger(ledger: &[Block]) -> Vec<Section> {
    ledger
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let text = std::fs::read_to_string(&b.part_file).unwrap_or_default();
            Section {
                name: format!(
                    "part {}: {} → {} (ids {}..{})",
                    i + 1,
                    b.from_ts,
                    b.to_ts,
                    b.from_id,
                    b.to_id
                ),
                text: text.trim().to_string(),
            }
        })
        .collect()
}

/// The explicit `summarise_from` flow, MCP and CLI: the caller names the id
/// to start from and the guard refuses anything that
/// is not exactly the first unsummarised id — one past the last block's
/// `to_id`, or 1 with no blocks — in the house form naming the expected id.
/// Returns the composed string (the CLI's human-facing form); the MCP layer
/// streams [`summarise_from_sections`] instead.
pub async fn summarise_from_id(
    adapter: &dyn crate::RolloutAdapter,
    session_id: &str,
    from_id: u64,
    requested_provider: Option<&str>,
) -> Result<String, String> {
    let outcome = summarise_from_sections(adapter, session_id, from_id, requested_provider).await?;
    Ok(render_outcome(&outcome))
}

/// The composed string for one outcome: the sections in order under their
/// `###` names, then the `summary cache:` footer line. The untimestamped
/// fallback's single `summary` section renders bare — the whole-session
/// summary was never a `###` part and the CLI's output for it is unchanged.
fn render_outcome(outcome: &SummariseOutcome) -> String {
    let mut out = String::new();
    for section in &outcome.sections {
        if section.name == "summary_cache" {
            out.push_str("\n\n---\nsummary cache: ");
            out.push_str(&section.text);
        } else if section.name == "summary" {
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            out.push_str(&section.text);
        } else {
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            out.push_str("### ");
            out.push_str(&section.name);
            out.push_str("\n\n");
            out.push_str(&section.text);
        }
    }
    out
}

/// The structured `summarise_from` flow, re-homed onto the columnar read
/// pipeline (laws 1-3, 6-7): the session is resolved against the live session
/// map and its per-harness intermediate is clock-checked and rebuilt whole
/// when stale; the ledger's coverage is then law-2-checked against that same
/// source clock — a session that moved since the ledger was written has no
/// valid cache, so coverage restarts at id 1. The guard refuses any `from_id`
/// that is not exactly the first unsummarised id, in the house form naming
/// the expected id.
pub async fn summarise_from_sections(
    adapter: &dyn crate::RolloutAdapter,
    session_id: &str,
    from_id: u64,
    requested_provider: Option<&str>,
) -> Result<SummariseOutcome, String> {
    let pipeline = crate::read_pipeline::ReadPipeline::new(adapter);
    let through = pipeline.read_through(session_id)?;
    let session_id = through.session_id;
    let source_max = through.source_max;
    let messages = adapter
        .read_session_mmap(&session_id)
        .map_err(|e| e.to_string())?;
    if messages.is_empty() {
        return Err("No messages found in session".to_string());
    }

    let cache_root = adapter.cache_root();
    let ledger = read_valid_ledger(&cache_root, &session_id, source_max);
    let expected = expected_from_id(&ledger);
    if from_id != expected {
        return Err(format!(
            "summarise_from: `from_id` {from_id} is not the first unsummarised id — the cache covers through id {}, so the expected `from_id` is {expected} (summary_cache shows the blocks)",
            ledger.last().map(|b| b.to_id).unwrap_or(0)
        ));
    }
    summarise_delta_sections(
        &cache_root,
        &session_id,
        &messages,
        expected,
        source_max,
        requested_provider,
    )
    .await
}

/// The shared delta path behind `summarise_from`: summarise messages
/// `from_id..=max id` — size-bounded into chunks (one LLM call per chunk,
/// fanned through the provider's bounded-concurrency batch, one part file and
/// one append-only ledger row per chunk, so an over-cap slice is chunked
/// automatically rather than a dead-end error) — and return the composed
/// sections plus the honest footer. Message ids key the ledger; timestamps
/// only describe the block.
async fn summarise_delta_sections(
    cache_root: &Path,
    session_id: &str,
    messages: &[crate::RolloutMessage],
    from_id: u64,
    source_max: u64,
    requested_provider: Option<&str>,
) -> Result<SummariseOutcome, String> {
    let (first_ts, last_ts) = bounds(messages).unwrap_or_default();
    let slice = &messages[(from_id - 1) as usize..];
    if slice.is_empty() {
        // The caller asked to start past the session's end: everything is
        // covered, so the composition is the answer and no provider runs.
        let ledger = read_valid_ledger(cache_root, session_id, source_max);
        let mut sections = sections_from_ledger(&ledger);
        sections.push(Section {
            name: "summary_cache".to_string(),
            text: footer(&ledger, first_ts, last_ts),
        });
        return Ok(SummariseOutcome { from_id, sections });
    }

    // Render each message once (the clipped form is what the LLM sees) and
    // budget chunks on that rendered size, so a chunk's prompt is what the
    // per-call cap actually checks.
    let rendered: Vec<Option<String>> = slice.iter().map(crate::rollout::message_to_text).collect();
    let tokens: Vec<usize> = rendered
        .iter()
        .map(|r| r.as_deref().map(crate::estimate_tokens).unwrap_or(0))
        .collect();
    let ranges = chunk_ranges(&tokens, CHUNK_TARGET_TOKENS, CHUNK_OVERLAP_MESSAGES);

    // #143: the centralized key guard runs BEFORE provider construction on
    // every summary path — unknown name, uncompiled vendor, and
    // missing/EMPTY key all fail here with the setup text, never mid-flow.
    crate::mercury::check_provider_key(requested_provider)?;
    let provider = crate::provider_for(requested_provider).map_err(|e| format!("{e:#}"))?;
    let calls: Vec<(String, String)> = ranges
        .iter()
        .map(|&(start, end)| {
            let chunk = &slice[start..end];
            (
                crate::SYSTEM_PROMPT.to_string(),
                crate::build_structured_prompt(chunk),
            )
        })
        .collect();
    let summaries = provider
        .compact_batch_pairs(calls)
        .await
        .map_err(|e| format!("{} API error: {e:#}", provider.vendor()))?;

    // One part file + one append-only ledger row per chunk, each row carrying
    // the prompt figures actually sent for that chunk.
    for (&(start, end), text) in ranges.iter().zip(summaries.iter()) {
        let chunk = &slice[start..end];
        let chunk_from_id = from_id + start as u64;
        let (_, stats) = crate::build_structured_prompt_stats(chunk);
        append_block(
            cache_root,
            session_id,
            source_max,
            chunk_from_id,
            chunk,
            text,
            Some(&stats),
        )
        .map_err(|e| format!("summary cache write failed: {e}"))?;
    }

    let ledger = read_valid_ledger(cache_root, session_id, source_max);
    let mut sections = sections_from_ledger(&ledger);
    sections.push(Section {
        name: "summary_cache".to_string(),
        text: footer(&ledger, first_ts, last_ts),
    });
    Ok(SummariseOutcome { from_id, sections })
}

/// The cache footer: the part count and covered bounds, plus — per part — the
/// raw slice figures, the prompt figures actually sent, the clipping policy
/// in force, and the part's own size, so coverage is auditable without
/// reading the source (#134).
fn footer(ledger: &[Block], first_ts: String, last_ts: String) -> String {
    let mut out = format!("{} part(s), {first_ts} → {last_ts}", ledger.len());
    for (i, b) in ledger.iter().enumerate() {
        let part_bytes = std::fs::metadata(&b.part_file)
            .map(|m| m.len())
            .unwrap_or(0);
        out.push_str(&format!(
            "\npart {} (ids {}..{}): raw {} chars / {} est tokens -> prompt {} bytes / {} est tokens ({}) -> {} bytes",
            i + 1,
            b.from_id,
            b.to_id,
            b.chars,
            b.tokens_est,
            b.prompt_chars,
            b.prompt_tokens_est,
            crate::prompt::CLIP_POLICY_HUMAN,
            part_bytes
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RolloutMessage;

    fn msg(ts: Option<&str>, content: &str) -> RolloutMessage {
        RolloutMessage {
            role: "user".into(),
            content: content.into(),
            thinking: None,
            tool_calls_summary: vec![],
            tool_call_details: Vec::new(),
            tool_call_input: None,
            tool_call_id: None,
            tool_call_name: None,
            tool_call_output: None,
            model: None,
            timestamp: ts.map(str::to_string),
            injected: false,
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tr_summary_cache_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn bounds_take_the_first_and_last_timestamped_entries() {
        let msgs = vec![
            msg(Some("2026-10-18T10:00:00Z"), "a"),
            msg(None, "no ts is skipped for bounds"),
            msg(Some("2026-10-18T12:00:00Z"), "c"),
        ];
        let b = bounds(&msgs).unwrap();
        assert_eq!(
            b,
            ("2026-10-18T10:00:00Z".into(), "2026-10-18T12:00:00Z".into())
        );
    }

    #[test]
    fn a_session_without_timestamps_has_no_bounds() {
        assert_eq!(bounds(&[msg(None, "x")]), None);
    }

    #[test]
    fn expected_from_id_is_one_past_the_last_block_or_one() {
        assert_eq!(expected_from_id(&[]), 1, "no blocks start at 1");
        let blocks = vec![Block {
            from_id: 1,
            from_ts: "a".into(),
            to_id: 4,
            to_ts: "b".into(),
            user: 0,
            assistant: 0,
            tool: 0,
            thinking: 0,
            chars: 0,
            tokens_est: 0,
            part_file: PathBuf::from("p"),
            prompt_chars: 0,
            prompt_tokens_est: 0,
            clip: String::new(),
        }];
        assert_eq!(expected_from_id(&blocks), 5);
    }

    #[test]
    fn the_ledger_round_trips_ids_counts_and_drops_any_invalid_row() {
        let dir = scratch("ledger");
        let path = ledger_path(&dir, "ses_x");
        assert!(read_ledger(&path).is_empty(), "missing ledger is empty");

        let msgs = vec![
            msg(Some("2026-10-18T10:00:00Z"), "aaaa"),
            msg(Some("2026-10-18T11:00:00Z"), "bb"),
        ];
        let b1 = append_block(&dir, "ses_x", 100, 1, &msgs, "first summary", None).unwrap();
        assert_eq!(b1.from_id, 1);
        assert_eq!(b1.to_id, 2, "ids come from the slice's position, 1-based");
        assert_eq!(b1.chars, 6, "chars count the slice's content");

        let msgs2 = vec![msg(Some("2026-10-18T12:00:00Z"), "cccc")];
        let b2 = append_block(&dir, "ses_x", 100, 3, &msgs2, "delta summary", None).unwrap();
        assert_eq!(b2.to_id, 3);

        let ledger = read_ledger(&path);
        assert_eq!(ledger.len(), 2);
        assert_eq!(ledger[1].to_id, 3);
        assert_eq!(ledger[1].to_ts, "2026-10-18T12:00:00Z");
        assert_eq!(b1.part_file, ledger[0].part_file);
        let sections = sections_from_ledger(&ledger);
        assert!(
            sections[0]
                .name
                .contains("part 1: 2026-10-18T10:00:00Z → 2026-10-18T11:00:00Z (ids 1..2)"),
            "each part names its id range: {:?}",
            sections[0].name
        );
        assert_eq!(sections[0].text, "first summary");
        assert_eq!(sections[1].text, "delta summary");
        assert_eq!(b2.part_file.file_name().unwrap(), "part_003_003.md");

        // One malformed row reads as empty, and the read is NON-DESTRUCTIVE
        // (#154): the file is kept and the corruption is surfaced.
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(f, "old,format,row").unwrap();
        drop(f);
        assert!(
            read_ledger(&path).is_empty(),
            "a malformed row reads as empty"
        );
        assert!(
            path.exists(),
            "the malformed ledger file is KEPT on read (#154)"
        );
        let checked = read_ledger_checked(&path);
        assert!(checked.corrupt, "corruption is surfaced to the caller");
        assert!(checked.blocks.is_empty());
        // The write path resets it: a fresh append replaces the bad file.
        let msgs3 = vec![msg(Some("2026-10-18T13:00:00Z"), "ccc")];
        append_block(&dir, "ses_x", 100, 4, &msgs3, "after reset", None).unwrap();
        let back = read_ledger_checked(&path);
        assert!(
            !back.corrupt && back.blocks.len() == 1,
            "the write path resets a malformed ledger: {:?}",
            back.blocks
        );
    }

    /// #134: a block row carries the prompt actually sent (bytes + est
    /// tokens) and the clipping policy next to the raw slice figures; a
    /// legacy 11-column row still parses, with defaults for the new fields.
    /// Written RED.
    #[test]
    fn ledger_rows_carry_prompt_figures_and_clip_policy() {
        let dir = scratch("ledger_prompt_cols");
        let path = ledger_path(&dir, "ses_x");
        let msgs = vec![msg(Some("2026-10-18T10:00:00Z"), "aaaa")];
        let stats = crate::prompt::PromptStats {
            prompt_bytes: 1200,
            prompt_tokens_est: 300,
            raw_chars: 4,
            raw_tokens_est: 1,
            clipped_messages: 0,
            dropped_thinking_chars: 0,
            clip_policy: crate::prompt::CLIP_POLICY,
        };
        let b = append_block(&dir, "ses_x", 100, 1, &msgs, "s", Some(&stats)).unwrap();
        assert_eq!(b.prompt_chars, 1200);
        assert_eq!(b.prompt_tokens_est, 300);
        assert_eq!(b.clip, crate::prompt::CLIP_POLICY);
        let body = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            body.lines().next().unwrap().split(',').count(),
            14,
            "{body}"
        );

        let back = read_ledger(&path);
        assert_eq!(back[0].prompt_chars, 1200, "the new columns round-trip");
        assert_eq!(back[0].clip, crate::prompt::CLIP_POLICY);

        // A legacy 11-column row (no prompt columns) stays readable.
        let legacy = ledger_path(&dir, "ses_legacy");
        std::fs::write(
            &legacy,
            "1,2020-01-01T00:00:00Z,2,2020-01-01T01:00:00Z,1,0,0,0,40,10,/tmp/part.md\n",
        )
        .unwrap();
        let rows = read_ledger(&legacy);
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].prompt_chars, 0,
            "legacy rows default the new fields"
        );
        assert_eq!(rows[0].clip, crate::prompt::CLIP_POLICY);
    }

    /// Law 2 on the ledger: it is valid iff the session's source clock is
    /// covered by the ledger's own write clock (`source_max <= written_at`).
    /// Stale means absent — the files are dropped, not trusted. Written RED.
    #[test]
    fn ledger_validity_is_the_law2_clock_check() {
        let dir = scratch("ledger_validity");
        let msgs = vec![
            msg(Some("2026-10-18T10:00:00Z"), "a"),
            msg(Some("2026-10-18T11:00:00Z"), "b"),
        ];
        append_block(&dir, "ses_x", 100, 1, &msgs, "s", None).unwrap();
        assert!(
            ledger_valid(&dir, "ses_x", 100),
            "source covered by the write clock"
        );
        assert!(ledger_valid(&dir, "ses_x", 50));
        let st = status(&dir, "ses_x", &msgs, 100);
        assert_eq!(st.blocks.len(), 1, "{st:?}");
        assert!(st.tail.is_none());

        // Move the write clock behind the source clock: invalid means absent
        // to READERS — files are kept (reads are non-destructive, #154).
        std::fs::write(
            meta_path(&dir, "ses_x"),
            serde_json::json!({"written_at": 50u64, "source_max": 100u64}).to_string(),
        )
        .unwrap();
        assert!(!ledger_valid(&dir, "ses_x", 100), "stale ledger is invalid");
        assert!(
            ledger_path(&dir, "ses_x").exists(),
            "the stale ledger file is KEPT on read (#154)"
        );
        let st = status(&dir, "ses_x", &msgs, 100);
        assert!(st.blocks.is_empty(), "{st:?}");
        assert_eq!(st.tail.unwrap().from_id, 1, "coverage restarts at 1");
    }

    /// #133: chunk boundaries are size-bounded message ranges with a small
    /// overlap, and always make progress. Written RED.
    #[test]
    fn chunk_ranges_are_size_bounded_with_small_overlap() {
        // Ten messages of 100 est tokens each, target 250: chunks of at most
        // 3 messages (300 <= budget boundary), overlap of 1.
        let tokens: Vec<usize> = vec![100; 10];
        let ranges = chunk_ranges(&tokens, 300, 1);
        assert_eq!(ranges, vec![(0, 3), (2, 5), (4, 7), (6, 9), (8, 10)]);
        for w in ranges.windows(2) {
            assert_eq!(
                w[0].1 - CHUNK_OVERLAP_MESSAGES,
                w[1].0,
                "overlap of {CHUNK_OVERLAP_MESSAGES}"
            );
        }

        // A single small slice is one chunk — the one-call path is unchanged.
        assert_eq!(chunk_ranges(&[10, 20], 250, 1), vec![(0, 2)]);
        // A single message bigger than the target is its own chunk (progress).
        assert_eq!(chunk_ranges(&[10_000], 250, 1), vec![(0, 1)]);
        assert_eq!(chunk_ranges(&[10_000, 5], 250, 1), vec![(0, 1), (1, 2)]);
        assert_eq!(chunk_ranges(&[], 250, 1), Vec::<(usize, usize)>::new());
    }
}
