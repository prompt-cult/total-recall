//! Pi adapter.
//!
//! Reads the store the Pi harness (pi, the coding-agent harness) writes:
//!
//! ```text
//! ~/.pi/agent/sessions/<project-slug>/<ISOts>_<uuid>.jsonl
//! ```
//!
//! One JSONL file per session, one typed JSON record per line. The record
//! types observed in a live store: `session` (one, first — carries the id,
//! the working directory and the store version), `model_change`,
//! `thinking_level_change`, `context_edit`, and `message` — the chat stream.
//! A `message` record wraps its payload as `message`:
//!
//! - `role` `system` — harness scaffolding (preamble/tools) — skipped,
//! - `role` `user` — the user turn (content parts of type `text`),
//! - `role` `assistant` — assistant turns: `text` parts become the message,
//!   `thinking` parts become the reasoning payload, `toolCall` parts become
//!   tool-call summaries,
//! - `role` `toolResult` — a tool execution result (content `text` parts),
//!   carrying the tool name and id in the record metadata.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::{
    BackendKind, EventType, InterestingEvent, ModelChange, ModelIdentity, PI_ROOT_ENV_VAR,
    ReadResult, RolloutAdapter, RolloutMessage, SessionListing, SessionProfile, SessionSummary,
    ToolCallDetail, directory_passes, listing_by_mtime, mmap_error, mtime_in_window,
    no_session_error, pair_tool_results, read_error, resolve_root, slice_from_markers,
    summarize_tool_call,
};

/// The UUID in a session filename: `<ISOts>_<uuid>.jsonl`.
fn uuid_from_filename(name: &str) -> Option<String> {
    let stem = name.strip_suffix(".jsonl")?;
    let uuid = stem.rsplit('_').next()?;
    let tokens: Vec<&str> = uuid.split('-').collect();
    if tokens.len() != 5 {
        return None;
    }
    let lens = [8usize, 4, 4, 4, 12];
    for (tok, want) in tokens.iter().zip(lens) {
        if tok.len() != want || !tok.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
    }
    Some(tokens.join("-"))
}

/// The `text` of each content part that carries one.
fn parts_text(content: &serde_json::Value) -> String {
    match content {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// The joined `thinking` payloads of an assistant message.
fn parts_thinking(content: &serde_json::Value) -> Option<String> {
    let parts = content.as_array()?;
    let joined = parts
        .iter()
        .filter_map(|p| p.get("thinking").and_then(|t| t.as_str()))
        .collect::<Vec<_>>()
        .join("\n");
    (!joined.is_empty()).then_some(joined)
}

/// The native tool calls of an assistant message (`toolCall` parts).
fn parts_tool_calls(content: &serde_json::Value) -> Vec<ToolCallDetail> {
    let Some(parts) = content.as_array() else {
        return Vec::new();
    };
    parts
        .iter()
        .filter(|p| p.get("type").and_then(|t| t.as_str()) == Some("toolCall"))
        .filter_map(|p| {
            let name = p.get("name").and_then(|n| n.as_str())?;
            Some(ToolCallDetail {
                id: p.get("id").and_then(|id| id.as_str()).map(String::from),
                name: name.to_string(),
                input: p
                    .get("arguments")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null),
            })
        })
        .collect()
}

/// Normalize one raw rollout record into a [`RolloutMessage`]. Records that
/// are not part of the chat stream (`session`, model/thinking-level changes,
/// context edits, system scaffolding) map to `None`.
fn record_to_message(record: &serde_json::Value) -> Option<RolloutMessage> {
    if record.get("type").and_then(|t| t.as_str()) == Some("compaction") {
        return Some(RolloutMessage {
            role: "user".to_string(),
            content: "context compaction".to_string(),
            timestamp: record
                .get("timestamp")
                .and_then(|timestamp| timestamp.as_str())
                .map(String::from),
            injected: true,
            ..Default::default()
        });
    }
    if record.get("type").and_then(|t| t.as_str()) != Some("message") {
        return None;
    }
    let inner = record.get("message")?;
    let role = inner.get("role").and_then(|r| r.as_str())?;
    if role == "system" {
        return None;
    }
    let timestamp = record
        .get("timestamp")
        .and_then(|t| t.as_str())
        .map(String::from);
    let raw_content = inner
        .get("content")
        .cloned()
        .unwrap_or(serde_json::Value::Null);

    let injected = inner
        .get("injected")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if role == "user"
        && injected
        && inner
            .get("content")
            .and_then(|content| content.as_str())
            .is_some_and(|content| content.contains("context compaction"))
    {
        return Some(RolloutMessage {
            role: "user".to_string(),
            content: "context compaction".to_string(),
            timestamp,
            injected: true,
            ..Default::default()
        });
    }
    let (normalized_role, content, thinking, tool_call_details, tool_calls_summary) = match role {
        "user" => (
            "user",
            parts_text(&raw_content),
            None,
            Vec::new(),
            Vec::new(),
        ),
        "assistant" => {
            let details = parts_tool_calls(&raw_content);
            let summaries = details
                .iter()
                .map(|call| summarize_tool_call(&call.name, &call.input.to_string()))
                .collect();
            (
                "assistant",
                parts_text(&raw_content),
                parts_thinking(&raw_content),
                details,
                summaries,
            )
        }
        "toolResult" => (
            "tool",
            parts_text(&raw_content),
            None,
            Vec::new(),
            Vec::new(),
        ),
        _ => return None,
    };

    Some(RolloutMessage {
        role: normalized_role.to_string(),
        content,
        thinking,
        tool_calls_summary,
        tool_call_details,
        tool_call_id: if role == "toolResult" {
            inner
                .get("toolCallId")
                .and_then(|id| id.as_str())
                .map(String::from)
        } else {
            None
        },
        tool_call_name: if role == "toolResult" {
            inner
                .get("toolName")
                .and_then(|name| name.as_str())
                .map(String::from)
        } else {
            None
        },
        tool_call_output: if role == "toolResult" {
            Some(raw_content)
        } else {
            None
        },
        model: (normalized_role == "assistant")
            .then(|| ModelIdentity::from_pi_message(inner))
            .flatten(),
        timestamp,
        injected,
        ..Default::default()
    })
}

/// Tally one line for listing/profile counts. Mirrors the message-stream
/// role rules exactly so list counts and read/profile counts agree.
#[derive(Default)]
struct LineStats {
    user: u64,
    assistant: u64,
    tool: u64,
    compacted: bool,
    model: Option<ModelIdentity>,
}

impl LineStats {
    fn tally(&mut self, record: &serde_json::Value) {
        if record.get("type").and_then(|t| t.as_str()) == Some("compaction") {
            self.compacted = true;
            return;
        }
        if record.get("type").and_then(|t| t.as_str()) == Some("model_change") {
            let model = ModelIdentity {
                id: record
                    .get("modelId")
                    .and_then(|model| model.as_str())
                    .map(String::from),
                provider_id: record
                    .get("provider")
                    .and_then(|provider| provider.as_str())
                    .map(String::from),
                variant: None,
            };
            self.model = (model.id.is_some() || model.provider_id.is_some()).then_some(model);
            return;
        }
        let Some(inner) = record.get("message") else {
            return;
        };
        // Assistant records carry the physical model used for that message;
        // session metadata records only the explicit selected-model event.
        let injected = inner
            .get("injected")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        match inner.get("role").and_then(|r| r.as_str()) {
            Some("user")
                if injected
                    && parts_text(inner.get("content").unwrap_or(&serde_json::Value::Null))
                        .contains("context compaction") =>
            {
                self.compacted = true;
            }
            Some("user") if !injected => self.user += 1,
            Some("assistant") => self.assistant += 1,
            Some("toolResult") => self.tool += 1,
            _ => {}
        }
    }
}

/// Parse a full rollout payload into the normalized message stream.
fn parse_jsonl(data: &[u8]) -> Vec<RolloutMessage> {
    let text = String::from_utf8_lossy(data);
    let mut messages = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<serde_json::Value>(line) {
            Ok(v) => {
                if let Some(m) = record_to_message(&v) {
                    messages.push(m);
                }
            }
            Err(e) => tracing::warn!("pi rollout: skipping unparseable line {}: {e}", i + 1),
        }
    }
    pair_tool_results(&mut messages);
    messages
}

fn parse_jsonl_mmap(path: &Path) -> ReadResult<Vec<RolloutMessage>> {
    let file = std::fs::File::open(path).map_err(|e| read_error(path, &e))?;
    let mmap = unsafe { memmap2::Mmap::map(&file) }.map_err(|e| mmap_error(path, &e))?;
    Ok(parse_jsonl(&mmap[..]))
}

/// Full-file stats for one rollout (exact counts, one read).
fn file_stats(path: &Path) -> ReadResult<(LineStats, u64)> {
    let data = std::fs::read(path).map_err(|e| read_error(path, &e))?;
    let text = String::from_utf8_lossy(&data);
    let mut stats = LineStats::default();
    let mut lines = 0u64;
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        lines += 1;
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
            stats.tally(&v);
        }
    }
    Ok((stats, lines))
}

/// The first and last record timestamps of a rollout: reads the file head and
/// tail only, never the body.
fn first_last_timestamps(path: &Path) -> (Option<String>, Option<String>) {
    let read_ts = |data: &[u8], want_last: bool| -> Option<String> {
        let text = String::from_utf8_lossy(data);
        let line = if want_last {
            text.lines().rev().find(|l| !l.trim().is_empty())
        } else {
            text.lines().find(|l| !l.trim().is_empty())
        }?;
        let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
        v.get("timestamp")
            .and_then(|t| t.as_str())
            .map(String::from)
    };

    let first = std::fs::read(path).ok().and_then(|d| read_ts(&d, false));
    let last = std::fs::File::open(path).ok().and_then(|f| {
        let len = f.metadata().ok()?.len();
        use std::io::{Read, Seek, SeekFrom};
        let start = len.saturating_sub(128 * 1024);
        let mut buf = vec![0u8; (len - start) as usize];
        let mut f = f;
        f.seek(SeekFrom::Start(start)).ok()?;
        f.read_exact(&mut buf).ok()?;
        read_ts(&buf, true)
    });
    (first, last)
}

/// The working directory of a rollout, from its `session` record (first
/// line). Used as the listing `directory` for scoped listings.
fn session_meta_directory(path: &Path) -> Option<String> {
    let data = std::fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&data);
    let first = text.lines().find(|l| !l.trim().is_empty())?;
    let v: serde_json::Value = serde_json::from_str(first.trim()).ok()?;
    v.get("cwd").and_then(|c| c.as_str()).map(String::from)
}

fn session_meta_title(path: &Path) -> Option<String> {
    let data = std::fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&data);
    let first = text.lines().find(|line| !line.trim().is_empty())?;
    let value: serde_json::Value = serde_json::from_str(first.trim()).ok()?;
    ["title", "name"]
        .iter()
        .find_map(|key| value.get(*key).and_then(|title| title.as_str()))
        .map(String::from)
}

pub struct PiAdapter {
    root: PathBuf,
}

impl PiAdapter {
    pub fn new() -> Self {
        let root = match crate::rollout::env_root(PI_ROOT_ENV_VAR) {
            Some(path) => path,
            None => resolve_root(PI_ROOT_ENV_VAR, &[".pi", "agent", "sessions"]),
        };
        Self { root }
    }

    pub fn with_root<P: Into<PathBuf>>(root: P) -> Self {
        Self { root: root.into() }
    }

    /// Walk the project-slug store and collect every session file with its
    /// parsed UUID and mtime, newest mtime first.
    fn session_files(&self) -> Vec<(PathBuf, String)> {
        let mut out = Vec::new();
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return out;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Ok(files) = std::fs::read_dir(&path) else {
                continue;
            };
            for f in files.flatten() {
                let fpath = f.path();
                if !fpath.is_file() {
                    continue;
                }
                let Some(name) = fpath.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if let Some(uuid) = uuid_from_filename(name) {
                    out.push((fpath, uuid));
                }
            }
        }
        out.sort_by_key(|(path, _)| {
            std::cmp::Reverse(
                std::fs::metadata(path)
                    .and_then(|m| m.modified())
                    .ok()
                    .unwrap_or(std::time::SystemTime::UNIX_EPOCH),
            )
        });
        out
    }

    /// Resolve a (possibly partial) session id to a session file. Empty id =
    /// most recent session. A partial id matches UUID prefixes; most recent
    /// wins. An id nothing matches yields `None` — the caller produces the
    /// precise "no session matching … under …" error.
    fn resolve_path(&self, session_id: &str) -> Option<PathBuf> {
        let files = self.session_files();
        if session_id.is_empty() {
            return files.into_iter().next().map(|(path, _)| path);
        }
        files
            .iter()
            .find(|(_, uuid)| uuid == session_id)
            .or_else(|| files.iter().find(|(_, uuid)| uuid.starts_with(session_id)))
            .map(|(path, _)| path.clone())
    }

    fn summarize_file(&self, path: &Path, uuid: &str) -> SessionSummary {
        let (stats, line_count) = match file_stats(path) {
            Ok(v) => v,
            Err(e) => {
                return SessionSummary {
                    session_id: uuid.to_string(),
                    title: String::new(),
                    start_time: String::new(),
                    end_time: String::new(),
                    file_size: std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
                    line_count: 0,
                    user_count: 0,
                    assistant_count: 0,
                    tool_count: 0,
                    has_compaction: false,
                    model: None,
                    directory: None,
                    parent_session_id: None,
                    child_sessions: Vec::new(),
                    has_tantivy_index: false,
                    backend_kind: Some(BackendKind::File),
                    ctime: std::fs::metadata(path).and_then(|m| m.created()).ok(),
                    mtime: std::fs::metadata(path).and_then(|m| m.modified()).ok(),
                    aliases: Vec::new(),
                    read_error: Some(e),
                };
            }
        };
        let (first_ts, last_ts) = first_last_timestamps(path);
        let directory = session_meta_directory(path);
        let title = session_meta_title(path)
            .or_else(|| {
                directory
                    .as_deref()
                    .and_then(|d| Path::new(d).file_name())
                    .and_then(|n| n.to_str())
                    .map(String::from)
            })
            .or_else(|| {
                path.parent()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    .map(String::from)
            })
            .unwrap_or_default();
        SessionSummary {
            session_id: uuid.to_string(),
            title,
            start_time: first_ts.unwrap_or_default(),
            end_time: last_ts.unwrap_or_default(),
            file_size: std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
            line_count,
            user_count: stats.user,
            assistant_count: stats.assistant,
            tool_count: stats.tool,
            has_compaction: stats.compacted,
            model: stats.model,
            directory,
            parent_session_id: None,
            child_sessions: Vec::new(),
            has_tantivy_index: false,
            backend_kind: Some(BackendKind::File),
            ctime: std::fs::metadata(path).and_then(|m| m.created()).ok(),
            mtime: std::fs::metadata(path).and_then(|m| m.modified()).ok(),
            aliases: Vec::new(),
            read_error: None,
        }
    }
}

impl Default for PiAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl RolloutAdapter for PiAdapter {
    fn name(&self) -> &'static str {
        "pi"
    }

    fn shadow_index_root(&self) -> PathBuf {
        self.root
            .parent()
            .unwrap_or(Path::new("."))
            .join(".tantivy")
    }

    fn list_sessions(&self) -> Vec<SessionSummary> {
        self.list_sessions_scoped(0, None).sessions
    }

    fn list_sessions_scoped(&self, hours_back: u64, directory: Option<&str>) -> SessionListing {
        let mut rows = Vec::new();
        for (path, uuid) in self.session_files() {
            let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            if !mtime_in_window(mtime, hours_back) {
                continue;
            }
            let summary = self.summarize_file(&path, &uuid);
            if !directory_passes(summary.directory.as_deref(), directory) {
                continue;
            }
            rows.push((mtime, summary));
        }
        listing_by_mtime(rows)
    }

    fn read_session(&self, session_id: &str) -> ReadResult<Vec<RolloutMessage>> {
        let path = self
            .resolve_path(session_id)
            .ok_or_else(|| no_session_error(&self.root, session_id))?;
        let data = std::fs::read(&path).map_err(|e| read_error(&path, &e))?;
        Ok(parse_jsonl(&data))
    }

    fn read_session_mmap(&self, session_id: &str) -> ReadResult<Vec<RolloutMessage>> {
        let path = self
            .resolve_path(session_id)
            .ok_or_else(|| no_session_error(&self.root, session_id))?;
        parse_jsonl_mmap(&path)
    }

    fn read_session_from_compaction(&self, session_id: &str) -> ReadResult<Vec<RolloutMessage>> {
        let messages = self.read_session_mmap(session_id)?;
        let markers = self.compaction_markers(&messages);
        Ok(slice_from_markers(messages, &markers))
    }

    fn profile_session_opts(&self, session_id: &str, cache: bool) -> ReadResult<SessionProfile> {
        let canonical = self
            .resolve_canonical_id(session_id)
            .unwrap_or_else(|| session_id.to_string());
        let path = self
            .resolve_path(&canonical)
            .ok_or_else(|| no_session_error(&self.root, session_id))?;

        let cache_path = crate::profile_cache::cache_path(&self.shadow_index_root(), &canonical);
        if cache
            && let Some(cached) = crate::profile_cache::read_fresh(
                &cache_path,
                crate::profile_cache::mtime_ms(&path).unwrap_or(0),
            )
        {
            return Ok(cached);
        }

        let data = std::fs::read(&path).map_err(|e| read_error(&path, &e))?;
        let text = String::from_utf8_lossy(&data);

        let mut role_counts: HashMap<String, u64> = HashMap::new();
        let mut interesting_events = Vec::new();
        let mut last_event_line = 0u64;
        let mut first_ts: Option<String> = None;
        let mut last_ts: Option<String> = None;
        let mut line_count = 0u64;
        let mut session_model = None;

        for (i, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            line_count += 1;
            let line_num = (i + 1) as u64;

            let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            let mut stats = LineStats::default();
            stats.tally(&v);
            if stats.model.is_some() {
                session_model = stats.model.clone();
            }

            if stats.compacted {
                interesting_events.push(InterestingEvent {
                    line_number: line_num,
                    event_type: EventType::Compaction,
                    summary: "Compaction marker".to_string(),
                    gap_lines: line_num - last_event_line,
                });
                last_event_line = line_num;
            }

            if stats.user > 0 {
                *role_counts.entry("user".to_string()).or_insert(0) += stats.user;
                let summary = v
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .and_then(|c| c.as_array())
                    .and_then(|parts| {
                        parts
                            .iter()
                            .find_map(|p| p.get("text").and_then(|t| t.as_str()))
                    })
                    .unwrap_or("")
                    .chars()
                    .take(80)
                    .collect::<String>();
                interesting_events.push(InterestingEvent {
                    line_number: line_num,
                    event_type: EventType::UserMessage,
                    summary,
                    gap_lines: line_num - last_event_line,
                });
                last_event_line = line_num;
            }
            if stats.assistant > 0 {
                *role_counts.entry("assistant".to_string()).or_insert(0) += stats.assistant;
            }
            if stats.tool > 0 {
                *role_counts.entry("tool".to_string()).or_insert(0) += stats.tool;
            }

            if let Some(ts) = v.get("timestamp").and_then(|t| t.as_str()) {
                if first_ts.is_none() {
                    first_ts = Some(ts.to_string());
                }
                last_ts = Some(ts.to_string());
            }
        }

        let profile = SessionProfile {
            session_id: canonical,
            file_size: data.len() as u64,
            line_count,
            first_ts,
            last_ts,
            role_counts,
            has_tantivy_index: false,
            model: session_model,
            interesting_events,
        };
        if cache {
            crate::profile_cache::write(&cache_path, &profile);
        }
        Ok(profile)
    }

    fn extract_user_messages(&self, session_id: &str) -> ReadResult<Vec<String>> {
        Ok(self
            .read_session(session_id)?
            .into_iter()
            .filter(|m| m.role == "user" && !m.injected)
            .map(|m| m.content)
            .collect())
    }

    fn read_model_changes(&self, session_id: &str, full: bool) -> ReadResult<Vec<ModelChange>> {
        let path = self
            .resolve_path(session_id)
            .ok_or_else(|| no_session_error(&self.root, session_id))?;
        let data = std::fs::read(&path).map_err(|e| read_error(&path, &e))?;
        let text = String::from_utf8_lossy(&data);
        let mut current = None;
        let mut last_compaction = None;
        let mut changes = Vec::new();
        for (index, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let Ok(record) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            if record.get("type").and_then(|kind| kind.as_str()) == Some("compaction") {
                last_compaction = Some(index);
            } else if let Some(message) = record_to_message(&record)
                && message.injected
                && message.content == "context compaction"
            {
                last_compaction = Some(index);
            }
            if record.get("type").and_then(|kind| kind.as_str()) != Some("model_change") {
                continue;
            }
            let model = ModelIdentity {
                id: record
                    .get("modelId")
                    .and_then(|model| model.as_str())
                    .map(String::from),
                provider_id: record
                    .get("provider")
                    .and_then(|provider| provider.as_str())
                    .map(String::from),
                variant: None,
            };
            if model.id.is_none() && model.provider_id.is_none() {
                continue;
            }
            changes.push((
                index,
                ModelChange {
                    timestamp: record
                        .get("timestamp")
                        .and_then(|timestamp| timestamp.as_str())
                        .map(String::from),
                    model: model.clone(),
                    previous: current.clone(),
                },
            ));
            current = Some(model);
        }
        Ok(changes
            .into_iter()
            .filter(|(index, _)| full || last_compaction.is_none_or(|marker| *index > marker))
            .map(|(_, change)| change)
            .collect())
    }

    fn payload_stamp(&self, session_id: &str) -> Option<i64> {
        let canonical = self.resolve_canonical_id(session_id)?;
        let path = self.resolve_path(&canonical)?;
        std::fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(super::system_time_secs)
    }

    fn resolve_location(&self, session_id: &str) -> ReadResult<(String, PathBuf)> {
        let canonical = self
            .resolve_canonical_id(session_id)
            .ok_or_else(|| no_session_error(&self.root, session_id))?;
        let path = self
            .resolve_path(&canonical)
            .ok_or_else(|| no_session_error(&self.root, session_id))?;
        Ok((canonical, path))
    }

    fn most_recent_session_id(&self) -> Option<String> {
        self.list_sessions_scoped(0, None)
            .sessions
            .into_iter()
            .next()
            .map(|summary| summary.session_id)
    }

    fn resolve_canonical_id(&self, session_id: &str) -> Option<String> {
        if session_id.is_empty() {
            return self.most_recent_session_id();
        }
        self.session_files()
            .into_iter()
            .find(|(_, uuid)| uuid.starts_with(session_id))
            .map(|(_, uuid)| uuid)
    }
}
