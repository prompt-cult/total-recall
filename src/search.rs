//! Full-text search over the indexed store (GH #89 law 7, amended by
//! GH #170): there is no per-session full-text shadow index anymore — the
//! tantivy machinery is deleted — and the search pass does NOT auto-index.
//! Search selects sessions from the LIVE session map (law 1), reads a
//! selected session's messages only when the per-harness columnar
//! intermediate covers its source clock (laws 2, 6-7 — the indexed store;
//! stale means absent means unindexed), then matches the query tokens
//! against those messages directly (the fast query against the underlying
//! store, law 7) and ranks by token-occurrence count.
//!
//! A session that cannot be read is named in `unreadable`, never silently
//! skipped; a readable session with no fresh intermediate is named in
//! `unindexed` — and when every selected session is unindexed the search
//! FAILS with the house `unindexed session … - see fast-check (or index it)`
//! error instead of returning empty results. Index a session through any
//! read-through; for live sessions prefer `fast-check` with simple literal
//! strings — a live session goes stale the moment it keeps growing.

use crate::read_pipeline::{ColumnarStore, ReadPipeline};
use crate::rollout::{RolloutAdapter, SessionSummary, unindexed_session_error};

/// One search hit: the score is the token-occurrence count in the matched
/// message (content plus thinking); `in_thinking` marks a hit that matched
/// only the message's thinking content.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Hit {
    pub score: f32,
    pub session_id: String,
    pub timestamp: String,
    pub role: String,
    pub fragment: String,
    pub in_thinking: bool,
}

/// The structured search outcome behind the `search` tool: relevance-ordered
/// hits plus the counts the header carries. `sessions_selected` is how many
/// the selector matched; `sessions_searched` counts only sessions actually
/// read, indexed and scanned (#141) — unreadable ones are named with their
/// error in `unreadable` and readable ones with no fresh intermediate are
/// named in `unindexed` (see fast-check), never silently skipped.
#[derive(Debug)]
pub struct SearchOutcome {
    pub query: String,
    pub sessions_selected: usize,
    pub sessions_searched: usize,
    pub sessions_with_hits: usize,
    pub unmatched: Vec<String>,
    pub unreadable: Vec<String>,
    pub unindexed: Vec<String>,
    pub hits: Vec<Hit>,
}

/// Resolve a (possibly partial) session id against the adapter's session list,
/// most recent match wins. Empty id = most recent session. Returns the selected
/// summaries and the unmatched partials.
pub fn select_sessions(
    adapter: &dyn RolloutAdapter,
    sessions: &[String],
    hours_back: u64,
    directory: Option<&str>,
) -> (Vec<SessionSummary>, Vec<String>) {
    let listing = adapter.list_sessions_scoped(hours_back, directory);
    let mut selected: Vec<SessionSummary> = Vec::new();
    let mut unmatched: Vec<String> = Vec::new();

    if sessions.is_empty() {
        selected = listing.sessions;
    } else {
        for partial in sessions {
            let found = listing.sessions.iter().find(|summary| {
                summary.session_id == *partial
                    || summary.aliases.iter().any(|alias| alias == partial)
            });
            let found = found.or_else(|| {
                listing.sessions.iter().find(|summary| {
                    summary.session_id.contains(partial)
                        || summary.aliases.iter().any(|alias| alias.contains(partial))
                })
            });
            if let Some(found) = found {
                if !selected.iter().any(|s| s.session_id == found.session_id) {
                    selected.push(found.clone());
                }
            } else {
                unmatched.push(partial.clone());
            }
        }
    }

    (selected, unmatched)
}

/// Lowercased alphanumeric query tokens.
fn query_tokens(query: &str) -> Vec<String> {
    query
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_string())
        .collect()
}

/// A `window`-byte fragment around the first token occurrence.
fn fragment_for(text: &str, tokens: &[String], window: usize) -> String {
    let lower = text.to_lowercase();
    let mut pos = 0usize;
    for token in tokens {
        if let Some(p) = lower.find(token) {
            pos = p;
            break;
        }
    }
    let mut start = pos.saturating_sub(window / 4);
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    let mut end = (pos + window).min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    if start > end {
        start = end;
    }
    text[start..end].to_string()
}

/// How many times any query token occurs in `text` (case-insensitive).
fn occurrences(text: &str, tokens: &[String]) -> usize {
    let lower = text.to_lowercase();
    tokens
        .iter()
        .map(|t| lower.matches(t.as_str()).count())
        .sum()
}

/// Search the selected sessions over the indexed store: each selected
/// session must have a per-harness columnar intermediate covering its source
/// clock (law 2) — search never builds one — before its messages are
/// matched. Top 10 hits per session, merged and ordered by score. When every
/// selected session is out of the indexed store the search fails with the
/// house `unindexed session` error instead of returning empty results.
pub fn search(
    adapter: &dyn RolloutAdapter,
    sessions: &[String],
    query: &str,
    hours_back: u64,
    directory: Option<&str>,
) -> Result<SearchOutcome, String> {
    if query.trim().is_empty() {
        return Err("search requires a non-empty `query`".to_string());
    }

    let (selected, unmatched) = select_sessions(adapter, sessions, hours_back, directory);
    let pipeline = ReadPipeline::new(adapter);
    let store = ColumnarStore::new(adapter.intermediate_root(), adapter.name());
    let tokens = query_tokens(query);
    let mut hits: Vec<Hit> = Vec::new();
    let mut unreadable: Vec<String> = Vec::new();
    let mut unindexed: Vec<String> = Vec::new();
    let mut sessions_with_hits = 0usize;
    let mut sessions_searched = 0usize;

    for summary in &selected {
        // A session whose payload cannot be read is `unreadable` (#141),
        // whatever its index state — never silently skipped.
        let messages = match adapter.read_session_mmap(&summary.session_id) {
            Ok(m) => m,
            Err(e) => {
                unreadable.push(format!("{}: {e}", summary.session_id));
                continue;
            }
        };
        // Search reads only the indexed store (GH #170): the per-harness
        // intermediate must cover the source clock (law 2 — stale means
        // absent means unindexed). No auto-indexing on the search pass.
        let source_max = pipeline.source_max(&summary.session_id);
        if !store.is_valid(&summary.session_id, source_max) {
            unindexed.push(summary.session_id.clone());
            continue;
        }
        // Counted only once the session actually read and scanned (#141).
        sessions_searched += 1;

        let mut session_hits: Vec<Hit> = Vec::new();
        for m in &messages {
            let content_hits = occurrences(&m.content, &tokens);
            let thinking_hits = m
                .thinking
                .as_deref()
                .map(|t| occurrences(t, &tokens))
                .unwrap_or(0);
            let score = content_hits + thinking_hits;
            if score == 0 {
                continue;
            }
            let in_thinking = content_hits == 0 && thinking_hits > 0;
            let text = if in_thinking {
                m.thinking.clone().unwrap_or_default()
            } else {
                m.content.clone()
            };
            session_hits.push(Hit {
                score: score as f32,
                session_id: summary.session_id.clone(),
                timestamp: m.timestamp.clone().unwrap_or_default(),
                role: m.role.clone(),
                fragment: fragment_for(&text, &tokens, 200),
                in_thinking,
            });
        }
        session_hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        session_hits.truncate(10);
        if !session_hits.is_empty() {
            sessions_with_hits += 1;
        }
        hits.extend(session_hits);
    }

    hits.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    // Search must never answer empty results because nothing was indexed:
    // when every selected session is out of the indexed store — the selected
    // session, or every session of its directory / hours window — fail with
    // the house error instead (GH #170).
    if !selected.is_empty() && unindexed.len() == selected.len() {
        return Err(unindexed_session_error(&unindexed));
    }

    Ok(SearchOutcome {
        query: query.to_string(),
        sessions_selected: selected.len(),
        sessions_searched,
        sessions_with_hits,
        unmatched,
        unreadable,
        unindexed,
        hits,
    })
}
