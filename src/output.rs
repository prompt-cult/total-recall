//! Textual, per-tool output rendering (GH #89 laws 4-5) and the shared cap.
//!
//! Law 5: every tool picks its OWN obvious textual form — a markdown listing
//! for `list_sessions`, a delimited conversation view for the extract tools,
//! bullet hits for `search`, named sections for the summary tools. There is no
//! unified output schema and no JSON record-array envelope; the MCP modality
//! JSON-escapes whatever text comes back (law 4 — a crate call, not a design
//! input).
//!
//! Law 0 + law 3: every output is capped by [`crate::report_cap::cap_text`].
//! Over the cap the whole text overflows to a private file and the return is
//! cut at a line boundary with an EOF marker carrying the `file://` pointer
//! to the whole and the explicit `next_offset` continuation line. Every
//! per-record clip carries its `sid://<session>?record=<record-key>` pointer
//! to the full record.
//!
//! Paging contract (#149/#140): windowed outputs state
//! `records {start}..{end} of {total}` and `next_offset: {end}` (or
//! `next_offset: none — fully covered`) in their header; pass `offset =
//! next_offset` to continue. `offset` omitted means the most recent `limit`
//! records (the tail), and the header always says so explicitly.

use crate::bound;
use crate::rollout::{ListingRow, RolloutEntry, RolloutMessage, SessionProfile};
use crate::search::{Hit, SearchOutcome};
use crate::summary_cache::{CacheStatus, SummariseOutcome};

/// One rendered line of a delimited view, cut at `max_bytes` with the
/// law-3 pointer to the full record when clipped.
fn clip_line(text: &str, max_bytes: usize, pointer: Option<&str>) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let dropped = text.len() - end;
    match pointer {
        Some(p) => format!(
            "{}… [clipped {dropped} bytes — full record: {p}]",
            &text[..end]
        ),
        None => format!("{}… [clipped {dropped} bytes]", &text[..end]),
    }
}

/// The paging header shared by every windowed text output (#149): the exact
/// range shown and the explicit continuation offset.
pub fn paging_header(total: usize, start: usize, end: usize) -> String {
    let next = if end < total {
        format!("next_offset: {end}")
    } else {
        "next_offset: none — fully covered".to_string()
    };
    format!("records {start}..{end} of {total} — {next}")
}

/// `list_sessions`: a markdown bullet list, one line per session, most recent
/// first. #140: real paging via `offset`/`limit` over the listed rows.
pub fn render_listing(
    window_count: usize,
    hours: u64,
    all: bool,
    directory: Option<&str>,
    rows: &[ListingRow],
    offset: usize,
    limit: usize,
) -> String {
    let total = rows.len();
    let (start, end) = bound::window(total, Some(offset), limit);
    let mut out = format!(
        "# list_sessions — window: {hours}h | all: {all} | directory: {} | window_count: {window_count} | {}\n",
        directory.unwrap_or("-"),
        paging_header(total, start, end),
    );
    for row in &rows[start..end] {
        let model = row
            .model
            .as_ref()
            .map(|m| serde_json::to_string(m).unwrap_or_default())
            .unwrap_or_default();
        out.push_str(&format!(
            "- {} | {} | {} → {} | u{} a{} t{} | compaction: {} | children: {} | model: {} | {}\n",
            row.session_id,
            row.title,
            row.start_time,
            row.end_time,
            row.user_count,
            row.assistant_count,
            row.tool_count,
            row.has_compaction,
            row.child_session_count,
            if model.is_empty() { "-" } else { &model },
            row.directory.clone().unwrap_or_default(),
        ));
    }
    out
}

/// `search`: bullet hits, relevance-ordered, with the scope summary on top.
pub fn render_search(outcome: &SearchOutcome) -> String {
    let mut out = format!(
        "# search — query: {:?} — {} selected, {} searched, {} with hits\n",
        outcome.query,
        outcome.sessions_selected,
        outcome.sessions_searched,
        outcome.sessions_with_hits
    );
    if !outcome.unmatched.is_empty() {
        out.push_str(&format!(
            "# unmatched session ids: {}\n",
            outcome.unmatched.join(", ")
        ));
    }
    if !outcome.unreadable.is_empty() {
        out.push_str(&format!(
            "# unreadable: {}\n",
            outcome.unreadable.join(", ")
        ));
    }
    if !outcome.unindexed.is_empty() {
        out.push_str(&format!(
            "# unindexed: {} - see fast-check\n",
            outcome.unindexed.join(", ")
        ));
    }
    for hit in &outcome.hits {
        out.push_str(&format!(
            "- {:.4} | {} | {} | {}{} | {}\n",
            hit.score,
            hit.session_id,
            hit.timestamp,
            hit.role.to_uppercase(),
            if hit.in_thinking { " [thinking]" } else { "" },
            hit.fragment.replace('\n', " "),
        ));
    }
    out
}

/// `profile_session`: a markdown profile card with the interesting events as
/// bullets.
pub fn render_profile(harness: &str, profile: &SessionProfile) -> String {
    let mut out = format!(
        "# profile — {} ({harness})\nfile_size: {} | line_count: {} | first_ts: {} | last_ts: {}\n",
        profile.session_id,
        profile.file_size,
        profile.line_count,
        profile.first_ts.as_deref().unwrap_or("-"),
        profile.last_ts.as_deref().unwrap_or("-"),
    );
    let mut counts: Vec<(&String, &u64)> = profile.role_counts.iter().collect();
    counts.sort();
    out.push_str(&format!(
        "role_counts: {}\n",
        counts
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(" ")
    ));
    if let Some(model) = &profile.model {
        out.push_str(&format!(
            "model: {}\n",
            serde_json::to_string(model).unwrap_or_default()
        ));
    }
    out.push_str("events:\n");
    for ev in &profile.interesting_events {
        out.push_str(&format!(
            "- line {} | {:?} | {} (gap {})\n",
            ev.line_number, ev.event_type, ev.summary, ev.gap_lines
        ));
    }
    out
}

/// The delimited conversation view behind `extract_messages` /
/// `extract_user_messages`: one `--- #N [ROLE] ts ---` block per message.
/// Clamped messages carry the `sid://` pointer to their full record (law 3).
#[allow(clippy::too_many_arguments)]
pub fn render_messages(
    tool: &str,
    session_id: &str,
    harness: &str,
    full: bool,
    stream_total: usize,
    messages: &[RolloutMessage],
    record_keys: &[String],
    window_start_in_stream: usize,
    start: usize,
    end: usize,
    max_record_bytes: usize,
) -> String {
    let mut out = format!(
        "# {tool} — session {session_id} ({harness}) | full: {full} | {}\n",
        paging_header(
            stream_total,
            window_start_in_stream + start,
            window_start_in_stream + end
        )
    );
    for (i, m) in messages[start..end].iter().enumerate() {
        let record_key = record_keys
            .get(window_start_in_stream + start + i)
            .cloned()
            .unwrap_or_else(|| (window_start_in_stream + start + i).to_string());
        let pointer =
            crate::read_pipeline::pointer_for_record(session_id, &record_key).unwrap_or_default();
        let ts = m.timestamp.as_deref().unwrap_or("-");
        out.push_str(&format!(
            "--- #{} [{}] {} ---\n",
            window_start_in_stream + start + i + 1,
            m.role.to_uppercase(),
            ts
        ));
        if let Some(model) = &m.model {
            out.push_str(&format!(
                "model: {}\n",
                serde_json::to_string(model).unwrap_or_default()
            ));
        }
        let mut body = m.content.clone();
        for c in &m.tool_calls_summary {
            body.push_str(&format!("\n  call -> {c}"));
        }
        for d in &m.tool_call_details {
            body.push_str(&format!(
                "\n  call {} id={} input={}",
                d.name,
                d.id.as_deref().unwrap_or("-"),
                serde_json::to_string(&d.input).unwrap_or_default()
            ));
        }
        if let Some(input) = &m.tool_call_input {
            body.push_str(&format!(
                "\n  tool_call_input={}",
                serde_json::to_string(input).unwrap_or_default()
            ));
        }
        if let (Some(name), Some(id)) = (&m.tool_call_name, &m.tool_call_id) {
            body.push_str(&format!("\n  result_of={name} id={id}"));
        }
        out.push_str(&clip_line(&body, max_record_bytes, Some(&pointer)));
        out.push('\n');
        if let Some(t) = &m.thinking {
            let think = clip_line(t, max_record_bytes, Some(&pointer));
            out.push_str(&format!("[thinking] {}\n", think));
        }
    }
    out
}

/// The delimited entry view behind `extract_by_type`: one
/// `--- #N type=… ts=… ---` block per entry with its record as compact JSON.
#[allow(clippy::too_many_arguments)]
pub fn render_entries(
    session_id: &str,
    harness: &str,
    full: bool,
    selected_types: &[String],
    notes: &[String],
    window: &crate::rollout::CompactionWindow,
    entries: &[&RolloutEntry],
    record_keys: &[String],
    start: usize,
    end: usize,
    max_record_bytes: usize,
) -> String {
    let total = entries.len();
    let mut out = format!(
        "# extract_by_type — session {session_id} ({harness}) | full: {full} | types: {} | {}\n",
        selected_types.join(","),
        paging_header(total, start, end)
    );
    if !full && window.begins_at_compaction {
        out.push_str(&format!(
            "# window: begins at the last compaction — {} pre-compaction message(s) elided; pass full=true for the whole session\n",
            window.elided_messages
        ));
    }
    for note in notes {
        out.push_str(&format!("# note: {note}\n"));
    }
    for (i, e) in entries[start..end].iter().enumerate() {
        // Law 3: the clip's pointer names the source message's record key;
        // folded derived kinds (no single source record) fall back to the
        // entry's own ordinal.
        let key_source = e.msg_index.unwrap_or(e.index);
        let record_key = record_keys
            .get(key_source)
            .cloned()
            .unwrap_or_else(|| key_source.to_string());
        let pointer =
            crate::read_pipeline::pointer_for_record(session_id, &record_key).unwrap_or_default();
        let ts = e.timestamp.as_deref().unwrap_or("-");
        out.push_str(&format!(
            "--- #{} type={} ts={} ---\n",
            start + i + 1,
            e.entry_type,
            ts
        ));
        let record = crate::rollout::public_entry_record(&e.record);
        let text = serde_json::to_string(&record).unwrap_or_default();
        out.push_str(&clip_line(&text, max_record_bytes, Some(&pointer)));
        out.push('\n');
    }
    out
}

/// `summary_cache` / `cache_delete_latest`: the blocks as bullets carrying the
/// honest raw→prompt accounting, plus the tail.
pub fn render_cache_status(tool: &str, status: &CacheStatus) -> String {
    let mut out = format!(
        "# {tool} — {}\nclip_policy: {}\n",
        status.session_id,
        crate::prompt::CLIP_POLICY_HUMAN
    );
    if status.ledger_corrupt {
        out.push_str("# note: the summary ledger is malformed and was read as empty; the file is kept for inspection (#154)\n");
    }
    out.push_str("blocks:\n");
    for (i, b) in status.blocks.iter().enumerate() {
        let part_bytes = std::fs::metadata(&b.part_file)
            .map(|m| m.len())
            .unwrap_or(0);
        out.push_str(&format!(
            "- part {} (ids {}..{}): {} → {} | raw {} chars / {} est tokens -> prompt {} bytes / {} est tokens ({}) -> {} bytes | {}\n",
            i + 1,
            b.from_id,
            b.to_id,
            b.from_ts,
            b.to_ts,
            b.chars,
            b.tokens_est,
            b.prompt_chars,
            b.prompt_tokens_est,
            b.clip,
            part_bytes,
            b.part_file.display(),
        ));
    }
    match &status.tail {
        Some(t) => out.push_str(&format!(
            "tail: from_id={} from_ts={} count={} u{} a{} t{} think{} chars={} tokens_est={}\n",
            t.from_id,
            t.from_ts.as_deref().unwrap_or("-"),
            t.count,
            t.user,
            t.assistant,
            t.tool,
            t.thinking,
            t.chars,
            t.tokens_est,
        )),
        None => out.push_str("tail: fully covered\n"),
    }
    out
}

/// `summarise_from`: the composed sections as markdown, with the call's meta
/// on top.
pub fn render_summarise(tool: &str, outcome: &SummariseOutcome, session_id: &str) -> String {
    let mut out = format!(
        "# {tool} — session {session_id} | from_id: {}\n",
        outcome.from_id
    );
    for section in &outcome.sections {
        if section.name == "summary_cache" {
            out.push_str(&format!("\n---\nsummary cache: {}\n", section.text));
        } else if section.name == "summary" {
            out.push_str(&format!("\n{}\n", section.text));
        } else {
            out.push_str(&format!("\n### {}\n\n{}\n", section.name, section.text));
        }
    }
    out
}

/// `prior_period_summary`: the timing map as `key: value` lines under a
/// header, then the named sections as markdown.
pub fn render_prior_period(
    session_id: &str,
    timing: &serde_json::Map<String, serde_json::Value>,
    sections: &[(String, String)],
) -> String {
    let mut out = format!("# prior_period_summary — session {session_id}\n");
    for (k, v) in timing {
        out.push_str(&format!(
            "{k}: {}\n",
            serde_json::to_string(v).unwrap_or_default()
        ));
    }
    for (name, text) in sections {
        out.push_str(&format!("\n### {name}\n\n{text}\n"));
    }
    out
}

/// `chat`: the reply text with the usage line under it.
pub fn render_chat(
    model: &str,
    max_tokens: u32,
    text: &str,
    elapsed_s: f64,
    usage: &str,
    finish_reason: &str,
) -> String {
    format!(
        "# chat — model: {model} | max_tokens: {max_tokens}\n\n{text}\n\n---\nelapsed_s: {elapsed_s:.3} | tokens: {usage} | finish_reason: {finish_reason}\n"
    )
}

/// `harness`: the binding is the whole payload.
pub fn render_harness(harness: &str) -> String {
    format!("harness: {harness}\n")
}

/// A search hit, rendered for tests that need one line.
pub fn render_hit(hit: &Hit) -> String {
    render_search(&SearchOutcome {
        query: String::new(),
        sessions_selected: 0,
        sessions_searched: 0,
        sessions_with_hits: 0,
        unmatched: vec![],
        unreadable: vec![],
        unindexed: vec![],
        hits: vec![hit.clone()],
    })
}
