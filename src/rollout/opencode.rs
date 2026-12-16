use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};

use super::{
    BackendKind, EventType, InterestingEvent, LISTING_ROW_CAP, MapEntry, ModelChange,
    ModelIdentity, OPENCODE_ROOT_ENV_VAR, QaPair, ReadResult, ResolvedRecord, RolloutAdapter,
    RolloutMessage, SessionListing, SessionMapScope, SessionProfile, SessionSummary,
    ToolCallDetail, no_session_error, pair_tool_results, parse_questions_payload,
    parse_quoted_string, resolve_root, summarize_tool_call,
};
use crate::todo_history::{TodoItemState, TodoWrite};

/// OpenCode adapter. Reads session history from the local SQLite database at
/// ~/.local/share/opencode/opencode.db (read-only), using the legacy schema:
/// session(id, parent_id, title, time_created, time_updated),
/// message(id, session_id, data JSON with role and time.created),
/// part(id, message_id, data JSON with type text|tool|compaction|...).
///
/// OpenCode 2.2 moved the log store: the registry is `session_v2` and the
/// per-session log is `session_message` (`type`, `seq`, `data` JSON with the
/// parts inlined — user rows carry `text`, assistant rows carry a `content`
/// array of text/reasoning/tool parts keyed by `name`; no separate part
/// table). 2.2 migrates every old session into the new tables, so a store
/// that has them is a complete, fresher superset of the legacy tables: the
/// adapter detects the layout per connection and reads v2 there, legacy
/// otherwise. Nothing is written to the database.
pub struct OpenCodeAdapter {
    db_path: PathBuf,
}

impl OpenCodeAdapter {
    pub fn new() -> Self {
        let db_path = normalize_db_path(resolve_root(
            OPENCODE_ROOT_ENV_VAR,
            &[".local/share/opencode", "opencode.db"],
        ));
        Self { db_path }
    }

    /// Path points at the opencode SQLite database file. If a directory is
    /// given, `opencode.db` inside it is used.
    pub fn with_root<P: Into<PathBuf>>(root: P) -> Self {
        let db_path = normalize_db_path(root.into());
        Self { db_path }
    }

    fn connect(&self) -> ReadResult<Connection> {
        Connection::open_with_flags(&self.db_path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| {
            format!(
                "cannot open opencode database at {}: {}",
                self.db_path.display(),
                e
            )
        })
    }

    /// Resolve a (possibly partial) session id to the full id, most recent
    /// match wins. The v2 registry is read when present — the legacy tables
    /// hold the migrated frozen copy, so a v2-only session (anything 2.2
    /// wrote after the migration) would otherwise die behind "no session
    /// matching".
    fn resolve_session_id(&self, conn: &Connection, session_id: &str) -> Option<String> {
        if store_layout(conn) == StoreLayout::V2 {
            return conn
                .query_row(
                    "SELECT id FROM session_v2 WHERE id LIKE '%' || ?1 || '%'
                     ORDER BY time_updated DESC LIMIT 1",
                    [session_id],
                    |row| row.get(0),
                )
                .ok();
        }
        conn.query_row(
            "SELECT id FROM session WHERE id LIKE '%' || ?1 || '%'
             ORDER BY time_updated DESC LIMIT 1",
            [session_id],
            |row| row.get(0),
        )
        .ok()
    }

    /// Resolve `sid://<session>?record=<part id>` to the exact SQLite part.
    /// The part key, rather than the message key, identifies the elided value
    /// because one message can contain multiple parts.
    pub fn resolve_part_pointer(
        &self,
        pointer: &crate::sid_uri::SidUri,
    ) -> ReadResult<ResolvedRecord> {
        let record_id = pointer.record();
        let conn = self.connect()?;
        // #151: the record key is layout-native — a `part` row id in a legacy
        // store, a `session_message` row id in a 2.2+ store (parts are inlined
        // in that row's data JSON). Resolve against the layout the store
        // actually carries, never hardcoded to the legacy part table.
        let table = match store_layout(&conn) {
            StoreLayout::Legacy => "part",
            StoreLayout::V2 => "session_message",
        };
        let sql = format!(
            "SELECT session_id, id, data FROM {table}
             WHERE session_id = ?1 AND id = ?2 LIMIT 1"
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("cannot prepare pointer resolver: {e}"))?;
        stmt.query_row(rusqlite::params![pointer.session(), record_id], |row| {
            let session_id = row.get(0)?;
            let record_id = row.get(1)?;
            let data: String = row.get(2)?;
            let data = serde_json::from_str(&data).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    2,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?;
            Ok(ResolvedRecord {
                session_id,
                record_id,
                data,
            })
        })
        .map_err(|e| {
            format!(
                "no opencode record '{}' in session '{}': {e}",
                record_id,
                pointer.session()
            )
        })
    }
}

/// Which log layout the opened store carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StoreLayout {
    /// Pre-2.2: session/message/part with separate part rows.
    Legacy,
    /// 2.2+: session_v2/session_message with parts inlined in the data JSON.
    /// A migrated store has both table sets — the v2 set is the complete one.
    V2,
}

/// Detect the layout: both new tables present means 2.2. Anything else
/// (pre-2.2, or a store without the v2 pair) reads legacy.
fn store_layout(conn: &Connection) -> StoreLayout {
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master
             WHERE type = 'table' AND name IN ('session_v2', 'session_message')",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if n >= 2 {
        StoreLayout::V2
    } else {
        StoreLayout::Legacy
    }
}

/// Every row of a session's message log in order, as a layout-agnostic
/// stream: (message JSON, part JSON, ordering time in ms, injected flag).
/// The v2 layout is normalized into the legacy stream shape — the row's
/// `type` becomes the message role/timestamp source, the user-row `text` and
/// the inlined `content` parts of an assistant row become part JSON (tool
/// parts re-keyed `name` → `tool`), and a `compaction` row becomes the
/// injected marker part shape the legacy stream produces. Every consumer
/// below reads this one shape. Unparseable rows are skipped with a warning,
/// never fatal and never silently empty.
fn load_part_stream(
    conn: &Connection,
    full_id: &str,
) -> ReadResult<Vec<(Value, Value, i64, bool)>> {
    match store_layout(conn) {
        StoreLayout::Legacy => legacy_part_stream(conn, full_id),
        StoreLayout::V2 => v2_part_stream(conn, full_id),
    }
}

/// The pre-2.2 stream: message rows joined to their part rows in store order
/// (message creation time, then part creation time).
fn legacy_part_stream(
    conn: &Connection,
    full_id: &str,
) -> ReadResult<Vec<(Value, Value, i64, bool)>> {
    let mut stmt = conn
        .prepare(
            "SELECT m.id, m.data, p.data, p.time_created
              FROM message m
              JOIN part p ON m.id = p.message_id
              WHERE m.session_id = ?1
              ORDER BY m.time_created ASC, m.id ASC, p.time_created ASC, p.id ASC",
        )
        .map_err(|e| format!("cannot query opencode messages for {full_id}: {e}"))?;
    let rows = stmt
        .query_map([full_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })
        .map_err(|e| format!("cannot read opencode messages for {full_id}: {e}"))?;
    let mut stream = Vec::new();
    for row in rows.flatten() {
        let (message_id, msg_json, part_json, part_time) = row;
        let mut msg: Value = match serde_json::from_str(&msg_json) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("opencode session {full_id}: skipping unparseable message: {e}");
                continue;
            }
        };
        if let Some(object) = msg.as_object_mut() {
            object.insert(
                "__total_recall_message_id".to_string(),
                Value::String(message_id),
            );
        }
        let part: Value = match serde_json::from_str(&part_json) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("opencode session {full_id}: skipping unparseable part: {e}");
                continue;
            }
        };
        stream.push((msg, part, part_time, false));
    }
    Ok(stream)
}

/// The 2.2 stream: `session_message` rows in `seq` order. The row types the
/// dialogue log has no read for (idle markers, model switches) are skipped;
/// the carried types become stream triples:
/// - `user`: `data.text` as a text part;
/// - `assistant`: each entry of `data.content` (text/reasoning/tool, tool
///   parts re-keyed `name` → `tool`);
/// - `compaction`: a `{"type":"compaction"}` part, which renders exactly the
///   injected marker the legacy typed compaction part produced;
/// - `system`/`synthetic`: harness-injected user rows, rendered as text
///   parts flagged `synthetic` so extract/profile keep them out of the
///   user-driven views.
fn v2_part_stream(conn: &Connection, full_id: &str) -> ReadResult<Vec<(Value, Value, i64, bool)>> {
    let mut stmt = conn
        .prepare(
            "SELECT id, type, data, time_created
              FROM session_message
              WHERE session_id = ?1
              ORDER BY seq ASC",
        )
        .map_err(|e| format!("cannot query opencode messages for {full_id}: {e}"))?;
    let rows = stmt
        .query_map([full_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })
        .map_err(|e| format!("cannot read opencode messages for {full_id}: {e}"))?;
    let mut stream = Vec::new();
    for row in rows.flatten() {
        let (message_id, row_type, data_json, time_created) = row;
        let data: Value = match serde_json::from_str(&data_json) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("opencode session {full_id}: skipping unparseable row: {e}");
                continue;
            }
        };
        match row_type.as_str() {
            "user" => stream.push((
                serde_json::json!({"role": "user", "time": {"created": time_created}, "__total_recall_message_id": message_id}),
                serde_json::json!({"type": "text", "text": data.get("text")}),
                time_created,
                false,
            )),
            "assistant" => {
                let content: Vec<Value> = data
                    .get("content")
                    .and_then(|c| c.as_array())
                    .cloned()
                    .unwrap_or_default();
                let msg = serde_json::json!({
                    "role": "assistant",
                    "model": data.get("model"),
                    "time": {"created": time_created},
                    "__total_recall_message_id": message_id
                });
                for part in content {
                    if let Some(normalized) = v2_normalize_part(part) {
                        stream.push((msg.clone(), normalized, time_created, false));
                    }
                }
            }
            "compaction" => stream.push((
                serde_json::json!({"role": "user", "time": {"created": time_created}, "__total_recall_message_id": message_id}),
                serde_json::json!({"type": "compaction"}),
                time_created,
                true,
            )),
            "system" | "synthetic" => stream.push((
                serde_json::json!({"role": "user", "time": {"created": time_created}, "__total_recall_message_id": message_id}),
                serde_json::json!({
                    "type": "text",
                    "text": data.get("text"),
                    "synthetic": true
                }),
                time_created,
                true,
            )),
            _ => {}
        }
    }
    Ok(stream)
}

/// A 2.2 assistant content part in the normalized part shape the legacy
/// stream carries. Tool parts come keyed by `name` in 2.2 (`tool` in the
/// legacy layout); text and reasoning parts already match. Part types the
/// dialogue stream cannot render yield nothing (the caller skips them).
fn v2_normalize_part(part: Value) -> Option<Value> {
    match part.get("type").and_then(|t| t.as_str()).unwrap_or("") {
        "text" | "reasoning" => Some(part),
        "tool" => {
            let mut part = part;
            if let Some(obj) = part.as_object_mut()
                && obj.get("tool").is_none()
                && let Some(name) = obj.get("name").and_then(|n| n.as_str())
            {
                obj.insert("tool".to_string(), Value::String(name.to_string()));
                obj.remove("name");
            }
            Some(part)
        }
        _ => None,
    }
}

/// Load every message of a session in log order. Parts from one source
/// message become one normalized dialogue message; tool results, synthetic
/// text, and compaction markers remain separate records.
fn load_messages(conn: &Connection, full_id: &str) -> ReadResult<Vec<RolloutMessage>> {
    let stream = load_part_stream(conn, full_id)?;
    let mut messages = Vec::new();
    let mut index = 0usize;
    while index < stream.len() {
        let message_id = stream[index]
            .0
            .get("__total_recall_message_id")
            .and_then(Value::as_str);
        let mut end = index + 1;
        if let Some(message_id) = message_id {
            while end < stream.len()
                && stream[end]
                    .0
                    .get("__total_recall_message_id")
                    .and_then(Value::as_str)
                    == Some(message_id)
            {
                end += 1;
            }
        }
        append_source_message(&mut messages, &stream[index..end]);
        index = end;
    }
    pair_tool_results(&mut messages);
    Ok(messages)
}

/// Aggregate one source message, splitting at typed compaction parts so a
/// marker can never move prose from one side of the boundary to the other.
fn append_source_message(messages: &mut Vec<RolloutMessage>, stream: &[(Value, Value, i64, bool)]) {
    let (msg, _, _, _) = &stream[0];
    let role = msg
        .get("role")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let ts_ms = msg
        .get("time")
        .and_then(|time| time.get("created"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let timestamp = ms_to_iso8601(ts_ms);
    let model = opencode_message_model(msg);
    let mut segment: Vec<(usize, &Value, bool)> = Vec::new();

    for (position, (_, part, _, stream_injected)) in stream.iter().enumerate() {
        if part.get("type").and_then(Value::as_str) == Some("compaction") {
            flush_source_segment(messages, &role, &timestamp, model.as_ref(), &segment);
            segment.clear();
            messages.push(compaction_message(&timestamp));
        } else {
            segment.push((position, part, *stream_injected));
        }
    }
    flush_source_segment(messages, &role, &timestamp, model.as_ref(), &segment);
}

/// Parse model identity from either OpenCode layout. V2 stores nest the object
/// under `model`; legacy assistant rows carry the same members at top level.
fn opencode_message_model(message: &Value) -> Option<ModelIdentity> {
    ModelIdentity::from_harness_value(message.get("model").unwrap_or(&Value::Null)).or_else(|| {
        let model = ModelIdentity {
            id: message
                .get("modelID")
                .and_then(Value::as_str)
                .map(String::from),
            provider_id: message
                .get("providerID")
                .and_then(Value::as_str)
                .map(String::from),
            variant: message
                .get("variant")
                .and_then(Value::as_str)
                .map(String::from),
        };
        (model.id.is_some() || model.provider_id.is_some() || model.variant.is_some())
            .then_some(model)
    })
}

/// Render the non-compaction parts of one source message. Real text,
/// reasoning, and tool calls share one aggregate; synthetic text and tool
/// results keep their own records and source ordering.
fn flush_source_segment(
    messages: &mut Vec<RolloutMessage>,
    role: &str,
    timestamp: &str,
    model: Option<&ModelIdentity>,
    segment: &[(usize, &Value, bool)],
) {
    let mut texts = Vec::new();
    let mut thinking = Vec::new();
    let mut summaries = Vec::new();
    let mut details = Vec::new();
    let mut events: Vec<(usize, RolloutMessage)> = Vec::new();
    let mut first_real_part = None;

    for (position, part, stream_injected) in segment {
        let injected = *stream_injected
            || part
                .get("synthetic")
                .and_then(Value::as_bool)
                .unwrap_or(false);
        if injected {
            if part.get("type").and_then(Value::as_str) == Some("text")
                && let Some(text) = part.get("text").and_then(Value::as_str)
            {
                events.push((
                    *position,
                    RolloutMessage {
                        role: role.to_string(),
                        content: text.to_string(),
                        timestamp: Some(timestamp.to_string()),
                        injected: true,
                        ..Default::default()
                    },
                ));
            }
            continue;
        }

        match part.get("type").and_then(Value::as_str).unwrap_or("") {
            "text" => {
                if let Some(text) = part.get("text").and_then(Value::as_str) {
                    texts.push(text.to_string());
                    first_real_part.get_or_insert(*position);
                }
            }
            "reasoning" => {
                if let Some(text) = part.get("text").and_then(Value::as_str)
                    && !text.is_empty()
                {
                    thinking.push(text.to_string());
                    first_real_part.get_or_insert(*position);
                }
            }
            "tool" => {
                let (summary, detail) = tool_call_from_part(part);
                summaries.push(summary);
                details.push(detail);
                first_real_part.get_or_insert(*position);
                if let Some(result) = tool_result_from_part(part, timestamp) {
                    events.push((*position, result));
                }
            }
            _ => {}
        }
    }

    if let Some(first_real_part) = first_real_part {
        for (position, event) in &events {
            if *position < first_real_part {
                messages.push(event.clone());
            }
        }
        messages.push(RolloutMessage {
            role: role.to_string(),
            content: texts.join("\n"),
            thinking: (!thinking.is_empty()).then_some(thinking.join("\n")),
            tool_calls_summary: summaries,
            tool_call_details: details,
            model: model.filter(|_| role == "assistant").cloned(),
            timestamp: Some(timestamp.to_string()),
            ..Default::default()
        });
        for (position, event) in &events {
            if *position >= first_real_part {
                messages.push(event.clone());
            }
        }
    } else {
        messages.extend(events.into_iter().map(|(_, event)| event));
    }
}

fn tool_call_id(part: &Value) -> Option<String> {
    part.get("callID")
        .or_else(|| part.get("callId"))
        .or_else(|| part.get("id"))
        .and_then(Value::as_str)
        .map(String::from)
}

fn tool_call_from_part(part: &Value) -> (String, ToolCallDetail) {
    let tool = part
        .get("tool")
        .and_then(Value::as_str)
        .unwrap_or("?")
        .to_string();
    let state = part.get("state").cloned().unwrap_or(Value::Null);
    let input = state.get("input").cloned().unwrap_or(Value::Null);
    let args = serde_json::to_string(&input).unwrap_or_else(|_| "{}".to_string());
    let summary = summarize_tool_call(&tool, &args);
    (
        summary,
        ToolCallDetail {
            id: tool_call_id(part),
            name: tool,
            input,
        },
    )
}

fn tool_result_from_part(part: &Value, timestamp: &str) -> Option<RolloutMessage> {
    let tool = part
        .get("tool")
        .and_then(Value::as_str)
        .unwrap_or("?")
        .to_string();
    let state = part.get("state").cloned().unwrap_or(Value::Null);
    let call_id = tool_call_id(part);
    Some(RolloutMessage {
        role: "tool".to_string(),
        content: render_tool_state_content(&state),
        tool_call_input: state.get("input").cloned(),
        tool_call_id: call_id,
        tool_call_name: Some(tool),
        tool_call_output: state
            .get("output")
            .or_else(|| state.get("content"))
            .or_else(|| state.get("metadata"))
            .cloned(),
        timestamp: Some(timestamp.to_string()),
        ..Default::default()
    })
}

fn compaction_message(timestamp: &str) -> RolloutMessage {
    RolloutMessage {
        role: "user".to_string(),
        content: "context compaction".to_string(),
        timestamp: Some(timestamp.to_string()),
        injected: true,
        ..Default::default()
    }
}

/// Render a tool state's model-facing result. Current OpenCode states carry
/// ordered text/file content; legacy states carry `output`. Text stays
/// verbatim, file/unknown items stay lossless as compact JSON, and fragments
/// are joined in source order.
fn render_tool_state_content(state: &Value) -> String {
    if let Some(content) = state.get("content") {
        match content {
            Value::String(text) => return text.clone(),
            Value::Array(items) if !items.is_empty() => {
                return items
                    .iter()
                    .map(render_tool_content_item)
                    .collect::<Vec<_>>()
                    .join("\n");
            }
            _ => {}
        }
    }
    match state.get("output") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn render_tool_content_item(item: &Value) -> String {
    match item.get("type").and_then(|kind| kind.as_str()) {
        Some("text") => item
            .get("text")
            .and_then(|text| text.as_str())
            .unwrap_or("")
            .to_string(),
        _ => serde_json::to_string(item).unwrap_or_default(),
    }
}

pub(crate) fn ms_to_iso8601(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    let (year, month, day) = civil_from_days(days);
    if millis == 0 {
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            year, month, day, hour, min, sec
        )
    } else {
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
            year, month, day, hour, min, sec, millis
        )
    }
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { y + 1 } else { y }, month, day)
}

fn normalize_db_path(path: PathBuf) -> PathBuf {
    if path.is_dir() {
        path.join("opencode.db")
    } else {
        path
    }
}

impl Default for OpenCodeAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl RolloutAdapter for OpenCodeAdapter {
    fn name(&self) -> &'static str {
        "opencode"
    }

    fn most_recent_session_id(&self) -> Option<String> {
        let conn = match self.connect() {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("{e}");
                return None;
            }
        };
        self.resolve_session_id(&conn, "")
    }

    /// One indexed LIKE query — never the full-store aggregate listing.
    fn resolve_canonical_id(&self, session_id: &str) -> Option<String> {
        let conn = self.connect().ok()?;
        self.resolve_session_id(&conn, session_id)
    }

    fn payload_stamp(&self, session_id: &str) -> Option<i64> {
        let conn = self.connect().ok()?;
        let full_id = self.resolve_session_id(&conn, session_id)?;
        session_time_updated(&conn, &full_id)
    }

    /// Law 1, native: the live session map straight off the store — one
    /// uncapped SQL scan per layout, most-recent-first, honoring the scope's
    /// recency window and directory filter. Computed at call time on every
    /// call; never cached.
    fn session_map(&self, scope: &SessionMapScope) -> Vec<MapEntry> {
        let conn = match self.connect() {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("{e}");
                return Vec::new();
            }
        };
        let table = if store_layout(&conn) == StoreLayout::V2 {
            "session_v2"
        } else {
            "session"
        };
        let now = now_ms();
        let cutoff = scope
            .hours_back
            .map(|h| now - (h as i64).saturating_mul(3_600_000));
        let directory = scope.directory.as_deref().filter(|d| !d.is_empty());
        let mut sql =
            format!("SELECT id, directory, time_created, time_updated FROM {table} WHERE 1=1");
        let mut params: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
        if let Some(cutoff) = cutoff {
            params.push(Box::new(cutoff));
            sql.push_str(&format!(" AND time_updated >= ?{}", params.len()));
        }
        if let Some(directory) = directory {
            params.push(Box::new(directory.to_string()));
            sql.push_str(&format!(
                " AND (directory IS NULL OR instr(lower(directory), lower(?{})) > 0)",
                params.len()
            ));
        }
        sql.push_str(" ORDER BY time_updated DESC");
        let mut entries = Vec::new();
        if let Ok(mut stmt) = conn.prepare(&sql)
            && let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(params.iter()), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            })
        {
            for row in rows.flatten() {
                let (id, directory, created, updated) = row;
                entries.push(MapEntry {
                    canonical_id: id,
                    folder: directory.map(PathBuf::from),
                    repo: None,
                    start: Some(created.div_euclid(1000)),
                    end: Some(updated.div_euclid(1000)),
                    last_modified: Some(updated.div_euclid(1000)),
                    backend_kind: BackendKind::Database,
                });
            }
        }
        entries
    }

    fn resolve_location(&self, session_id: &str) -> ReadResult<(String, PathBuf)> {
        let conn = self.connect()?;
        let full_id = self
            .resolve_session_id(&conn, session_id)
            .ok_or_else(|| no_session_error(&self.db_path, session_id))?;
        Ok((full_id, self.db_path.clone()))
    }

    fn cache_root(&self) -> PathBuf {
        self.db_path
            .parent()
            .unwrap_or(Path::new("."))
            .join(".tr_cache")
    }

    fn list_sessions(&self) -> Vec<SessionSummary> {
        let conn = match self.connect() {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("{e}");
                return Vec::new();
            }
        };

        if store_layout(&conn) == StoreLayout::V2 {
            return v2_list_all(&conn).sessions;
        }

        let mut children: HashMap<String, Vec<String>> = HashMap::new();
        if let Ok(mut stmt) =
            conn.prepare("SELECT parent_id, id FROM session WHERE parent_id IS NOT NULL")
            && let Ok(rows) = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
        {
            for row in rows.flatten() {
                children.entry(row.0).or_default().push(row.1);
            }
        }

        // Single GROUP BY query: message and part are each aggregated once in
        // derived tables, joined to session — no correlated subqueries per row.
        let sql = "
            SELECT s.id, s.title, s.parent_id, s.directory,
                s.time_created, s.time_updated,
                COALESCE(m.user_count, 0),
                COALESCE(m.assistant_count, 0),
                COALESCE(m.bytes, 0),
                COALESCE(p.tool_count, 0),
                COALESCE(p.compaction_count, 0),
                COALESCE(p.part_count, 0),
                COALESCE(p.bytes, 0)
            FROM session s
            LEFT JOIN (
                SELECT m.session_id,
                    SUM(CASE WHEN json_extract(m.data, '$.role') = 'user'
                        AND r.message_id IS NOT NULL THEN 1 ELSE 0 END) AS user_count,
                    SUM(CASE WHEN json_extract(m.data, '$.role') = 'assistant'
                        AND r.message_id IS NOT NULL THEN 1 ELSE 0 END) AS assistant_count,
                    SUM(length(m.data)) AS bytes
                FROM message m
                LEFT JOIN (
                    SELECT DISTINCT message_id, segment
                    FROM (
                        SELECT message_id, data,
                            COALESCE(SUM(CASE WHEN json_extract(data, '$.type') = 'compaction'
                                THEN 1 ELSE 0 END) OVER (
                                    PARTITION BY message_id
                                    ORDER BY time_created ASC, id ASC
                                    ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING
                                ), 0) AS segment
                        FROM part
                    ) ordered_part
                    WHERE json_extract(data, '$.synthetic') IS NOT 1
                      AND (
                          json_extract(data, '$.type') = 'tool'
                          OR (json_extract(data, '$.type') = 'text'
                              AND json_type(data, '$.text') = 'text')
                          OR (json_extract(data, '$.type') = 'reasoning'
                              AND json_type(data, '$.text') = 'text'
                              AND length(json_extract(data, '$.text')) > 0)
                      )
                ) r ON r.message_id = m.id
                GROUP BY m.session_id
            ) m ON m.session_id = s.id
            LEFT JOIN (
                SELECT session_id,
                    SUM(CASE WHEN json_extract(data, '$.type') = 'tool'
                        AND json_extract(data, '$.synthetic') IS NOT 1 THEN 1 ELSE 0 END) AS tool_count,
                    SUM(CASE WHEN json_extract(data, '$.type') = 'compaction' THEN 1 ELSE 0 END) AS compaction_count,
                    COUNT(*) AS part_count,
                    SUM(length(data)) AS bytes
                FROM part GROUP BY session_id
            ) p ON p.session_id = s.id
            ORDER BY s.time_updated DESC";

        let mut stmt = match conn.prepare(sql) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("opencode session listing query failed: {e}");
                return Vec::new();
            }
        };
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
                row.get::<_, i64>(9)?,
                row.get::<_, i64>(10)?,
                row.get::<_, i64>(11)?,
                row.get::<_, i64>(12)?,
            ))
        });
        let rows = match rows {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("opencode session listing failed: {e}");
                return Vec::new();
            }
        };

        let mut summaries = Vec::new();
        for row in rows.flatten() {
            let (
                id,
                title,
                parent_id,
                directory,
                created,
                updated,
                user_count,
                assistant_count,
                message_bytes,
                tool_count,
                compaction_count,
                part_count,
                part_bytes,
            ) = row;
            summaries.push(SessionSummary {
                session_id: id.clone(),
                title,
                start_time: ms_to_iso8601(created),
                end_time: ms_to_iso8601(updated),
                file_size: (message_bytes + part_bytes).max(0) as u64,
                line_count: part_count.max(0) as u64,
                user_count: user_count.max(0) as u64,
                assistant_count: assistant_count.max(0) as u64,
                tool_count: tool_count.max(0) as u64,
                has_compaction: compaction_count > 0,
                model: None,
                directory,
                parent_session_id: parent_id,
                child_sessions: children.remove(&id).unwrap_or_default(),
                backend_kind: Some(BackendKind::Database),
                ctime: None,
                mtime: None,
                aliases: Vec::new(),
                read_error: None,
            });
        }
        attach_session_models(&conn, &mut summaries);
        summaries
    }

    fn list_sessions_scoped(&self, hours_back: u64, directory: Option<&str>) -> SessionListing {
        let conn = match self.connect() {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("{e}");
                return SessionListing {
                    sessions: Vec::new(),
                    window_count: 0,
                };
            }
        };
        // 2.2 store: the same listing over session_v2; window + directory apply
        // to the v2 timestamps.
        if store_layout(&conn) == StoreLayout::V2 {
            return v2_scoped_listing(&conn, hours_back, directory);
        }
        scoped_listing_sqlite(&conn, hours_back, directory)
    }

    fn read_session(&self, session_id: &str) -> ReadResult<Vec<RolloutMessage>> {
        let conn = self.connect()?;
        let full_id = self
            .resolve_session_id(&conn, session_id)
            .ok_or_else(|| no_session_error(&self.db_path, session_id))?;
        load_messages(&conn, &full_id)
    }

    /// mmap applies to file-based rollout formats; SQLite is read through the
    /// message_session_time_created_id_idx index instead (no N+1, no full scan).
    fn read_session_mmap(&self, session_id: &str) -> ReadResult<Vec<RolloutMessage>> {
        self.read_session(session_id)
    }

    fn read_session_from_compaction(&self, session_id: &str) -> ReadResult<Vec<RolloutMessage>> {
        let messages = self.read_session_mmap(session_id)?;
        match self.compaction_markers(&messages).into_iter().next_back() {
            Some(idx) => Ok(messages[idx..].to_vec()),
            None => Ok(messages),
        }
    }

    /// The typed compaction part is this store's only compaction record, and
    /// its normalized rendering is exactly the injected marker message below.
    /// Overriding the default substring match here is what the live dogfood
    /// bought: prose and tool payloads quote the phrase "context compaction"
    /// constantly (code the session read, discussion of the boundary itself),
    /// and one such forgery silently shrank a 430-message session's
    /// `full = false` read to a 9-message sliver while the substring rule
    /// was in force.
    fn compaction_markers(&self, messages: &[RolloutMessage]) -> Vec<usize> {
        messages
            .iter()
            .enumerate()
            .filter(|(_, m)| m.injected && m.content == "context compaction")
            .map(|(i, _)| i)
            .collect()
    }

    fn profile_session(&self, session_id: &str) -> ReadResult<SessionProfile> {
        let conn = self.connect()?;
        let full_id = self
            .resolve_session_id(&conn, session_id)
            .ok_or_else(|| no_session_error(&self.db_path, session_id))?;
        profile_session_sqlite(&conn, &full_id)
    }

    fn extract_user_messages(&self, session_id: &str) -> ReadResult<Vec<String>> {
        Ok(self
            .read_session(session_id)?
            .into_iter()
            .filter(|m| m.role == "user" && !m.injected)
            .map(|m| m.content)
            .collect())
    }

    fn read_todo_writes(&self, session_id: &str, full: bool) -> ReadResult<Vec<TodoWrite>> {
        let conn = self.connect()?;
        let full_id = self
            .resolve_session_id(&conn, session_id)
            .ok_or_else(|| no_session_error(&self.db_path, session_id))?;
        load_todo_writes(&conn, &full_id, full)
    }

    fn read_qa_pairs(&self, session_id: &str) -> ReadResult<Vec<QaPair>> {
        self.read_qa_pairs_window(session_id, true)
    }

    fn read_qa_pairs_window(&self, session_id: &str, full: bool) -> ReadResult<Vec<QaPair>> {
        let conn = self.connect()?;
        let full_id = self
            .resolve_session_id(&conn, session_id)
            .ok_or_else(|| no_session_error(&self.db_path, session_id))?;
        load_qa_pairs(&conn, &full_id, full)
    }

    fn read_model_changes(&self, session_id: &str, full: bool) -> ReadResult<Vec<ModelChange>> {
        let conn = self.connect()?;
        let full_id = self
            .resolve_session_id(&conn, session_id)
            .ok_or_else(|| no_session_error(&self.db_path, session_id))?;
        if store_layout(&conn) != StoreLayout::V2 {
            return Ok(Vec::new());
        }

        let last_compaction = if full {
            None
        } else {
            conn.query_row(
                "SELECT MAX(seq) FROM session_message
                 WHERE session_id = ?1 AND type = 'compaction'",
                [&full_id],
                |row| row.get::<_, Option<i64>>(0),
            )
            .ok()
            .flatten()
        };
        let sql = match last_compaction {
            Some(_) => {
                "SELECT seq, time_created, data FROM session_message
                 WHERE session_id = ?1 AND type = 'model-switched' AND seq > ?2
                 ORDER BY seq ASC"
            }
            None => {
                "SELECT seq, time_created, data FROM session_message
                 WHERE session_id = ?1 AND type = 'model-switched'
                 ORDER BY seq ASC"
            }
        };
        let mut stmt = conn
            .prepare(sql)
            .map_err(|e| format!("cannot query opencode model changes for {full_id}: {e}"))?;
        let rows = if let Some(seq) = last_compaction {
            stmt.query_map(rusqlite::params![&full_id, seq], model_change_row)
        } else {
            stmt.query_map([&full_id], model_change_row)
        }
        .map_err(|e| format!("cannot read opencode model changes for {full_id}: {e}"))?;
        let mut changes = Vec::new();
        for row in rows.flatten() {
            let (_seq, time_created, data) = row;
            let Ok(data) = serde_json::from_str::<Value>(&data) else {
                continue;
            };
            let Some(model) =
                ModelIdentity::from_harness_value(data.get("model").unwrap_or(&Value::Null))
            else {
                continue;
            };
            changes.push(ModelChange {
                timestamp: Some(ms_to_iso8601(time_created)),
                model,
                previous: ModelIdentity::from_harness_value(
                    data.get("previous").unwrap_or(&Value::Null),
                ),
            });
        }
        Ok(changes)
    }

    fn resolve_pointer(&self, pointer: &crate::sid_uri::SidUri) -> ReadResult<ResolvedRecord> {
        self.resolve_part_pointer(pointer)
    }

    /// The record-level seam for the columnar build and the `sid://` keys:
    /// layout-native record keys — `part.id` on a legacy store,
    /// `session_message.id` on a 2.2+ store — so every emitted pointer
    /// resolves through [`Self::resolve_pointer`] to the exact source row.
    fn record_stream(&self, session_id: &str) -> ReadResult<Vec<super::RecordRef>> {
        let conn = self.connect()?;
        let full_id = self
            .resolve_session_id(&conn, session_id)
            .ok_or_else(|| no_session_error(&self.db_path, session_id))?;
        let (sql, layout) = match store_layout(&conn) {
            StoreLayout::Legacy => (
                "SELECT p.id, json_extract(m.data, '$.role'), p.time_created
                   FROM part p JOIN message m ON m.id = p.message_id
                  WHERE p.session_id = ?1
                  ORDER BY m.time_created ASC, m.id ASC, p.time_created ASC, p.id ASC",
                "part",
            ),
            StoreLayout::V2 => (
                "SELECT id, type, time_created
                   FROM session_message
                  WHERE session_id = ?1
                  ORDER BY seq ASC",
                "session_message",
            ),
        };
        let mut stmt = conn
            .prepare(sql)
            .map_err(|e| format!("cannot prepare record stream ({layout}): {e}"))?;
        let rows = stmt
            .query_map([&full_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })
            .map_err(|e| format!("cannot read record stream for {full_id}: {e}"))?;
        let mut out = Vec::new();
        for (i, row) in rows.flatten().enumerate() {
            let (key, role, ts) = row;
            out.push(super::RecordRef {
                seq: i as u64,
                record_key: key,
                role: role.to_lowercase(),
                ts: Some(ts),
                kind: role,
            });
        }
        Ok(out)
    }
}

/// The scoped listing for the opencode store. The window, the directory
/// substring and the row cap are pushed into SQL, so out-of-window and
/// out-of-cap sessions cost nothing in aggregates.
///
/// The bounded session set is materialized once as the `window` CTE (the
/// cap is inside it). The message/part aggregates then only look up
/// sessions in that set — through the store's real indexes
/// (`message(session_id, time_created, id)` and `part(session_id)`) — and
/// the window's total is a bare `COUNT(*)` over the same predicate, with no
/// aggregates anywhere near it. Child links are resolved for the returned
/// rows only.
fn scoped_listing_sqlite(
    conn: &Connection,
    hours_back: u64,
    directory: Option<&str>,
) -> SessionListing {
    let now = now_ms();
    let cutoff = now - (hours_back as i64).saturating_mul(3_600_000);

    let window_count: usize = match conn.query_row(
        "SELECT COUNT(*) FROM session
         WHERE (?1 = 0 OR time_updated >= ?2)
           AND (?3 IS NULL OR ?3 = '' OR directory IS NULL OR instr(lower(directory), lower(?3)) > 0)",
        rusqlite::params![hours_back as i64, cutoff, directory],
        |r| r.get::<_, i64>(0),
    ) {
        Ok(n) => n.max(0) as usize,
        Err(e) => {
            tracing::warn!("opencode scoped listing count failed: {e}");
            return SessionListing {
                sessions: Vec::new(),
                window_count: 0,
            };
        }
    };

    // Single GROUP BY query over the bounded set: message and part are each
    // aggregated once in derived tables that only ever look up sessions in
    // `window`, joined to it — no correlated subqueries per row.
    let sql = "
        WITH window AS (
            SELECT id, title, parent_id, directory, time_created, time_updated
            FROM session
            WHERE (?1 = 0 OR time_updated >= ?2)
              AND (?3 IS NULL OR ?3 = '' OR directory IS NULL OR instr(lower(directory), lower(?3)) > 0)
            ORDER BY time_updated DESC
            LIMIT ?4
        )
        SELECT w.id, w.title, w.parent_id, w.directory, w.time_created, w.time_updated,
            COALESCE(m.user_count, 0),
            COALESCE(m.assistant_count, 0),
            COALESCE(m.bytes, 0),
            COALESCE(p.tool_count, 0),
            COALESCE(p.compaction_count, 0),
            COALESCE(p.part_count, 0),
            COALESCE(p.bytes, 0)
        FROM window w
        LEFT JOIN (
            SELECT m.session_id,
                SUM(CASE WHEN json_extract(m.data, '$.role') = 'user'
                    AND r.message_id IS NOT NULL THEN 1 ELSE 0 END) AS user_count,
                SUM(CASE WHEN json_extract(m.data, '$.role') = 'assistant'
                    AND r.message_id IS NOT NULL THEN 1 ELSE 0 END) AS assistant_count,
                SUM(length(m.data)) AS bytes
            FROM message m
            LEFT JOIN (
                SELECT DISTINCT message_id, segment
                FROM (
                    SELECT message_id, data,
                        COALESCE(SUM(CASE WHEN json_extract(data, '$.type') = 'compaction'
                            THEN 1 ELSE 0 END) OVER (
                                PARTITION BY message_id
                                ORDER BY time_created ASC, id ASC
                                ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING
                            ), 0) AS segment
                    FROM part
                    WHERE session_id IN (SELECT id FROM window)
                ) ordered_part
                WHERE json_extract(data, '$.synthetic') IS NOT 1
                  AND (
                      json_extract(data, '$.type') = 'tool'
                      OR (json_extract(data, '$.type') = 'text'
                          AND json_type(data, '$.text') = 'text')
                      OR (json_extract(data, '$.type') = 'reasoning'
                          AND json_type(data, '$.text') = 'text'
                          AND length(json_extract(data, '$.text')) > 0)
                  )
            ) r ON r.message_id = m.id
            WHERE m.session_id IN (SELECT id FROM window)
            GROUP BY m.session_id
        ) m ON m.session_id = w.id
        LEFT JOIN (
            SELECT session_id,
                SUM(CASE WHEN json_extract(data, '$.type') = 'tool'
                    AND json_extract(data, '$.synthetic') IS NOT 1 THEN 1 ELSE 0 END) AS tool_count,
                SUM(CASE WHEN json_extract(data, '$.type') = 'compaction' THEN 1 ELSE 0 END) AS compaction_count,
                COUNT(*) AS part_count,
                SUM(length(data)) AS bytes
            FROM part
            WHERE session_id IN (SELECT id FROM window)
            GROUP BY session_id
        ) p ON p.session_id = w.id
        ORDER BY w.time_updated DESC";

    let mut stmt = match conn.prepare(sql) {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!("opencode scoped listing query failed: {e}");
            return SessionListing {
                sessions: Vec::new(),
                window_count,
            };
        }
    };
    let rows = stmt.query_map(
        rusqlite::params![hours_back as i64, cutoff, directory, LISTING_ROW_CAP as i64],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
                row.get::<_, i64>(9)?,
                row.get::<_, i64>(10)?,
                row.get::<_, i64>(11)?,
                row.get::<_, i64>(12)?,
            ))
        },
    );
    let rows = match rows {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("opencode scoped listing failed: {e}");
            return SessionListing {
                sessions: Vec::new(),
                window_count,
            };
        }
    };

    let mut summaries = Vec::new();
    for row in rows.flatten() {
        let (
            id,
            title,
            parent_id,
            directory,
            created,
            updated,
            user_count,
            assistant_count,
            message_bytes,
            tool_count,
            compaction_count,
            part_count,
            part_bytes,
        ) = row;
        summaries.push(SessionSummary {
            session_id: id.clone(),
            title,
            start_time: ms_to_iso8601(created),
            end_time: ms_to_iso8601(updated),
            file_size: (message_bytes + part_bytes).max(0) as u64,
            line_count: part_count.max(0) as u64,
            user_count: user_count.max(0) as u64,
            assistant_count: assistant_count.max(0) as u64,
            tool_count: tool_count.max(0) as u64,
            has_compaction: compaction_count > 0,
            model: None,
            directory,
            parent_session_id: parent_id,
            child_sessions: Vec::new(),
            backend_kind: Some(BackendKind::Database),
            ctime: None,
            mtime: None,
            aliases: Vec::new(),
            read_error: None,
        });
    }

    attach_session_models(conn, &mut summaries);

    // Child links for the returned rows only: parents in the bounded set.
    // A session-table query, cheap next to the aggregates above it.
    let mut children: HashMap<String, Vec<String>> = HashMap::new();
    if !summaries.is_empty() {
        let ids: Vec<&str> = summaries.iter().map(|s| s.session_id.as_str()).collect();
        let placeholders = std::iter::repeat_n("?", ids.len())
            .collect::<Vec<_>>()
            .join(", ");
        // Most-recent-first, so the ids a bounded row keeps are the ones a
        // caller would have started from: the rendering cap
        // (`IDS_PER_LISTING_ROW`) cuts the tail, never the head.
        let sql = format!(
            "SELECT parent_id, id FROM session WHERE parent_id IN ({placeholders}) \
             ORDER BY time_updated DESC"
        );
        if let Ok(mut stmt) = conn.prepare(&sql)
            && let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(ids.iter()), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
        {
            for row in rows.flatten() {
                children.entry(row.0).or_default().push(row.1);
            }
        }
    }
    for summary in &mut summaries {
        summary.child_sessions = children.remove(&summary.session_id).unwrap_or_default();
    }
    SessionListing {
        sessions: summaries,
        window_count,
    }
}

/// The v2 row tuple laid out like the legacy query's 13 columns:
/// (id, title, parent_id, directory, created, updated,
///  user_count, assistant_count, message_bytes,
///  tool_count, compaction_count, part_count, part_bytes).
type V2Row = (
    String,
    String,
    Option<String>,
    Option<String>,
    i64,
    i64,
    i64,
    i64,
    i64,
    i64,
    i64,
    i64,
    i64,
);

/// The v2 row tuple → `SessionSummary`. The two 2.2 listings share it; the
/// fields mirror the legacy mapping one-for-one.
fn v2_summary_from_row(row: V2Row) -> SessionSummary {
    let (
        id,
        title,
        parent_id,
        directory,
        created,
        updated,
        user_count,
        assistant_count,
        message_bytes,
        tool_count,
        compaction_count,
        part_count,
        part_bytes,
    ) = row;
    SessionSummary {
        session_id: id.clone(),
        title,
        start_time: ms_to_iso8601(created),
        end_time: ms_to_iso8601(updated),
        file_size: (message_bytes + part_bytes).max(0) as u64,
        line_count: part_count.max(0) as u64,
        user_count: user_count.max(0) as u64,
        assistant_count: assistant_count.max(0) as u64,
        tool_count: tool_count.max(0) as u64,
        has_compaction: compaction_count > 0,
        model: None,
        directory,
        parent_session_id: parent_id,
        child_sessions: Vec::new(),
        backend_kind: Some(BackendKind::Database),
        ctime: None,
        mtime: None,
        aliases: Vec::new(),
        read_error: None,
    }
}

/// The full 2.2 listing. The message log aggregates read `session_message`
/// directly: dialogue counts include only rows with real renderable content,
/// tool counts come from non-synthetic inline parts, and part counts mirror
/// the profile's one-row-or-content-array contract.
fn v2_list_all(conn: &Connection) -> SessionListing {
    let sql = "
        SELECT s.id, COALESCE(s.title, s.slug, s.id), s.parent_id, s.directory,
            s.time_created, s.time_updated,
            COALESCE(m.user_count, 0),
            COALESCE(m.assistant_count, 0),
            COALESCE(m.bytes, 0),
            COALESCE(p.tool_count, 0),
            COALESCE(p.compaction_count, 0),
            COALESCE(m.part_count, 0),
            COALESCE(p.bytes, 0)
        FROM session_v2 s
        LEFT JOIN (
            SELECT session_id,
                SUM(CASE WHEN type = 'user'
                    AND json_type(data, '$.text') = 'text' THEN 1 ELSE 0 END) AS user_count,
                SUM(CASE WHEN type = 'assistant' AND EXISTS (
                    SELECT 1 FROM json_each(session_message.data, '$.content') j
                    WHERE json_extract(j.value, '$.synthetic') IS NOT 1
                      AND (
                          json_extract(j.value, '$.type') = 'tool'
                          OR (json_extract(j.value, '$.type') = 'text'
                              AND json_type(j.value, '$.text') = 'text')
                          OR (json_extract(j.value, '$.type') = 'reasoning'
                              AND json_type(j.value, '$.text') = 'text'
                              AND length(json_extract(j.value, '$.text')) > 0)
                      )
                ) THEN 1 ELSE 0 END) AS assistant_count,
                SUM(length(data)) AS bytes,
                SUM(CASE WHEN type = 'assistant'
                    THEN json_array_length(data, '$.content') ELSE 1 END) AS part_count
            FROM session_message GROUP BY session_id
        ) m ON m.session_id = s.id
        LEFT JOIN (
            SELECT r.session_id,
                SUM(CASE WHEN r.type = 'assistant'
                    AND json_extract(j.value, '$.type') = 'tool'
                    AND json_extract(j.value, '$.synthetic') IS NOT 1 THEN 1 ELSE 0 END) AS tool_count,
                SUM(CASE WHEN r.type = 'compaction' THEN 1 ELSE 0 END) AS compaction_count,
                0 AS bytes
            FROM (
                SELECT session_id, type, data,
                    CASE WHEN type = 'assistant' THEN '$.content' ELSE NULL END AS path
                FROM session_message
            ) r
            LEFT JOIN json_each(r.data, r.path) j
            GROUP BY r.session_id
        ) p ON p.session_id = s.id
        ORDER BY s.time_updated DESC";

    let summaries = v2_listing_rows(conn, sql, rusqlite::params![]);
    let listing = SessionListing {
        sessions: summaries,
        window_count: 0,
    };
    v2_attach_children(conn, listing)
}

/// The 2.2 scoped listing: the window and directory filters apply to the v2
/// registry timestamps — a 2.2 store's fresh sessions sit only in
/// session_v2/session_message, so the legacy tables cannot answer the
/// `--hours` question at all.
fn v2_scoped_listing(
    conn: &Connection,
    hours_back: u64,
    directory: Option<&str>,
) -> SessionListing {
    let now = now_ms();
    let cutoff = now - (hours_back as i64).saturating_mul(3_600_000);

    let window_count: usize = conn
        .query_row(
            "SELECT COUNT(*) FROM session_v2
             WHERE (?1 = 0 OR time_updated >= ?2)
               AND (?3 IS NULL OR ?3 = '' OR directory IS NULL OR instr(lower(directory), lower(?3)) > 0)",
            rusqlite::params![hours_back as i64, cutoff, directory],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| n.max(0) as usize)
        .unwrap_or(0);

    let sql = "
        WITH window AS (
            SELECT id, title, parent_id, directory, time_created, time_updated
            FROM session_v2
            WHERE (?1 = 0 OR time_updated >= ?2)
              AND (?3 IS NULL OR ?3 = '' OR directory IS NULL OR instr(lower(directory), lower(?3)) > 0)
            ORDER BY time_updated DESC
            LIMIT ?4
        )
        SELECT w.id, COALESCE(w.title, w.id), w.parent_id, w.directory,
            w.time_created, w.time_updated,
            COALESCE(m.user_count, 0),
            COALESCE(m.assistant_count, 0),
            COALESCE(m.bytes, 0),
            COALESCE(p.tool_count, 0),
            COALESCE(p.compaction_count, 0),
            COALESCE(m.part_count, 0),
            COALESCE(p.bytes, 0)
        FROM window w
        LEFT JOIN (
            SELECT session_id,
                SUM(CASE WHEN type = 'user'
                    AND json_type(data, '$.text') = 'text' THEN 1 ELSE 0 END) AS user_count,
                SUM(CASE WHEN type = 'assistant' AND EXISTS (
                    SELECT 1 FROM json_each(session_message.data, '$.content') j
                    WHERE json_extract(j.value, '$.synthetic') IS NOT 1
                      AND (
                          json_extract(j.value, '$.type') = 'tool'
                          OR (json_extract(j.value, '$.type') = 'text'
                              AND json_type(j.value, '$.text') = 'text')
                          OR (json_extract(j.value, '$.type') = 'reasoning'
                              AND json_type(j.value, '$.text') = 'text'
                              AND length(json_extract(j.value, '$.text')) > 0)
                      )
                ) THEN 1 ELSE 0 END) AS assistant_count,
                SUM(length(data)) AS bytes,
                SUM(CASE WHEN type = 'assistant'
                    THEN json_array_length(data, '$.content') ELSE 1 END) AS part_count
            FROM session_message
            WHERE session_id IN (SELECT id FROM window)
            GROUP BY session_id
        ) m ON m.session_id = w.id
        LEFT JOIN (
            SELECT r.session_id,
                SUM(CASE WHEN r.type = 'assistant'
                    AND json_extract(j.value, '$.type') = 'tool'
                    AND json_extract(j.value, '$.synthetic') IS NOT 1 THEN 1 ELSE 0 END) AS tool_count,
                SUM(CASE WHEN r.type = 'compaction' THEN 1 ELSE 0 END) AS compaction_count,
                0 AS bytes
            FROM (
                SELECT session_id, type, data,
                    CASE WHEN type = 'assistant' THEN '$.content' ELSE NULL END AS path
                FROM session_message
                WHERE session_id IN (SELECT id FROM window)
            ) r
            LEFT JOIN json_each(r.data, r.path) j
            GROUP BY r.session_id
        ) p ON p.session_id = w.id
        ORDER BY w.time_updated DESC";

    let summaries = v2_listing_rows(
        conn,
        sql,
        rusqlite::params![hours_back as i64, cutoff, directory, LISTING_ROW_CAP as i64],
    );

    // Child links for the returned rows only (v2 registry), most recent first.
    let mut children: HashMap<String, Vec<String>> = HashMap::new();
    if !summaries.is_empty() {
        let ids: Vec<&str> = summaries.iter().map(|s| s.session_id.as_str()).collect();
        let placeholders = std::iter::repeat_n("?", ids.len())
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT parent_id, id FROM session_v2 WHERE parent_id IN ({placeholders}) \
             ORDER BY time_updated DESC"
        );
        if let Ok(mut stmt) = conn.prepare(&sql)
            && let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(ids.iter()), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
        {
            for row in rows.flatten() {
                children.entry(row.0).or_default().push(row.1);
            }
        }
    }
    let mut sessions = summaries;
    for summary in &mut sessions {
        summary.child_sessions = children.remove(&summary.session_id).unwrap_or_default();
    }
    SessionListing {
        sessions,
        window_count,
    }
}

fn v2_attach_children(conn: &Connection, mut listing: SessionListing) -> SessionListing {
    let mut children: HashMap<String, Vec<String>> = HashMap::new();
    if !listing.sessions.is_empty() {
        let ids: Vec<&str> = listing
            .sessions
            .iter()
            .map(|s| s.session_id.as_str())
            .collect();
        let placeholders = std::iter::repeat_n("?", ids.len())
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT parent_id, id FROM session_v2 WHERE parent_id IN ({placeholders}) \
             ORDER BY time_updated DESC"
        );
        if let Ok(mut stmt) = conn.prepare(&sql)
            && let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(ids.iter()), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
        {
            for row in rows.flatten() {
                children.entry(row.0).or_default().push(row.1);
            }
        }
    }
    for summary in &mut listing.sessions {
        summary.child_sessions = children.remove(&summary.session_id).unwrap_or_default();
    }
    if listing.window_count == 0 {
        // The unscoped listing's window is the whole store.
        listing.window_count = listing.sessions.len();
    }
    listing
}

/// Run a v2 listing query and map the rows. A failed prepare or query is
/// logged with a degraded listing — damage visible, never fatal.
fn v2_listing_rows(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> Vec<SessionSummary> {
    let mut stmt = match conn.prepare(sql) {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!("opencode v2 session listing query failed: {e}");
            return Vec::new();
        }
    };
    let rows = stmt.query_map(params, |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, i64>(4)?,
            row.get::<_, i64>(5)?,
            row.get::<_, i64>(6)?,
            row.get::<_, i64>(7)?,
            row.get::<_, i64>(8)?,
            row.get::<_, i64>(9)?,
            row.get::<_, i64>(10)?,
            row.get::<_, i64>(11)?,
            row.get::<_, i64>(12)?,
        ))
    });
    let rows = match rows {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("opencode v2 session listing failed: {e}");
            return Vec::new();
        }
    };
    let mut summaries: Vec<SessionSummary> = rows.flatten().map(v2_summary_from_row).collect();
    attach_session_models(conn, &mut summaries);
    summaries
}

/// Attach session-level model identity with one batched query. V2 reads the
/// registry's `model` column; legacy stores have no session column, so the
/// latest recorded assistant identity is the convenience/default. Older or
/// partial v2 fixtures without the optional column simply leave the field
/// absent; listing remains available.
fn attach_session_models(conn: &Connection, summaries: &mut [SessionSummary]) {
    if summaries.is_empty() {
        return;
    }
    let ids: Vec<&str> = summaries
        .iter()
        .map(|summary| summary.session_id.as_str())
        .collect();
    let placeholders = std::iter::repeat_n("?", ids.len())
        .collect::<Vec<_>>()
        .join(", ");
    let models: HashMap<String, ModelIdentity> = if store_layout(conn) == StoreLayout::V2 {
        let sql = format!("SELECT id, model FROM session_v2 WHERE id IN ({placeholders})");
        let Ok(mut stmt) = conn.prepare(&sql) else {
            return;
        };
        let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(ids.iter()), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        }) else {
            return;
        };
        rows.flatten()
            .filter_map(|(id, raw)| {
                let raw = raw?;
                let value: Value = serde_json::from_str(&raw).ok()?;
                ModelIdentity::from_harness_value(&value).map(|model| (id, model))
            })
            .collect()
    } else {
        let sql = format!(
            "SELECT session_id, data FROM (
                 SELECT session_id, data,
                     ROW_NUMBER() OVER (
                         PARTITION BY session_id
                         ORDER BY time_created DESC, id DESC
                     ) AS position
                 FROM message
                 WHERE session_id IN ({placeholders})
                   AND json_extract(data, '$.role') = 'assistant'
             ) WHERE position = 1"
        );
        let Ok(mut stmt) = conn.prepare(&sql) else {
            return;
        };
        let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(ids.iter()), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        }) else {
            return;
        };
        rows.flatten()
            .filter_map(|(id, raw)| {
                let value: Value = serde_json::from_str(&raw).ok()?;
                opencode_message_model(&value).map(|model| (id, model))
            })
            .collect()
    };
    for summary in summaries {
        summary.model = models.get(&summary.session_id).cloned();
    }
}

/// The session-level model is a convenience/default only. Per-message reads
/// use `session_message.data.model` directly and never call this helper.
fn session_model(conn: &Connection, full_id: &str) -> Option<ModelIdentity> {
    if store_layout(conn) == StoreLayout::V2 {
        let raw: Option<String> = conn
            .query_row(
                "SELECT model FROM session_v2 WHERE id = ?1",
                [full_id],
                |row| row.get(0),
            )
            .ok()?;
        let value: Value = serde_json::from_str(&raw?).ok()?;
        return ModelIdentity::from_harness_value(&value);
    }
    let raw: String = conn
        .query_row(
            "SELECT data FROM message
             WHERE session_id = ?1 AND json_extract(data, '$.role') = 'assistant'
             ORDER BY time_created DESC, id DESC LIMIT 1",
            [full_id],
            |row| row.get(0),
        )
        .ok()?;
    let value: Value = serde_json::from_str(&raw).ok()?;
    opencode_message_model(&value)
}

/// One cheap single-row query for the staleness check: the session's
/// `time_updated` only — never the full `list_sessions` aggregates. The v2
/// registry is checked first: in a 2.2 store it is the one that still moves.
fn session_time_updated(conn: &Connection, full_id: &str) -> Option<i64> {
    if store_layout(conn) == StoreLayout::V2 {
        return conn
            .query_row(
                "SELECT time_updated FROM session_v2 WHERE id = ?1",
                [full_id],
                |r| r.get(0),
            )
            .ok();
    }
    conn.query_row(
        "SELECT time_updated FROM session WHERE id = ?1",
        [full_id],
        |r| r.get(0),
    )
    .ok()
}

/// Load every `todowrite` flush of a session, in part-stream order. The
/// stream is filtered in Rust, exactly like `load_messages`: a part whose
/// JSON is unparseable is skipped with a warning (done in the stream
/// builder), never fatal and never silently empty. `full = false` slices at
/// the session's last compaction part — rows before the marker are dropped,
/// mirroring how `read_session_from_compaction` finds the marker.
fn load_todo_writes(conn: &Connection, full_id: &str, full: bool) -> ReadResult<Vec<TodoWrite>> {
    let stream = load_part_stream(conn, full_id)?;

    // One ordered pass: remember the last compaction part's position, keep
    // what the window allows. The slice is positional, not by time — 2.2
    // rows can carry identical timestamps (seq is the log order).
    let mut last_compaction: Option<usize> = None;
    let mut parsed: Vec<(Value, Value)> = Vec::new();
    for (index, (msg, part, _time, _)) in stream.into_iter().enumerate() {
        if part.get("type").and_then(|t| t.as_str()) == Some("compaction") {
            last_compaction = Some(index);
        }
        parsed.push((msg, part));
    }

    let mut writes = Vec::new();
    for (index, (msg, part)) in parsed.into_iter().enumerate() {
        if !full && last_compaction.is_some_and(|marker| index < marker) {
            continue;
        }
        if part.get("type").and_then(|t| t.as_str()) != Some("tool") {
            continue;
        }
        if part.get("tool").and_then(|t| t.as_str()) != Some("todowrite") {
            continue;
        }
        let timestamp = msg
            .get("time")
            .and_then(|t| t.get("created"))
            .and_then(|t| t.as_i64())
            .map(ms_to_iso8601);
        let Some(todos) = todo_items_from_part(&part, full_id) else {
            continue;
        };
        writes.push(TodoWrite { timestamp, todos });
    }
    Ok(writes)
}

/// The todo list a todowrite part carried, or `None` when the part is not a
/// flush: a failed call (`input` without a `todos` list) is skipped quietly,
/// while a todo list that is present but unparseable — a JSON-encoded
/// `input` or `todos` string that does not parse, a non-array `todos`, an
/// item without a string `content` — is skipped with a warning, so the
/// damage is diagnosable. Both `input` and `todos` are accepted as JSON
/// objects or as JSON-encoded strings (both shapes occur in the live store).
fn todo_items_from_part(part: &Value, full_id: &str) -> Option<Vec<TodoItemState>> {
    let input = part.get("state")?.get("input")?;
    let input = match input {
        Value::String(s) => match serde_json::from_str::<Value>(s) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(
                    "opencode session {full_id}: skipping todowrite part with an unparseable input: {e}"
                );
                return None;
            }
        },
        other => other.clone(),
    };
    let todos = input.get("todos")?;
    let todos = match todos {
        Value::String(s) => match serde_json::from_str::<Value>(s) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(
                    "opencode session {full_id}: skipping todowrite part with an unparseable todos list: {e}"
                );
                return None;
            }
        },
        other => other.clone(),
    };
    let arr = match todos.as_array() {
        Some(a) => a,
        None => {
            tracing::warn!(
                "opencode session {full_id}: skipping todowrite part whose todos is not an array"
            );
            return None;
        }
    };
    let mut items = Vec::with_capacity(arr.len());
    for item in arr {
        match serde_json::from_value::<TodoItemState>(item.clone()) {
            Ok(i) => items.push(i),
            Err(e) => {
                tracing::warn!(
                    "opencode session {full_id}: skipping todowrite part with an unparseable todo item: {e}"
                );
                return None;
            }
        }
    }
    Some(items)
}

/// The Q/A pairs of a session, read from the raw question-tool parts of the
/// part stream. The full question text, header and options live in
/// `state.input.questions`, and the answers in `state.metadata.answers` —
/// one pick list per question, joined with "; " when a multi-select picked
/// several. A completed part without metadata falls back to the
/// `state.output` text (`"question"="answer"` pairs). Pending or otherwise
/// unfinished question parts yield no pair.
fn load_qa_pairs(conn: &Connection, full_id: &str, full: bool) -> ReadResult<Vec<QaPair>> {
    let stream = load_part_stream(conn, full_id)?;
    let last_compaction = stream
        .iter()
        .enumerate()
        .filter(|(_, (_, part, _, _))| {
            part.get("type").and_then(|t| t.as_str()) == Some("compaction")
        })
        .map(|(index, _)| index)
        .next_back();

    let mut pairs = Vec::new();
    for (index, (msg, part, _time, _)) in stream.into_iter().enumerate() {
        if !full && last_compaction.is_some_and(|marker| index < marker) {
            continue;
        }
        if part.get("type").and_then(|t| t.as_str()) != Some("tool")
            || part.get("tool").and_then(|t| t.as_str()) != Some("question")
        {
            continue;
        }
        let Some(state) = part.get("state") else {
            continue;
        };
        if state.get("status").and_then(|s| s.as_str()) != Some("completed") {
            continue;
        }
        let timestamp = msg
            .get("time")
            .and_then(|t| t.get("created"))
            .and_then(|t| t.as_i64())
            .map(ms_to_iso8601);
        let questions = state
            .get("input")
            .map(|i| i.to_string())
            .map(|i| parse_questions_payload(&i))
            .unwrap_or_default();
        if questions.is_empty() {
            continue;
        }

        // One pick list per question from metadata, when present.
        let metadata_answers: Vec<Vec<String>> = state
            .get("metadata")
            .and_then(|m| m.get("answers"))
            .and_then(|a| a.as_array())
            .map(|arr| {
                arr.iter()
                    .map(|picks| {
                        picks
                            .as_array()
                            .map(|ps| {
                                ps.iter()
                                    .filter_map(|p| p.as_str().map(String::from))
                                    .collect()
                            })
                            .unwrap_or_default()
                    })
                    .collect()
            })
            .unwrap_or_default();

        for (i, q) in questions.iter().enumerate() {
            let mut answers: Vec<String> = metadata_answers
                .get(i)
                .filter(|picks| !picks.is_empty())
                .map(|picks| vec![picks.join("; ")])
                .unwrap_or_default();
            if answers.is_empty() {
                // Fallback: the `"question"="answer"` pairs of the
                // output text, matched by question text first.
                let output = render_tool_state_content(state);
                let from_output = answers_from_output(&output);
                match from_output
                    .iter()
                    .find(|(question, _)| question == &q.question)
                    .or_else(|| from_output.get(i))
                {
                    Some((_, answer)) => answers = vec![answer.clone()],
                    None => continue,
                }
            }
            pairs.push(QaPair {
                question: q.question.clone(),
                header: q.header.clone(),
                options: q.options.clone(),
                answers,
                timestamp: timestamp.clone(),
            });
        }
    }
    Ok(pairs)
}

/// The answers stated in a question part's `output` text
/// (`User has answered your questions: "q"="a", "q2"="a2"`), as
/// (question, answer) pairs. `"…"` inside an answer is handled
/// escape-aware; text that does not parse yields whatever pairs it carries.
fn answers_from_output(output: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = output.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'"' {
            i += 1;
            continue;
        }
        let Some((key, rest)) = parse_quoted_string(&output[i..]) else {
            i += 1;
            continue;
        };
        i = output.len() - rest.len();
        let rest = output[i..].trim_start();
        let Some(after_eq) = rest.strip_prefix('=') else {
            continue;
        };
        let after_eq = after_eq.trim_start();
        if !after_eq.starts_with('"') {
            continue;
        }
        let Some((value, tail)) = parse_quoted_string(after_eq) else {
            continue;
        };
        i = output.len() - tail.len();
        out.push((key, value));
    }
    out
}

/// Compute the profile from SQLite for an already-resolved session id.
fn profile_session_sqlite(conn: &Connection, full_id: &str) -> ReadResult<SessionProfile> {
    // Payload size and line count come from the layout that owns this
    // session: in a 2.2 store the legacy message/part tables are the frozen
    // migration copy and answer 0 for a session 2.2 wrote after the bump.
    let (file_size, line_count): (i64, i64) = if store_layout(conn) == StoreLayout::V2 {
        conn.query_row(
            "SELECT COALESCE(SUM(length(data)), 0),
                COALESCE(SUM(CASE WHEN type = 'assistant'
                    THEN json_array_length(data, '$.content') ELSE 1 END), 0)
             FROM session_message WHERE session_id = ?1",
            [full_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap_or((0, 0))
    } else {
        let size: i64 = conn
            .query_row(
                "SELECT (SELECT COALESCE(SUM(length(data)), 0) FROM message WHERE session_id = ?1)
                    + (SELECT COALESCE(SUM(length(data)), 0) FROM part WHERE session_id = ?1)",
                [full_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let lines: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM part WHERE session_id = ?1",
                [full_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        (size, lines)
    };

    let messages = load_messages(conn, full_id)?;

    let mut role_counts: HashMap<String, u64> = HashMap::new();
    let mut interesting_events = Vec::new();
    let mut last_event_line = 0u64;
    let mut first_ts: Option<String> = None;
    let mut last_ts: Option<String> = None;

    for (i, msg) in messages.iter().enumerate() {
        let line_num = (i + 1) as u64;
        if !msg.injected {
            *role_counts.entry(msg.role.clone()).or_insert(0) += 1;
        }

        if msg.content.contains("context compaction") && msg.injected {
            interesting_events.push(InterestingEvent {
                line_number: line_num,
                event_type: EventType::Compaction,
                summary: "Compaction marker".to_string(),
                gap_lines: line_num - last_event_line,
            });
            last_event_line = line_num;
        }

        if msg.role == "user" && !msg.injected && !msg.content.is_empty() {
            interesting_events.push(InterestingEvent {
                line_number: line_num,
                event_type: EventType::UserMessage,
                summary: msg.content.chars().take(80).collect(),
                gap_lines: line_num - last_event_line,
            });
            last_event_line = line_num;
        }

        if let Some(ts) = &msg.timestamp {
            if first_ts.is_none() {
                first_ts = Some(ts.clone());
            }
            last_ts = Some(ts.clone());
        }
    }

    Ok(SessionProfile {
        session_id: full_id.to_string(),
        file_size: file_size.max(0) as u64,
        line_count: line_count.max(0) as u64,
        first_ts,
        last_ts,
        role_counts,
        model: session_model(conn, full_id),
        interesting_events,
    })
}

fn model_change_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<(i64, i64, String)> {
    Ok((
        row.get::<_, i64>(0)?,
        row.get::<_, i64>(1)?,
        row.get::<_, String>(2)?,
    ))
}

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
