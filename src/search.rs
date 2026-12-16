//! Full-text search re-homed onto the read pipeline (GH #89 law 7): there
//! is no per-session full-text shadow index anymore — the tantivy machinery
//! is deleted. Search selects sessions from the LIVE session map (law 1),
//! runs each selected session through the columnar read-through (laws 2,
//! 6-7 — one stat call when the intermediate is fresh, a whole rebuild when
//! not), then matches the query tokens against the store's messages
//! directly (the fast query against the underlying store, law 7) and ranks
//! by token-occurrence count.
//!
//! The outcome shape is unchanged: relevance-ordered hits plus the counts the
//! record stream's meta record carries. What changed is the machinery under
//! it: no index to build, rebuild, mark stale or report corrupt — a session
//! that cannot be read is named in `unreadable`, never silently skipped.

use crate::read_pipeline::ReadPipeline;
use crate::rollout::{RolloutAdapter, SessionSummary};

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
/// read and scanned (#141) — the rest are named with their error in
/// `unreadable`, never silently counted as searched.
#[derive(Debug)]
pub struct SearchOutcome {
    pub query: String,
    pub sessions_selected: usize,
    pub sessions_searched: usize,
    pub sessions_with_hits: usize,
    pub unmatched: Vec<String>,
    pub unreadable: Vec<String>,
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

/// Search the selected sessions through the read pipeline: each session is
/// read through its per-harness columnar intermediate (live map + clock
/// check + whole rebuild when stale), then matched against the store's
/// messages. Top 10 hits per session, merged and ordered by score.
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
    let tokens = query_tokens(query);
    let mut hits: Vec<Hit> = Vec::new();
    let mut unreadable: Vec<String> = Vec::new();
    let mut sessions_with_hits = 0usize;
    let mut sessions_searched = 0usize;

    for summary in &selected {
        // Laws 1/2/6-7: the read-through — live map, clock check, fresh
        // reuse or whole rebuild — before the store scan.
        let messages = match pipeline.read_through(&summary.session_id) {
            Ok(_) => adapter.read_session_mmap(&summary.session_id),
            Err(e) => {
                unreadable.push(format!("{}: {e}", summary.session_id));
                continue;
            }
        };
        let messages = match messages {
            Ok(m) => m,
            Err(e) => {
                unreadable.push(format!("{}: {e}", summary.session_id));
                continue;
            }
        };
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

    Ok(SearchOutcome {
        query: query.to_string(),
        sessions_selected: selected.len(),
        sessions_searched,
        sessions_with_hits,
        unmatched,
        unreadable,
        hits,
    })
}
