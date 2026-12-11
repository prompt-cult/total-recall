pub mod codex;
pub mod mock;
pub mod opencode;
pub mod pi;
pub mod vibe;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::redact::redact_secrets;

/// The single error vocabulary for every adapter read path. A read that cannot
/// prove a session is empty returns one of these instead of an empty message
/// list, so "unreadable" can never be mistaken for "nothing found".
pub type ReadResult<T> = Result<T, String>;

/// The exact record returned by a backend pointer resolver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedRecord {
    pub session_id: String,
    pub record_id: String,
    pub data: serde_json::Value,
}

/// Render a rollout-payload I/O failure, naming the path: the user has to be
/// able to see which file the tool could not read.
pub fn read_error(path: &Path, err: &std::io::Error) -> String {
    format!("cannot read rollout payload {}: {}", path.display(), err)
}

/// Render a failure to memory-map a rollout payload, naming the path.
pub fn mmap_error(path: &Path, err: &std::io::Error) -> String {
    format!("cannot mmap rollout payload {}: {}", path.display(), err)
}

/// Render an unresolvable session id against a store root, naming both.
pub fn no_session_error(root: &Path, session_id: &str) -> String {
    format!(
        "no session matching '{}' under {}",
        session_id,
        root.display()
    )
}

/// One native tool call carried by an assistant message. The summary remains
/// the compact human-readable form; these fields keep the stable identity and
/// full input available to raw extraction and result pairing.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ToolCallDetail {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub input: serde_json::Value,
}

/// Model identity recorded by a harness. Every member is explicit: an absent
/// value stays `None` and serializes as `null`; adapters never infer it from
/// session state or another message.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModelIdentity {
    pub id: Option<String>,
    #[serde(rename = "providerID")]
    pub provider_id: Option<String>,
    pub variant: Option<String>,
}

impl ModelIdentity {
    /// Parse the OpenCode-style `{id, providerID, variant}` object. An object
    /// with no recognized string member is not identity and yields `None`.
    pub fn from_harness_value(value: &serde_json::Value) -> Option<Self> {
        let object = value.as_object()?;
        let model = Self {
            id: object
                .get("id")
                .and_then(serde_json::Value::as_str)
                .map(String::from),
            provider_id: object
                .get("providerID")
                .and_then(serde_json::Value::as_str)
                .map(String::from),
            variant: object
                .get("variant")
                .and_then(serde_json::Value::as_str)
                .map(String::from),
        };
        (model.id.is_some() || model.provider_id.is_some() || model.variant.is_some())
            .then_some(model)
    }

    /// Parse Pi's per-message `{model, provider}` identity. Pi does not record
    /// OpenCode's variant member, so it remains `None`.
    pub fn from_pi_message(message: &serde_json::Value) -> Option<Self> {
        let model = Self {
            id: message
                .get("model")
                .and_then(serde_json::Value::as_str)
                .map(String::from),
            provider_id: message
                .get("provider")
                .and_then(serde_json::Value::as_str)
                .map(String::from),
            variant: None,
        };
        (model.id.is_some() || model.provider_id.is_some()).then_some(model)
    }
}

/// One explicit model-change record. `previous` is present only when the
/// harness recorded it or when it can be compared against an earlier explicit
/// model record in the same stream.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModelChange {
    pub timestamp: Option<String>,
    pub model: ModelIdentity,
    pub previous: Option<ModelIdentity>,
}

/// A single message from a rollout, normalized across harness formats.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct RolloutMessage {
    pub role: String,
    pub content: String,
    #[serde(default)]
    pub thinking: Option<String>,
    /// Internal call summaries used to attach identity to later tool records.
    /// Public extraction records strip this field at the output boundary.
    #[serde(default)]
    pub tool_calls_summary: Vec<String>,
    /// Native tool calls when the harness supplies them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_call_details: Vec<ToolCallDetail>,
    /// Native tool-call input when the harness supplies it. Summary-derived
    /// identity remains a fallback for adapters that do not carry native input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_input: Option<serde_json::Value>,
    /// Stable native call identity on a tool result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    /// Native tool name on a tool result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_name: Option<String>,
    /// Native structured tool output, when the store carries one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_output: Option<serde_json::Value>,
    /// Per-message model identity when this message's own harness record
    /// carries it. Never backfilled from session or turn state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelIdentity>,
    pub timestamp: Option<String>,
    pub injected: bool,
}

/// A raw typed entry for `extract_by_type`: one source record with its type
/// (`user` | `assistant` | `tool` | `thinking`), timestamp, and the record
/// itself as JSON. No summarization or aggregation is applied.
#[derive(Debug, Clone, serde::Serialize)]
pub struct RolloutEntry {
    pub index: usize,
    pub entry_type: String,
    pub timestamp: Option<String>,
    pub record: serde_json::Value,
}

/// Remove internal normalized-message fields from a public record. Non-empty
/// call summaries move to the existing public `tool_calls` field so assistant
/// call records keep their identity even when no tool-result record follows.
pub(crate) fn public_entry_record(record: &serde_json::Value) -> serde_json::Value {
    let mut public = record.clone();
    if let Some(map) = public.as_object_mut()
        && let Some(summary) = map.remove("tool_calls_summary")
        && summary.as_array().is_some_and(|calls| !calls.is_empty())
        && !map.contains_key("tool_calls")
    {
        map.insert("tool_calls".to_string(), summary);
    }
    public
}

/// Derive typed entries from the normalized message stream (default source for
/// `read_session_entries`). Each message maps to its role type; a non-empty
/// `thinking` payload adds a separate `thinking` entry. Callers pre-filter
/// injected messages (see `RolloutAdapter::read_session_entries`).
pub fn entries_from_messages<'a>(
    messages: impl IntoIterator<Item = &'a RolloutMessage>,
) -> Vec<RolloutEntry> {
    let mut out = Vec::new();
    // The most recent assistant message's calls identify the tool entries that
    // follow it. Stable call ids win; position is only the fallback for stores
    // that do not carry one.
    let mut pending_summaries: Vec<String> = Vec::new();
    let mut pending_details: Vec<ToolCallDetail> = Vec::new();
    let mut next_tool_call = 0usize;
    for m in messages {
        if m.role == "assistant"
            && (!m.tool_calls_summary.is_empty() || !m.tool_call_details.is_empty())
        {
            pending_summaries = m.tool_calls_summary.clone();
            pending_details = m.tool_call_details.clone();
            next_tool_call = 0;
        }
        let entry_type = match m.role.as_str() {
            "user" | "assistant" | "tool" => m.role.clone(),
            _ => continue,
        };
        let mut record = serde_json::to_value(m).unwrap_or(serde_json::Value::Null);
        if entry_type == "tool" {
            if pending_summaries.is_empty() && !m.tool_calls_summary.is_empty() {
                pending_summaries = m.tool_calls_summary.clone();
            }
            if pending_details.is_empty() && !m.tool_call_details.is_empty() {
                pending_details = m.tool_call_details.clone();
            }
            attach_result_identity(
                &mut record,
                m,
                &pending_summaries,
                &pending_details,
                &mut next_tool_call,
            );
        }
        out.push(RolloutEntry {
            index: out.len(),
            entry_type,
            timestamp: m.timestamp.clone(),
            record: public_entry_record(&record),
        });
        if let Some(t) = &m.thinking
            && !t.is_empty()
        {
            out.push(RolloutEntry {
                index: out.len(),
                entry_type: "thinking".to_string(),
                timestamp: m.timestamp.clone(),
                record: serde_json::json!({ "role": m.role, "thinking": t, "timestamp": m.timestamp }),
            });
        }
    }
    out
}

/// Attach a tool result's native identity, pairing by call id when both sides
/// carry one and using the pending call order only when the result has no id.
pub(crate) fn attach_result_identity(
    record: &mut serde_json::Value,
    result: &RolloutMessage,
    pending_summaries: &[String],
    pending_details: &[ToolCallDetail],
    cursor: &mut usize,
) {
    let by_id = result.tool_call_id.as_deref().and_then(|id| {
        pending_details
            .iter()
            .find(|call| call.id.as_deref() == Some(id))
    });
    let positional =
        if by_id.is_none() && (result.tool_call_id.is_none() || pending_details.is_empty()) {
            pending_details.get((*cursor).min(pending_details.len().saturating_sub(1)))
        } else {
            None
        };
    if let Some(call) = by_id.or(positional) {
        let matched_by_id = result
            .tool_call_id
            .as_deref()
            .is_some_and(|id| call.id.as_deref() == Some(id));
        if let serde_json::Value::Object(map) = record {
            if let Some(id) = &call.id {
                map.entry("tool_call_id".to_string())
                    .or_insert_with(|| json!(id));
            }
            map.entry("tool_call_name".to_string())
                .or_insert_with(|| json!(call.name));
            if !map.contains_key("tool_call_input") {
                map.insert("tool_call_input".to_string(), call.input.clone());
            }
            if !map.contains_key("tool_calls") && !pending_summaries.is_empty() {
                map.insert("tool_calls".to_string(), json!(pending_summaries));
            }
        }
        if !matched_by_id {
            *cursor = cursor.saturating_add(1);
        }
        return;
    }
    // A native id that matches no pending call is evidence of a different
    // call, not permission to borrow another call's summary or position.
    if result.tool_call_id.is_none() {
        attach_tool_call_identity(record, pending_summaries, cursor);
    }
}

/// Fill tool-result identity from the calls that preceded it. Stable call ids
/// win; a unique native name is the fallback for stores that omit the id on
/// the result. Existing native fields are never rewritten.
pub(crate) fn pair_tool_results(messages: &mut [RolloutMessage]) {
    let mut calls = std::collections::HashMap::<String, ToolCallDetail>::new();
    for msg in messages.iter_mut() {
        if msg.role == "assistant" {
            for call in &msg.tool_call_details {
                if let Some(id) = &call.id {
                    calls.insert(id.clone(), call.clone());
                }
            }
        } else if msg.role == "tool"
            && let Some(call) = match msg.tool_call_id.as_ref() {
                Some(id) => calls.get(id).cloned(),
                None => msg.tool_call_name.as_deref().and_then(|name| {
                    let mut matches = calls.values().filter(|call| call.name == name);
                    let first = matches.next()?;
                    if matches.next().is_some() {
                        return None;
                    }
                    Some(first.clone())
                }),
            }
        {
            if msg.tool_call_name.is_none() {
                msg.tool_call_name = Some(call.name);
            }
            if msg.tool_call_input.is_none() {
                msg.tool_call_input = Some(call.input);
            }
        }
    }
}

/// Render an entry timestamp for the `type,timestamp,json` line format:
/// ISO8601 when it parses, else a unix-epoch integer string, else "0".
pub fn entry_timestamp(ts: Option<&str>) -> String {
    match ts {
        Some(s) if is_iso8601(s) => s.to_string(),
        Some(s) if s.chars().all(|c| c.is_ascii_digit()) && !s.is_empty() => s.to_string(),
        _ => "0".to_string(),
    }
}

/// One selectable option of a question asked through a harness question tool
/// (opencode `question`, vibe `ask_user_question`).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct QaOption {
    pub label: String,
    pub description: String,
}

/// One question/answer pair extracted from a session: the question as the
/// harness asked it, its header and options where the format carries them,
/// and the answer(s) the user picked or typed. A question call that was
/// never answered, or whose prompt was cancelled, yields no pair.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct QaPair {
    pub question: String,
    pub header: Option<String>,
    pub options: Vec<QaOption>,
    pub answers: Vec<String>,
    pub timestamp: Option<String>,
}

/// One parsed answer record from a question tool's answer payload: the
/// answer text, plus the question it names when the payload carries it.
pub(crate) struct QaAnswerRecord {
    pub question: Option<String>,
    pub answer: String,
}

/// One question parsed out of a question tool call's arguments: the text,
/// its header when present, and the options offered.
pub(crate) struct ParsedQuestion {
    pub question: String,
    pub header: Option<String>,
    pub options: Vec<QaOption>,
}

/// The args JSON of a question tool call, from its normalized summary line
/// (`question({...})` / `ask_user_question({...})`). `None` for any other
/// tool.
fn question_call_args(summary: &str) -> Option<&str> {
    if !summary.starts_with("question(") && !summary.starts_with("ask_user_question(") {
        return None;
    }
    let open = summary.find('(')?;
    let args = &summary[open + 1..];
    let args = args.strip_suffix(')').unwrap_or(args);
    Some(args)
}

/// Parse the `questions` payload of a question tool call's arguments. Empty
/// when the arguments are not a recognizable question payload.
pub(crate) fn parse_questions_payload(args: &str) -> Vec<ParsedQuestion> {
    let mut out = Vec::new();
    let Ok(v) = serde_json::from_str::<serde_json::Value>(args) else {
        return out;
    };
    let Some(questions) = v.get("questions").and_then(|q| q.as_array()) else {
        return out;
    };
    for q in questions {
        let Some(question) = q.get("question").and_then(|t| t.as_str()) else {
            continue;
        };
        let header = q.get("header").and_then(|t| t.as_str()).map(String::from);
        let options = q
            .get("options")
            .and_then(|o| o.as_array())
            .map(|opts| {
                opts.iter()
                    .filter_map(|o| {
                        Some(QaOption {
                            label: o.get("label")?.as_str()?.to_string(),
                            description: o
                                .get("description")
                                .and_then(|d| d.as_str())
                                .unwrap_or("")
                                .to_string(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.push(ParsedQuestion {
            question: question.to_string(),
            header,
            options,
        });
    }
    out
}

/// One quoted string from a python-ish literal: `s` starts with `'` or `"`,
/// backslash escapes the next character. Returns the decoded string and the
/// rest of the input.
pub(crate) fn parse_quoted_string(s: &str) -> Option<(String, &str)> {
    let quote = s.chars().next()?;
    if quote != '\'' && quote != '"' {
        return None;
    }
    let mut out = String::new();
    let mut chars = s[1..].char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                let (_, escaped) = chars.next()?;
                out.push(match escaped {
                    'n' => '\n',
                    't' => '\t',
                    other => other,
                });
            }
            _ if c == quote => return Some((out, &s[1 + i + c.len_utf8()..])),
            _ => out.push(c),
        }
    }
    None
}

/// One bare python-ish scalar (True/False/None, a number): the text up to the
/// next `,`, `]`, `}` or end. Returns it and the rest of the input.
fn parse_bare_value(s: &str) -> Option<(String, &str)> {
    let end = s.find([',', ']', '}']).unwrap_or(s.len());
    Some((s[..end].trim().to_string(), &s[end..]))
}

/// One key/value pair of a python-ish dict: `'key': value`.
fn parse_dict_pair(s: &str) -> Option<(String, String, &str)> {
    let (key, rest) = parse_quoted_string(s.trim_start())?;
    let rest = rest.trim_start().strip_prefix(':')?.trim_start();
    if let Some((value, rest)) = parse_quoted_string(rest) {
        return Some((key, value, rest));
    }
    let (value, rest) = parse_bare_value(rest)?;
    Some((key, value, rest))
}

/// The `{...}` dict bodies at the top level of a python-ish list body, in
/// order, string-aware so a `}` inside a value never splits a dict.
fn python_dict_bodies(body: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' | b'"' => {
                if let Some((_, rest)) = parse_quoted_string(&body[i..]) {
                    i = body.len() - rest.len();
                    continue;
                }
                i += 1;
            }
            b'{' => {
                let start = i;
                let mut depth = 1usize;
                let mut j = i + 1;
                while j < bytes.len() && depth > 0 {
                    match bytes[j] {
                        b'\'' | b'"' => {
                            if let Some((_, rest)) = parse_quoted_string(&body[j..]) {
                                j = body.len() - rest.len();
                                continue;
                            }
                            j += 1;
                        }
                        b'{' => depth += 1,
                        b'}' => depth -= 1,
                        _ => {}
                    }
                    j += 1;
                }
                if depth == 0 {
                    out.push(&body[start + 1..j - 1]);
                }
                i = j;
            }
            _ => i += 1,
        }
    }
    out
}

/// Parse the python-ish `answers: [...]` / `cancelled: ...` text a question
/// tool writes into its result content: the answer records (question text
/// when the payload carries it) and whether the prompt was cancelled.
pub(crate) fn parse_answers_text(content: &str) -> (Vec<QaAnswerRecord>, bool) {
    let cancelled = content
        .split_once("cancelled:")
        .map(|(_, tail)| tail.trim_start().starts_with(['T', 't']))
        .unwrap_or(false);

    let Some((_, tail)) = content.split_once("answers:") else {
        return (Vec::new(), cancelled);
    };
    let Some(open) = tail.find('[') else {
        return (Vec::new(), cancelled);
    };
    let body = &tail[open + 1..];
    let close = match body.rfind(']') {
        Some(c) => c,
        None => return (Vec::new(), cancelled),
    };
    let mut records = Vec::new();
    for dict in python_dict_bodies(&body[..close]) {
        let mut question = None;
        let mut answer = None;
        let mut rest = dict;
        while !rest.trim().is_empty() {
            let Some((key, value, after)) = parse_dict_pair(rest) else {
                break;
            };
            match key.as_str() {
                "question" => question = Some(value),
                "answer" => answer = Some(value),
                _ => {}
            }
            rest = after.trim_start();
            rest = rest.strip_prefix(',').unwrap_or(rest).trim_start();
        }
        if let Some(answer) = answer {
            records.push(QaAnswerRecord { question, answer });
        }
    }
    (records, cancelled)
}

/// Pair each parsed question with its answer record: the record naming the
/// question wins, the positionally matching record is the fallback. A
/// question with no record yields no pair; with no parsed questions at all,
/// each record is its own pair (the question text from the record, or the
/// raw summary line when the record carries none).
pub(crate) fn pair_questions_with_answers(
    questions: &[ParsedQuestion],
    records: &[QaAnswerRecord],
    fallback_question: Option<&str>,
    timestamp: Option<String>,
) -> Vec<QaPair> {
    let mut pairs = Vec::new();
    if questions.is_empty() {
        for record in records {
            pairs.push(QaPair {
                question: record
                    .question
                    .clone()
                    .or_else(|| fallback_question.map(String::from))
                    .unwrap_or_default(),
                header: None,
                options: Vec::new(),
                answers: vec![record.answer.clone()],
                timestamp: timestamp.clone(),
            });
        }
        return pairs;
    }
    for (i, q) in questions.iter().enumerate() {
        let record = records
            .iter()
            .find(|r| r.question.as_deref() == Some(q.question.as_str()))
            .or_else(|| records.get(i));
        let Some(record) = record else { continue };
        pairs.push(QaPair {
            question: q.question.clone(),
            header: q.header.clone(),
            options: q.options.clone(),
            answers: vec![record.answer.clone()],
            timestamp: timestamp.clone(),
        });
    }
    pairs
}

/// The default Q/A extraction over the normalized message stream: an
/// assistant tool-call summary starting `question(`/`ask_user_question(`
/// pairs against the next tool-role message, whose content is parsed as the
/// python-ish `answers: [...]` text a question tool writes. Cancelled and
/// unpaired calls yield nothing. Harnesses whose formats carry the full
/// question payload natively (opencode, vibe) override this for headers,
/// options and multi-select answers; harnesses without question tools
/// answer an empty list, never an error.
pub(crate) fn qa_pairs_from_messages(messages: &[RolloutMessage]) -> Vec<QaPair> {
    let mut pairs = Vec::new();
    let mut used_results = std::collections::HashSet::new();
    for (i, msg) in messages.iter().enumerate() {
        if msg.role != "assistant" {
            continue;
        }
        for detail in &msg.tool_call_details {
            if !is_question_tool(&detail.name) {
                continue;
            }
            let Some((result_index, result)) = matching_tool_result(
                messages,
                i + 1,
                detail.id.as_deref(),
                Some(detail.name.as_str()),
                &used_results,
            ) else {
                continue;
            };
            let Some((records, cancelled)) = qa_answers_from_message(result) else {
                continue;
            };
            if cancelled || records.is_empty() {
                continue;
            }
            used_results.insert(result_index);
            let questions = parse_questions_payload(&detail.input.to_string());
            pairs.extend(pair_questions_with_answers(
                &questions,
                &records,
                None,
                msg.timestamp.clone(),
            ));
        }
        for summary in &msg.tool_calls_summary {
            let Some(args) = question_call_args(summary) else {
                continue;
            };
            let (name, _) = parse_tool_call_summary(summary);
            if !is_question_tool(&name)
                || msg.tool_call_details.iter().any(|call| call.name == name)
            {
                continue;
            }
            let Some((result_index, result)) =
                matching_tool_result(messages, i + 1, None, Some(&name), &used_results)
            else {
                continue;
            };
            let Some((records, cancelled)) = qa_answers_from_message(result) else {
                continue;
            };
            if cancelled || records.is_empty() {
                continue;
            }
            used_results.insert(result_index);
            let questions = parse_questions_payload(args);
            pairs.extend(pair_questions_with_answers(
                &questions,
                &records,
                Some(summary.as_str()),
                msg.timestamp.clone(),
            ));
        }
    }
    // Some unified stores write a tool effect as one tool-role record carrying
    // both the call input and its output. It is already a complete Q/A pair.
    for (index, msg) in messages.iter().enumerate() {
        if msg.role != "tool" || used_results.contains(&index) || msg.tool_call_input.is_none() {
            continue;
        }
        let is_question = msg.tool_call_name.as_deref().is_some_and(is_question_tool)
            || msg
                .tool_calls_summary
                .iter()
                .any(|s| is_question_tool(&parse_tool_call_summary(s).0));
        if !is_question {
            continue;
        }
        let Some((records, cancelled)) = qa_answers_from_message(msg) else {
            continue;
        };
        if cancelled || records.is_empty() {
            continue;
        }
        let questions = msg
            .tool_call_input
            .as_ref()
            .map(|input| parse_questions_payload(&input.to_string()))
            .unwrap_or_default();
        pairs.extend(pair_questions_with_answers(
            &questions,
            &records,
            None,
            msg.timestamp.clone(),
        ));
    }
    pairs
}

fn is_question_tool(name: &str) -> bool {
    matches!(name, "question" | "ask_user_question")
}

fn matching_tool_result<'a>(
    messages: &'a [RolloutMessage],
    start: usize,
    call_id: Option<&str>,
    name: Option<&str>,
    used: &std::collections::HashSet<usize>,
) -> Option<(usize, &'a RolloutMessage)> {
    let mut positional = None;
    for (index, msg) in messages.iter().enumerate().skip(start) {
        if msg.role != "tool" || used.contains(&index) {
            continue;
        }
        if let Some(id) = call_id
            && msg.tool_call_id.as_deref() == Some(id)
        {
            return Some((index, msg));
        }
        let id_mismatch = call_id.is_some()
            && msg.tool_call_id.is_some()
            && msg.tool_call_id.as_deref() != call_id;
        if positional.is_none()
            && !id_mismatch
            && (name.is_none()
                || msg.tool_call_name.is_none()
                || msg.tool_call_name.as_deref() == name)
        {
            positional = Some((index, msg));
        }
    }
    positional
}

fn qa_answers_from_message(msg: &RolloutMessage) -> Option<(Vec<QaAnswerRecord>, bool)> {
    if let Some(output) = &msg.tool_call_output
        && let Some((records, cancelled)) = qa_answers_from_output(output)
    {
        return Some((records, cancelled));
    }
    let (records, cancelled) = parse_answers_text(&msg.content);
    Some((records, cancelled))
}

fn qa_answers_from_output(output: &serde_json::Value) -> Option<(Vec<QaAnswerRecord>, bool)> {
    let cancelled = output
        .get("cancelled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if let Some(answers) = output.get("answers").and_then(|v| v.as_array()) {
        let records = answers
            .iter()
            .filter_map(|answer| {
                Some(QaAnswerRecord {
                    question: answer
                        .get("question")
                        .and_then(|q| q.as_str())
                        .map(String::from),
                    answer: answer_value(answer.get("answer")?)?,
                })
            })
            .collect();
        return Some((records, cancelled));
    }
    if let Some(text) = output.as_str() {
        return Some(parse_answers_text(text));
    }
    if let Some(text) = output.get("content").and_then(|v| v.as_str()) {
        return Some(parse_answers_text(text));
    }
    None
}

fn answer_value(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Array(items) => Some(
            items
                .iter()
                .filter_map(|v| v.as_str())
                .collect::<Vec<_>>()
                .join("; "),
        ),
        _ => None,
    }
}

/// Replay todo flushes from the normalized stream. Native call input is the
/// source of truth; summary-only calls remain a fallback for older stores.
pub(crate) fn todo_writes_from_messages(
    messages: &[RolloutMessage],
) -> Vec<crate::todo_history::TodoWrite> {
    use crate::todo_history::TodoWrite;

    let mut writes = Vec::new();
    let mut seen_calls = std::collections::HashSet::new();
    for msg in messages {
        for call in &msg.tool_call_details {
            if !is_todo_tool(&call.name) {
                continue;
            }
            if let Some(id) = &call.id {
                seen_calls.insert(id.clone());
            }
            if let Some(todos) = todo_items_from_input(&call.input) {
                writes.push(TodoWrite {
                    timestamp: msg.timestamp.clone(),
                    todos,
                });
            }
        }
        if msg.role == "assistant" {
            for summary in &msg.tool_calls_summary {
                let (name, args) = parse_tool_call_summary(summary);
                if !is_todo_tool(&name)
                    || msg.tool_call_details.iter().any(|call| call.name == name)
                {
                    continue;
                }
                let input = args
                    .and_then(|args| serde_json::from_str::<serde_json::Value>(&args).ok())
                    .unwrap_or(serde_json::Value::Null);
                if let Some(todos) = todo_items_from_input(&input) {
                    writes.push(TodoWrite {
                        timestamp: msg.timestamp.clone(),
                        todos,
                    });
                }
            }
        } else if msg.role == "tool"
            && !msg
                .tool_call_id
                .as_ref()
                .is_some_and(|id| seen_calls.contains(id))
            && (msg.tool_call_name.as_deref().is_some_and(is_todo_tool)
                || msg
                    .tool_calls_summary
                    .iter()
                    .any(|s| is_todo_tool(&parse_tool_call_summary(s).0)))
            && let Some(todos) = msg.tool_call_input.as_ref().and_then(todo_items_from_input)
        {
            writes.push(TodoWrite {
                timestamp: msg.timestamp.clone(),
                todos,
            });
        }
    }
    writes
}

fn is_todo_tool(name: &str) -> bool {
    matches!(name, "todowrite" | "todo_write" | "todo")
}

fn todo_items_from_input(
    input: &serde_json::Value,
) -> Option<Vec<crate::todo_history::TodoItemState>> {
    let input = match input {
        serde_json::Value::String(raw) => serde_json::from_str::<serde_json::Value>(raw).ok()?,
        other => other.clone(),
    };
    let todos = input.get("todos")?;
    let todos = match todos {
        serde_json::Value::String(raw) => serde_json::from_str::<serde_json::Value>(raw).ok()?,
        other => other.clone(),
    };
    let items = todos.as_array()?;
    items
        .iter()
        .map(|item| serde_json::from_value(item.clone()).ok())
        .collect()
}

/// Trait abstracting over different CLI tool session formats.
pub trait RolloutAdapter: Send + Sync {
    /// Name of the harness ("vibe", "opencode")
    fn name(&self) -> &'static str;

    /// Find all rollout sessions, return summary info
    fn list_sessions(&self) -> Vec<SessionSummary>;

    /// The bounded form of [`RolloutAdapter::list_sessions`]: the window
    /// (`hours_back`, in hours; `0` is no bound at this mechanism layer —
    /// policy on what a caller must pass lives above it) and the optional
    /// `directory` substring are applied where the data lives, at most
    /// [`LISTING_ROW_CAP`] most-recent rows are returned, and `window_count`
    /// says how many rows the window holds in total — the count a caller
    /// states as held back when it cannot print them all.
    fn list_sessions_scoped(&self, hours_back: u64, directory: Option<&str>) -> SessionListing;

    /// Stream messages from a specific session. Errors when the session cannot
    /// be resolved or its payload cannot be read — never an empty list.
    fn read_session(&self, session_id: &str) -> ReadResult<Vec<RolloutMessage>>;

    /// Read session using mmap for maximum throughput. Errors when the session
    /// cannot be resolved or its payload cannot be opened or mapped.
    fn read_session_mmap(&self, session_id: &str) -> ReadResult<Vec<RolloutMessage>>;

    /// Read messages from the last compaction point onward.
    /// If no compaction marker exists, returns all messages.
    fn read_session_from_compaction(&self, session_id: &str) -> ReadResult<Vec<RolloutMessage>>;

    /// Indices into the normalized message stream of the real compaction
    /// boundaries, oldest-first — what the prior-period footer and its
    /// boundary reasoning read. The default accepts only injected marker
    /// messages; adapters whose stores type compaction override this, so prose
    /// quoting the marker text cannot forge a boundary.
    fn compaction_markers(&self, messages: &[RolloutMessage]) -> Vec<usize> {
        messages
            .iter()
            .enumerate()
            .filter(|(_, m)| m.injected && m.content.contains("context compaction"))
            .map(|(i, _)| i)
            .collect()
    }

    /// Profile a session: file size, line count, role counts, interesting events
    fn profile_session(&self, session_id: &str) -> ReadResult<SessionProfile> {
        self.profile_session_opts(session_id, false)
    }

    /// Most recent session id. Default scans the full session list; adapters
    /// with a cheap store-side index override this.
    fn most_recent_session_id(&self) -> Option<String> {
        self.list_sessions()
            .into_iter()
            .next()
            .map(|s| s.session_id)
    }

    /// Resolve a (possibly partial) session id to the canonical id the
    /// listing rows carry — the id every shadow-root artefact is keyed by
    /// (the summary-cache ledger, the `summary_cache` listing marker).
    /// Adapters with a cheap store-side match override this (the opencode
    /// store answers with one indexed LIKE query); the default returns None
    /// and the caller passes the id through, exactly as `resolve_session`
    /// does for every other tool.
    ///
    /// DEPRECATED (doc-level): superseded by [`RolloutAdapter::resolve_location`],
    /// which also returns the concrete store path. The four private
    /// per-harness resolution algorithms (codex/pi `resolve_path`, opencode
    /// `resolve_session_id`, vibe's `resolve_session_dir` walk) are superseded
    /// by `resolve_location` once call sites move; this method stays for them.
    fn resolve_canonical_id(&self, _session_id: &str) -> Option<String> {
        None
    }

    /// Resolve one backend-neutral `sid://` pointer. Existing commands do not
    /// call this yet; it fixes the abstraction boundary for future read paths.
    fn resolve_pointer(&self, _pointer: &crate::sid_uri::SidUri) -> ReadResult<ResolvedRecord> {
        Err(format!(
            "pointer resolution is not available for the {} harness",
            self.name()
        ))
    }

    /// Resolve a session selector for direct indexing. The default preserves
    /// canonical-listing resolution; adapters with a cheap store-side match may
    /// override it so indexing one session never needs a full payload listing.
    fn resolve_index_session_id(&self, session_id: &str) -> Option<String> {
        self.resolve_canonical_id(session_id)
    }

    /// `profile_session` with the opt-in on-disk profile cache. `cache = true`
    /// serves the profile from `<shadow_root>/tr_<session-id>_meta.json` when
    /// it is fresh (staleness checked against this adapter's cheap
    /// time-updated source, 15 s tolerance); otherwise the profile is computed
    /// as today and the cache is rewritten. Errors when the session cannot be
    /// resolved or its payload cannot be read — never an all-zero profile.
    ///
    /// DEPRECATED (doc-level): the profile-cache staleness heuristic (15 s
    /// tolerance against a cheap source stamp) is superseded by
    /// [`RolloutAdapter::payload_stamp`] + a clock check, which give one
    /// uniform per-session stamp across harnesses.
    fn profile_session_opts(&self, session_id: &str, cache: bool) -> ReadResult<SessionProfile>;

    /// Extract only user messages (verbatim)
    fn extract_user_messages(&self, session_id: &str) -> ReadResult<Vec<String>>;

    /// Raw typed entries for `extract_by_type`: one record per user message,
    /// assistant message, tool call/result, or thinking entry, preserving the
    /// source record where the adapter can reach it. `full` reads the entire
    /// session; `false` reads from the last compaction point. Injected
    /// (synthetic) user messages are skipped unless `include_injected`.
    /// Default derives entries from the normalized message stream; adapters
    /// with access to the native format override for byte-faithful records.
    fn read_session_entries(
        &self,
        session_id: &str,
        full: bool,
        include_injected: bool,
    ) -> ReadResult<Vec<RolloutEntry>> {
        let messages = if full {
            self.read_session_mmap(session_id)
        } else {
            self.read_session_from_compaction(session_id)
        }?;
        let selected: Vec<&RolloutMessage> = messages
            .iter()
            .filter(|m| include_injected || !m.injected)
            .collect();
        Ok(entries_from_messages(selected.iter().copied()))
    }

    /// The compaction-window fact for a non-full read (see
    /// [`CompactionWindow`]): whether the read serves only the post-compaction
    /// segment and how many messages it elides. Additive — used by
    /// extract-by-type to report the slice rather than hide it (#87).
    fn compaction_window(&self, session_id: &str) -> ReadResult<CompactionWindow> {
        let messages = self.read_session(session_id)?;
        let markers = self.compaction_markers(&messages);
        Ok(compaction_window_from_markers(&markers))
    }

    /// Question/answer pairs of a session, chronologically: each question a
    /// harness question tool asked (opencode `question`, vibe
    /// `ask_user_question`) paired with the answer(s) the user selected or
    /// typed. The default pairs the normalized `question(...)` summary line
    /// against the next tool-role message; adapters with native access to
    /// the question payload override for headers, options and multi-select
    /// answers. A session without question calls reads as an empty list,
    /// never an error.
    fn read_qa_pairs(&self, session_id: &str) -> ReadResult<Vec<QaPair>> {
        self.read_qa_pairs_window(session_id, true)
    }

    /// Q/A pairs in the requested window. The default reads through the same
    /// compaction slice as every other non-full view; native readers override
    /// it when their raw format carries richer question metadata.
    fn read_qa_pairs_window(&self, session_id: &str, full: bool) -> ReadResult<Vec<QaPair>> {
        let messages = if full {
            self.read_session_mmap(session_id)?
        } else {
            self.read_session_from_compaction(session_id)?
        };
        Ok(qa_pairs_from_messages(&messages))
    }

    /// Explicit model changes recorded by the harness. The default is empty:
    /// a harness without model-switch records must not manufacture a stream.
    fn read_model_changes(&self, _session_id: &str, _full: bool) -> ReadResult<Vec<ModelChange>> {
        Ok(Vec::new())
    }

    // --- Law 1/2 seam (additive; unused by live paths until columnar/pointer
    // --- work lands). Each method has a default so a harness that has not
    // --- been migrated yet keeps compiling and behaving exactly as before.

    /// The law-1 session map: which sessions exist, which folder/repo each
    /// belongs to, start/end dates and last-modified (seconds since Unix
    /// epoch). Live — computed at call time, never cached — and uncapped in
    /// shape, unlike the bounded, presentation-shaped
    /// [`RolloutAdapter::list_sessions_scoped`] listing.
    ///
    /// Default: temporary bridge from
    /// [`RolloutAdapter::list_sessions_scoped`] (so it inherits that listing's
    /// [`LISTING_ROW_CAP`] until a harness overrides it natively). Harnesses
    /// override with their cheap store-side aggregate.
    fn session_map(&self, scope: &SessionMapScope) -> Vec<MapEntry> {
        let listing =
            self.list_sessions_scoped(scope.hours_back.unwrap_or(0), scope.directory.as_deref());
        listing
            .sessions
            .into_iter()
            .map(map_entry_from_summary)
            .collect()
    }

    /// Law 2 — the clock check: the per-session last-touched stamp, seconds
    /// since Unix epoch, for validating intermediates against time. Unknown
    /// ⇒ treated as absent (`None`).
    fn payload_stamp(&self, _session_id: &str) -> Option<i64> {
        None
    }

    /// Canonical identity and where it lives: resolve a (possibly partial)
    /// session id to `(canonical_id, concrete store path)`. Serves sid://
    /// resolution and cache keying.
    ///
    /// Default: not implemented on this harness.
    fn resolve_location(&self, _session_id: &str) -> ReadResult<(String, PathBuf)> {
        Err(format!(
            "resolve_location is not implemented on this harness ({})",
            self.name()
        ))
    }

    /// The record-level seam for columnar builds and sid:// `record=` keys:
    /// `(seq, record_key, role, timestamp, kind)`, with a stable identity —
    /// the same session always yields the same keys.
    ///
    /// Default: one record per normalized message
    /// ([`RolloutAdapter::read_session`]), `record_key` = the index string and
    /// `kind` mirrors the normalized role (thinking rides inside the assistant
    /// record). Harnesses with native fidelity override (part keys on sqlite,
    /// line numbers on JSONL).
    fn record_stream(&self, session_id: &str) -> ReadResult<Vec<RecordRef>> {
        let messages = self.read_session(session_id)?;
        Ok(messages
            .iter()
            .enumerate()
            .map(|(i, m)| RecordRef {
                seq: i as u64,
                record_key: i.to_string(),
                role: m.role.clone(),
                ts: m.timestamp.as_deref().and_then(timestamp_to_epoch_secs),
                kind: m.role.clone(),
            })
            .collect())
    }

    /// Root directory for co-located columnar/intermediate caches (laws 6/7):
    /// a sibling of the rollout store, never inside it.
    ///
    /// Default: anchors on [`RolloutAdapter::shadow_index_root`], which every
    /// adapter implements — the shadow root sits beside the store root, so the
    /// shadow root's parent holds this root as a sibling of the store root.
    fn intermediate_root(&self) -> PathBuf {
        self.shadow_index_root()
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .join(".tr_intermediates")
    }

    /// Materialize the harness-local columnar read-through artifact. The
    /// source clock and record stream are obtained from this live adapter on
    /// every call; no listing or profile cache participates in validity.
    fn materialize_intermediate(&self, session_id: &str) -> ReadResult<PathBuf> {
        let records = self.record_stream(session_id)?;
        let rows = records
            .iter()
            .map(|record| crate::read_pipeline::MaterializedRecord {
                record_key: record.record_key.clone(),
                role: record.role.clone(),
                timestamp: record.ts,
            })
            .collect::<Vec<_>>();
        let source_max = self.payload_stamp(session_id).unwrap_or_default().max(0) as u64;
        crate::read_pipeline::ColumnarStore::new(self.intermediate_root(), self.name())
            .materialize(session_id, source_max, &rows)
            .map_err(|err| format!("materialize {session_id}: {err:#}"))
    }

    /// Every `todowrite` flush of a session, in order, for `todo_history`:
    /// the whole todo list as each flush wrote it, with the ISO8601
    /// timestamp of the message that carried it. `full` reads the entire
    /// session; `false` reads from the last compaction point. The shared
    /// reader consumes native call input from the normalized stream, so a
    /// harness without question or todo tools reads as an empty history.
    fn read_todo_writes(
        &self,
        session_id: &str,
        full: bool,
    ) -> ReadResult<Vec<crate::todo_history::TodoWrite>> {
        let messages = if full {
            self.read_session_mmap(session_id)?
        } else {
            self.read_session_from_compaction(session_id)?
        };
        Ok(todo_writes_from_messages(&messages))
    }

    /// Root directory for the disposable per-session full-text shadow index
    /// (`<root>/<session_id>/`). Sibling of the rollout store, never inside it.
    ///
    /// DEPRECATED (doc-level): the tantivy search-pass auto-reindex and the
    /// summary range ledger's independent freshness regime are superseded by
    /// [`RolloutAdapter::payload_stamp`] + a clock check — one stamp per
    /// session, valid or stale, everywhere.
    fn shadow_index_root(&self) -> PathBuf;
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct SessionSummary {
    pub session_id: String,
    pub title: String,
    pub start_time: String,
    pub end_time: String,
    pub file_size: u64,
    pub line_count: u64,
    pub user_count: u64,
    pub assistant_count: u64,
    pub tool_count: u64,
    pub has_compaction: bool,
    /// Session-level model as a convenience/default. Assistant messages carry
    /// their own identity and never inherit this value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelIdentity>,
    pub directory: Option<String>,
    pub parent_session_id: Option<String>,
    pub child_sessions: Vec<String>,
    /// DEPRECATED (doc-level): computed from cache state at render time;
    /// superseded by [`RolloutAdapter::session_map`] (live, lean, uncapped).
    /// Kept until listing callers move; do not add new readers.
    pub has_tantivy_index: bool,
    /// Other directory/session names that resolve to the same underlying
    /// rollout payload as this canonical entry (e.g. a resumed session that
    /// kept its content but got a new directory name). Empty when the entry
    /// is unique. Lets callers discover aliases without a second selectable
    /// row that would double-process the store.
    pub aliases: Vec<String>,
    /// The kind of backing store the rollout lives in: a plain file tree or
    /// a database. File-backed payloads carry optional filesystem ctime/mtime;
    /// database-backed rows omit both.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend_kind: Option<BackendKind>,
    /// Payload file creation time (file-backed harnesses only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ctime: Option<std::time::SystemTime>,
    /// Payload file modification time (file-backed harnesses only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mtime: Option<std::time::SystemTime>,
    /// Set when the rollout payload could not be read (permissions, I/O
    /// error) — the entry is still listed so damage is visible, with counts
    /// from whatever could be read. Absent for a healthy payload, and also
    /// absent when the payload file simply does not exist yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_error: Option<String>,
}

/// The kind of store backing a harness's rollouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendKind {
    /// A tree of rollout files on disk (codex, pi, vibe).
    File,
    /// A database file (opencode's SQLite store).
    Database,
}

// --- Law 1/2 additive seam (session map, stamps, location, record stream) ----
// Everything below is PURE ADDITIVE: it extends the adapter surface for laws
// 1 and 2 and touches no existing method, behavior or caller. The default
// implementations are temporary bridges; harnesses override them natively as
// the per-harness work lands.

/// The scope of a [`RolloutAdapter::session_map`] call: an optional recency
/// window and an optional directory filter. `None` for a field means no bound
/// — the whole store, live and uncapped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionMapScope {
    /// Only sessions last touched within this many hours (`None` = no bound).
    pub hours_back: Option<u64>,
    /// Only sessions whose directory contains this substring (`None` = no
    /// filter).
    pub directory: Option<String>,
}

/// One row of the law-1 session map: lean identity, placement and
/// seconds-since-epoch timestamps. The map is live (never cached) and
/// uncapped — unlike the bounded, presentation-shaped [`SessionListing`].
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct MapEntry {
    /// The canonical session id (the id every shadow-root artefact is keyed
    /// by).
    pub canonical_id: String,
    /// The session's working directory, when the harness records one.
    pub folder: Option<PathBuf>,
    /// The repository root, when the harness records one.
    pub repo: Option<PathBuf>,
    /// Session start, seconds since Unix epoch.
    pub start: Option<i64>,
    /// Session end, seconds since Unix epoch.
    pub end: Option<i64>,
    /// Last touch, seconds since Unix epoch.
    pub last_modified: Option<i64>,
    /// Which store kind backs this session.
    pub backend_kind: BackendKind,
}

/// One record of a session's record stream: a stable identity (sequence
/// number + key), role, timestamp and kind — the seam columnar builds and
/// sid:// `record=` keys consume.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct RecordRef {
    /// Position of the record in the session's stream.
    pub seq: u64,
    /// Stable per-record key (line number on JSONL, part key on sqlite).
    pub record_key: String,
    /// Normalized role ("user" | "assistant" | "tool").
    pub role: String,
    /// Record time, seconds since Unix epoch, when known.
    pub ts: Option<i64>,
    /// Record kind (mirrors the normalized role in the default derivation).
    pub kind: String,
}

/// Bridge a [`SessionSummary`] to its law-1 [`MapEntry`]. This is the
/// temporary default source for [`RolloutAdapter::session_map`]: it maps the
/// bounded listing's summaries without re-reading any payload. Fallbacks: a
/// folder is carried through as-is, a repo is never known at this layer
/// (`None`), start/end come from the summary's ISO strings when parseable,
/// last_modified prefers mtime over ctime, and an undeclared backend kind
/// falls back to [`BackendKind::File`] (no harness stores rollouts outside a
/// file tree or a database).
fn map_entry_from_summary(summary: SessionSummary) -> MapEntry {
    let last_modified = summary.mtime.or(summary.ctime).and_then(system_time_secs);
    MapEntry {
        canonical_id: summary.session_id,
        folder: summary.directory.map(PathBuf::from),
        repo: None,
        start: timestamp_to_epoch_secs(&summary.start_time),
        end: timestamp_to_epoch_secs(&summary.end_time),
        last_modified,
        backend_kind: summary.backend_kind.unwrap_or(BackendKind::File),
    }
}

/// A [`std::time::SystemTime`] as seconds since Unix epoch.
fn system_time_secs(t: std::time::SystemTime) -> Option<i64> {
    t.duration_since(std::time::SystemTime::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs() as i64)
}

/// Seconds since Unix epoch for a timestamp string: a bare integer-seconds
/// string, or ISO8601 (as the harnesses emit). Anything else is `None` (law
/// 2: unknown ⇒ treat as absent).
fn timestamp_to_epoch_secs(s: &str) -> Option<i64> {
    let t = s.trim();
    if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) {
        return t.parse::<i64>().ok();
    }
    iso8601_to_epoch_secs(t)
}

/// Parse `YYYY-MM-DD'T'HH:MM:SS[.frac][Z|±HH:MM]` to seconds since Unix
/// epoch, proleptic Gregorian (leap-second `:60` collapses to `:59`).
fn iso8601_to_epoch_secs(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' {
        return None;
    }
    let field = |range: std::ops::Range<usize>| -> Option<i64> {
        std::str::from_utf8(&b[range]).ok()?.parse::<i64>().ok()
    };
    let year = field(0..4)?;
    let month = field(5..7)?;
    let day = field(8..10)?;
    let hour = field(11..13)?;
    let minute = field(14..16)?;
    let sec = field(17..19)?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || sec > 60
    {
        return None;
    }
    let sec = sec.min(59);
    let mut rest = &b[19..];
    if rest.first() == Some(&b'.') {
        rest = &rest[1..];
        while rest.first().is_some_and(|c| c.is_ascii_digit()) {
            rest = &rest[1..];
        }
    }
    let mut offset_secs = 0i64;
    if let Some((&first, tail)) = rest.split_first() {
        match first {
            b'Z' => {}
            b'+' | b'-' => {
                if tail.len() < 5 {
                    return None;
                }
                let oh = std::str::from_utf8(&tail[..2]).ok()?.parse::<i64>().ok()?;
                let om = std::str::from_utf8(&tail[3..5]).ok()?.parse::<i64>().ok()?;
                if oh > 23 || om > 59 {
                    return None;
                }
                offset_secs = oh * 3600 + om * 60;
                if first == b'-' {
                    offset_secs = -offset_secs;
                }
            }
            _ => return None,
        }
    }
    let days = days_from_civil(year, month as u32, day as u32);
    Some(days * 86400 + hour * 3600 + minute * 60 + sec - offset_secs)
}

/// Days since 1970-01-01 for a proleptic Gregorian date (civil-days
/// algorithm). Exact for the range the harnesses emit; year must stay within
/// ±292 million of the epoch.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) as i64 + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// The per-row cap on navigation ids a rendered listing row carries: the most
/// [`IDS_PER_LISTING_ROW`] child ids and the most [`IDS_PER_LISTING_ROW`]
/// alias names, with the true count of each beside them.
///
/// Ten is the value because of what it buys and what it costs. Ten ids are
/// ~350 bytes pretty-printed — enough for a caller to see a subagent fan-out
/// or an alias set and navigate from it — while a row that carries them stays
/// under a kilobyte, so the worst one row in a store can do to a 16 KiB budget
/// is a rounding error. A larger cap buys ids the caller already has another
/// route to: `parent_session_id` walks up, `child_session_count` says how deep
/// the fan-out goes, and the counts plus a narrower window get the rest.
pub const IDS_PER_LISTING_ROW: usize = 10;

/// A rendered listing row: every navigational field of a [`SessionSummary`],
/// with its two unbounded id arrays bounded to [`IDS_PER_LISTING_ROW`] and the
/// truth carried alongside in `child_session_count`, `alias_count` and
/// `notice`.
///
/// [`SessionSummary`] keeps every id the store produced — the recall table,
/// the profile and the shadow-index annotation all read the full set — so this
/// is the one place the listing's byte cost per row is expressed. An unbounded
/// array in a store that accumulates subagent children is not a slow query, it
/// is a row that can spend the whole response budget on its own.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ListingRow {
    pub session_id: String,
    pub title: String,
    pub start_time: String,
    pub end_time: String,
    pub file_size: u64,
    pub line_count: u64,
    pub user_count: u64,
    pub assistant_count: u64,
    pub tool_count: u64,
    pub has_compaction: bool,
    /// Session-level model when the harness records one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelIdentity>,
    /// How the session's rollout is stored: a file tree or a database.
    /// Database-backed rows carry no ctime/mtime, so `backend_kind` tells the
    /// caller which time fields to trust. Absent only from summaries that
    /// predate the field (never from a rendered row).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend_kind: Option<BackendKind>,
    /// Payload file creation time (file-backed harnesses only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ctime: Option<std::time::SystemTime>,
    /// Payload file modification time (file-backed harnesses only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mtime: Option<std::time::SystemTime>,
    pub directory: Option<String>,
    pub parent_session_id: Option<String>,
    /// The most recent child ids, at most [`IDS_PER_LISTING_ROW`] of them.
    pub child_sessions: Vec<String>,
    /// How many child ids the row's session actually has. Absent when the
    /// session has none — an empty array says that already.
    #[serde(skip_serializing_if = "is_zero_count")]
    pub child_session_count: usize,
    pub has_tantivy_index: bool,
    /// DEPRECATED (doc-level): the summary-cache marker, computed from cache
    /// state at render time; superseded by [`RolloutAdapter::session_map`]
    /// (live, lean, uncapped). Kept until listing callers move; do not add
    /// new readers.
    /// What the session's summary cache covers through, set by the render
    /// layer (never by the adapters): the last block's `to_id`/`to_ts`. Absent
    /// when nothing is cached — a lean row carries no weight.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary_cache: Option<crate::summary_cache::CacheThrough>,
    /// The alias names, at most [`IDS_PER_LISTING_ROW`] of them.
    pub aliases: Vec<String>,
    /// How many alias names the row's session actually has. Absent when the
    /// entry is unique — an empty array says that already.
    #[serde(skip_serializing_if = "is_zero_count")]
    pub alias_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_error: Option<String>,
    /// What this row held back, in the row itself: a caller reading one row
    /// learns that it is a partial view rather than mistaking a bounded array
    /// for the whole fan-out. Absent when nothing was held back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
}

fn is_zero_count(count: &usize) -> bool {
    *count == 0
}

impl ListingRow {
    /// Bound one summary's id arrays into a row. Cheap: at most
    /// `2 * IDS_PER_LISTING_ROW` ids are copied regardless of how many the
    /// session has.
    pub fn new(summary: &SessionSummary) -> Self {
        let (child_sessions, child_session_count) = bounded_ids(&summary.child_sessions);
        let (aliases, alias_count) = bounded_ids(&summary.aliases);
        let mut notice = Vec::new();
        if child_session_count > child_sessions.len() {
            notice.push(format!(
                "{} of {child_session_count} child_sessions not shown",
                child_session_count - child_sessions.len()
            ));
        }
        if alias_count > aliases.len() {
            notice.push(format!(
                "{} of {alias_count} aliases not shown",
                alias_count - aliases.len()
            ));
        }
        Self {
            session_id: summary.session_id.clone(),
            title: summary.title.clone(),
            start_time: summary.start_time.clone(),
            end_time: summary.end_time.clone(),
            file_size: summary.file_size,
            line_count: summary.line_count,
            user_count: summary.user_count,
            assistant_count: summary.assistant_count,
            tool_count: summary.tool_count,
            has_compaction: summary.has_compaction,
            model: summary.model.clone(),
            backend_kind: summary.backend_kind,
            ctime: summary.ctime,
            mtime: summary.mtime,
            directory: summary.directory.clone(),
            parent_session_id: summary.parent_session_id.clone(),
            child_sessions,
            child_session_count,
            has_tantivy_index: summary.has_tantivy_index,
            summary_cache: None,
            aliases,
            alias_count,
            read_error: summary.read_error.clone(),
            notice: (!notice.is_empty()).then(|| notice.join("; ")),
        }
    }
}

/// The leading [`IDS_PER_LISTING_ROW`] ids and the count they were cut from.
fn bounded_ids(ids: &[String]) -> (Vec<String>, usize) {
    let kept = IDS_PER_LISTING_ROW.min(ids.len());
    (ids[..kept].to_vec(), ids.len())
}

/// The row cap a listing query returns: at most the 200 most recent rows of
/// the requested window, most recent first. One bound, one owner at this
/// layer — the MCP listing and the recall table's rollouts listing both take
/// their cap from here, so the work a listing does can never grow with the
/// store. The MCP listing then renders as many of those rows as its response
/// budget holds, so the cap is the ceiling and the byte budget is what the
/// caller actually sees.
pub const LISTING_ROW_CAP: usize = 200;

/// A bounded listing: at most [`LISTING_ROW_CAP`] rows of the requested
/// window, most recent first, plus how many rows the window holds in total
/// — so a caller that cannot print them all can state the held-back count
/// instead of silently dropping rows.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SessionListing {
    pub sessions: Vec<SessionSummary>,
    pub window_count: usize,
}

/// One directory-filter contract for every backend: no filter matches all;
/// a missing directory passes every filter; matching is a case-insensitive
/// literal substring, so SQL LIKE metacharacters have no special meaning.
pub(crate) fn directory_passes(session_directory: Option<&str>, filter: Option<&str>) -> bool {
    let Some(filter) = filter.filter(|f| !f.is_empty()) else {
        return true;
    };
    session_directory.is_none_or(|dir| dir.to_lowercase().contains(&filter.to_lowercase()))
}

/// The window test for file-based stores: `hours_back == 0` is no bound;
/// otherwise the payload's mtime must fall inside the window. An mtime that
/// cannot be determined passes — a session whose recency is unknown stays
/// visible, the same safe default the ISO-timestamp filters keep.
pub(crate) fn mtime_in_window(mtime: Option<std::time::SystemTime>, hours_back: u64) -> bool {
    let Some(cutoff) = std::time::SystemTime::now().checked_sub(std::time::Duration::from_secs(
        hours_back.saturating_mul(3600),
    )) else {
        return true;
    };
    hours_back == 0 || mtime.is_none_or(|m| m >= cutoff)
}

/// Assemble the bounded listing from one window's rows keyed by mtime:
/// sorted most-recent-first, capped at [`LISTING_ROW_CAP`], with the full
/// window count reported so held-back rows are stated, not silent.
pub(crate) fn listing_by_mtime(
    mut rows: Vec<(Option<std::time::SystemTime>, SessionSummary)>,
) -> SessionListing {
    rows.sort_by_key(|(mtime, _)| std::cmp::Reverse(*mtime));
    let window_count = rows.len();
    rows.truncate(LISTING_ROW_CAP);
    SessionListing {
        sessions: rows.into_iter().map(|(_, s)| s).collect(),
        window_count,
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct SessionProfile {
    pub session_id: String,
    pub file_size: u64,
    pub line_count: u64,
    pub first_ts: Option<String>,
    pub last_ts: Option<String>,
    pub role_counts: HashMap<String, u64>,
    /// Session-level model as a convenience/default, never a per-message
    /// backfill source.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelIdentity>,
    /// DEPRECATED (doc-level): computed from cache state at render time;
    /// superseded by [`RolloutAdapter::session_map`] (live, lean, uncapped).
    /// Kept until callers move; do not add new readers.
    pub has_tantivy_index: bool,
    pub interesting_events: Vec<InterestingEvent>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct InterestingEvent {
    pub line_number: u64,
    pub event_type: EventType,
    pub summary: String,
    pub gap_lines: u64,
}

#[derive(Debug, Clone, serde::Serialize, PartialEq)]
pub enum EventType {
    Compaction,
    TodoCreate,
    TodoUpdate,
    TodoDelete,
    GitCommit,
    GitPush,
    GitTag,
    UserMessage,
}

/// Summarize a tool call into a compact one-line description.
/// The compaction-window fact for a non-full read: did the slice begin at a
/// compaction boundary, and how many messages were elided in front of it?
/// Reported by extract-by-type so the boundary is never silent (#87).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct CompactionWindow {
    pub begins_at_compaction: bool,
    pub elided_messages: usize,
}

/// Compute [`CompactionWindow`] from a message stream using the shared
/// substring marker (the same rule as
/// [`RolloutAdapter::compaction_markers`]).
pub fn compaction_window_of(messages: &[RolloutMessage]) -> CompactionWindow {
    let markers: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter(|(_, m)| m.injected && m.content.contains("context compaction"))
        .map(|(i, _)| i)
        .collect();
    compaction_window_from_markers(&markers)
}

/// The compaction-window fact for an adapter's own marker list.
pub(crate) fn compaction_window_from_markers(markers: &[usize]) -> CompactionWindow {
    match markers.last() {
        Some(&i) => CompactionWindow {
            begins_at_compaction: true,
            elided_messages: i + 1,
        },
        None => CompactionWindow {
            begins_at_compaction: false,
            elided_messages: 0,
        },
    }
}

/// Slice from the adapter's last real compaction marker.
pub(crate) fn slice_from_markers(
    mut messages: Vec<RolloutMessage>,
    markers: &[usize],
) -> Vec<RolloutMessage> {
    if let Some(&start) = markers.last() {
        drop(messages.drain(..start));
    }
    messages
}

/// Split a tool-call summary line (as produced by [`summarize_tool_call`])
/// into its call name and argument text, best-effort: `bash: …` form first,
/// then `name(args)`, else the whole line as the name with no args.
pub fn parse_tool_call_summary(summary: &str) -> (String, Option<String>) {
    let s = summary.trim();
    if let Some(cmd) = s.strip_prefix("bash:") {
        return ("bash".to_string(), Some(cmd.trim().to_string()));
    }
    if let Some(open) = s.find('(') {
        let name = s[..open].trim();
        let rest = s[open + 1..].trim();
        let args = rest.strip_suffix(')').map(str::trim).unwrap_or(rest);
        return (name.to_string(), Some(args.to_string()));
    }
    (s.to_string(), None)
}

/// Attach tool-call identity to a tool-entry record from the assistant
/// message that preceded it (the `tool_calls_summary` list). Pure additive
/// metadata — never rewrites existing fields. `cursor` advances so multiple
/// tool entries consume the pending call list in order.
pub fn attach_tool_call_identity(
    record: &mut serde_json::Value,
    pending: &[String],
    cursor: &mut usize,
) {
    if pending.is_empty() {
        return;
    }
    let idx = (*cursor).min(pending.len() - 1);
    let (name, args) = parse_tool_call_summary(&pending[idx]);
    *cursor = cursor.saturating_add(1);
    if let serde_json::Value::Object(map) = record {
        map.entry("tool_call_name".to_string())
            .or_insert_with(|| serde_json::Value::String(name));
        map.entry("tool_call_input".to_string())
            .or_insert_with(|| serde_json::json!(args));
        map.entry("tool_calls".to_string())
            .or_insert_with(|| serde_json::json!(pending));
    }
}

pub fn summarize_tool_call(name: &str, args_str: &str) -> String {
    let args: serde_json::Value = match serde_json::from_str(args_str) {
        Ok(v) => v,
        Err(_) => return format!("{}({})", name, truncate_chars(args_str, 200)),
    };

    match name {
        "bash" => {
            let cmd = args.get("command").and_then(|v| v.as_str()).unwrap_or("");
            format!("bash: {}", truncate_chars(cmd, 300))
        }
        "write_file" => {
            let fp = args
                .get("file_path")
                .and_then(|v| v.as_str())
                .unwrap_or("?");
            let content_len = args
                .get("content")
                .and_then(|v| v.as_str())
                .map(|s| s.len())
                .unwrap_or(0);
            format!("write_file({}, {} chars)", fp, content_len)
        }
        "edit" => {
            let fp = args
                .get("file_path")
                .or_else(|| args.get("path"))
                .and_then(|v| v.as_str())
                .unwrap_or("?");
            let old_len = args
                .get("old_string")
                .or_else(|| args.get("oldString"))
                .and_then(|v| v.as_str())
                .map(|s| s.len())
                .unwrap_or(0);
            format!("edit({}, {} chars replaced)", fp, old_len)
        }
        "read_file" => {
            let fp = args
                .get("file_path")
                .or_else(|| args.get("path"))
                .and_then(|v| v.as_str())
                .unwrap_or("?");
            format!("read_file({})", fp)
        }
        "grep" => {
            let pattern = args.get("pattern").and_then(|v| v.as_str()).unwrap_or("?");
            let path = args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
            format!("grep({}, {})", pattern, path)
        }
        "task" => {
            let agent = args.get("agent").and_then(|v| v.as_str()).unwrap_or("?");
            format!("task({})", agent)
        }
        "todo" => {
            let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("?");
            format!("todo({})", action)
        }
        "skill" => {
            let skill_name = args.get("name").and_then(|v| v.as_str()).unwrap_or("?");
            format!("skill({})", skill_name)
        }
        _ => {
            let s = serde_json::to_string(&args).unwrap_or_default();
            format!("{}({})", name, truncate_chars(&s, 300))
        }
    }
}

/// Convert messages to a compact text representation for the LLM.
/// Tool calls and results are summarized, not dumped verbatim.
///
/// Every string that enters the output is redacted first
/// ([`crate::redact::redact_secrets`]) and truncated second. That order is
/// load-bearing: a snip can cut a key in half, and a half key is a prefix that
/// no redactor will recognise on the way out. This is the single funnel for
/// every LLM prompt built from a session, so the redaction cannot be bypassed
/// by reaching for a different prompt builder.
pub fn messages_to_text(messages: &[RolloutMessage]) -> String {
    messages
        .iter()
        .filter_map(message_to_text)
        .collect::<Vec<_>>()
        .join("\n")
}

/// One message's block of [`messages_to_text`].
///
/// Split out so a byte-bounded prompt builder can render the newest messages
/// only, instead of formatting a whole session it is about to drop. Joining the
/// non-empty blocks of [`message_to_text`] with a newline reproduces
/// [`messages_to_text`] exactly; a message that contributes no lines
/// contributes no block, and so no extra separator.
pub fn message_to_text(msg: &RolloutMessage) -> Option<String> {
    let mut lines = Vec::new();
    let role = msg.role.to_uppercase();

    for tc_summary in &msg.tool_calls_summary {
        lines.push(format!("  {} -> {}", role, redact_secrets(tc_summary)));
    }

    if !msg.content.is_empty() {
        let content = redact_secrets(&msg.content);
        if role == "TOOL" {
            let truncated = truncate_chars(&content, 500);
            lines.push(format!("  TOOL RESULT: {}", truncated));
            if content.len() > 500 {
                lines.push("  ... (truncated)".to_string());
            }
        } else {
            let truncated = truncate_chars(&content, 1500);
            lines.push(format!("[{}]", role));
            lines.push(truncated.to_string());
            if content.len() > 1500 {
                lines.push("... (truncated)".to_string());
            }
        }
        lines.push(String::new());
    }

    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    }
}

/// Does `s` look like an ISO8601 timestamp (so it can be compared
/// lexicographically against a cutoff)? Unparsable times are kept by the
/// bound filters (safe default).
pub fn is_iso8601(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 19 && b[4] == b'-' && b[7] == b'-' && (b[10] == b'T' || b[10] == b' ')
}

/// Truncate a string to at most `max_bytes` without splitting a UTF-8 character.
pub fn truncate_chars(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Resolve a partial session ID to a full session directory path.
/// Returns the most recent matching session if multiple match.
pub fn resolve_session_dir(root: &PathBuf, partial_id: &str) -> Option<PathBuf> {
    let entries = match std::fs::read_dir(root) {
        Ok(e) => e,
        Err(e) => {
            tracing::warn!("store {}: cannot be listed: {e}", root.display());
            return None;
        }
    };
    let mut matches: Vec<(PathBuf, std::time::SystemTime)> = Vec::new();

    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.contains(partial_id)
            && let Ok(meta) = entry.metadata()
        {
            let mtime = meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            matches.push((entry.path(), mtime));
        }
    }

    matches.sort_by_key(|b| std::cmp::Reverse(b.1));
    matches.into_iter().next().map(|(p, _)| p)
}

/// Slice messages from the last compaction marker onward.
/// If no compaction marker is found, returns all messages.
pub fn slice_from_compaction(messages: Vec<RolloutMessage>) -> Vec<RolloutMessage> {
    let markers: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter(|(_, m)| m.injected && m.content.contains("context compaction"))
        .map(|(i, _)| i)
        .collect();
    slice_from_markers(messages, &markers)
}

// --- Storage-root environment overrides -------------------------------------

/// Per-harness environment variable that overrides the storage root.
/// When set (non-empty), the adapter reads from this path instead of the
/// `$HOME`-derived live store. Used to point the CLI and MCP server at
/// fixtures or simulated data without ever touching live sessions.
pub const VIBE_ROOT_ENV_VAR: &str = "TOTAL_RECALL_VIBE_ROOT";
pub const OPENCODE_ROOT_ENV_VAR: &str = "TOTAL_RECALL_OPENCODE_ROOT";
pub const CODEX_ROOT_ENV_VAR: &str = "TOTAL_RECALL_CODEX_ROOT";
pub const PI_ROOT_ENV_VAR: &str = "TOTAL_RECALL_PI_ROOT";

/// The product's own name for the vibe root: `mistral-vibe` is the harness
/// this tool calls `vibe`, and this variable points at the same store.
pub const MISTRAL_VIBE_ROOT_ENV_VAR: &str = "TOTAL_RECALL_MISTRAL_VIBE_ROOT";

/// Read a root-override env var. Empty string counts as unset.
pub fn env_root(var: &str) -> Option<PathBuf> {
    std::env::var(var)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from)
}

/// Resolve an adapter storage root from its non-empty environment override or
/// built-in `$HOME`-derived default. Explicit roots are selected above this
/// helper by `make_adapter` and the adapters' `with_root` constructors.
pub fn resolve_root(var: &str, home_segments: &[&str]) -> PathBuf {
    if let Some(path) = env_root(var) {
        return path;
    }
    let mut path = std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    for seg in home_segments {
        path.push(seg);
    }
    path
}

/// The full extract-by-type kind list: the four raw message-derived kinds and
/// the derived kinds folded in from adapter accessors.
pub const EXTRACT_TYPES: [&str; 8] = [
    "user",
    "assistant",
    "tool",
    "thinking",
    "todo",
    "compaction",
    "questions",
    "model_change",
];

/// The derived entry kinds an `extract-by-type` call materializes from the
/// adapter's own accessors rather than the raw entry stream. `all` includes
/// every one of them.
pub fn derived_extract_types(kinds: &[&str]) -> Vec<&'static str> {
    DERIVED_KINDS
        .iter()
        .copied()
        .filter(|k| kinds.contains(k))
        .collect()
}

/// The derived kinds in their fixed fold order.
pub const DERIVED_KINDS: [&str; 4] = ["todo", "compaction", "questions", "model_change"];

/// Build the derived (non-message) entries for the extended
/// `extract-by-type` kinds. Ordering: within each kind, ts order of the
/// source; kinds appear in [`DERIVED_KINDS`] order after the base
/// message-derived entries. A kind the harness cannot serve (e.g. todo
/// history on a harness without todowrite access) is skipped, not fatal —
/// its reason is carried in [`DerivedEntries::notices`].
pub fn derived_entries(
    adapter: &dyn RolloutAdapter,
    session_id: &str,
    full: bool,
    kinds: &[&str],
) -> DerivedEntries {
    let mut out: Vec<RolloutEntry> = Vec::new();
    let mut notices: Vec<String> = Vec::new();
    for kind in derived_extract_types(kinds) {
        let wanted: Vec<RolloutEntry> = match kind {
            "todo" => {
                let writes = match adapter.read_todo_writes(session_id, full) {
                    Ok(w) => w,
                    Err(e) => {
                        notices.push(format!("type 'todo' unavailable: {e}"));
                        continue;
                    }
                };
                crate::todo_history::diff_todo_states(&writes)
                    .into_iter()
                    .map(|e| {
                        let ts = e.ts.clone();
                        RolloutEntry {
                            index: 0,
                            entry_type: "todo".to_string(),
                            timestamp: Some(ts),
                            record: serde_json::to_value(&e).unwrap_or_default(),
                        }
                    })
                    .collect()
            }
            "compaction" => {
                let messages = match adapter.read_session_mmap(session_id) {
                    Ok(m) => m,
                    Err(e) => {
                        notices.push(format!("type 'compaction' unavailable: {e}"));
                        continue;
                    }
                };
                let markers = adapter.compaction_markers(&messages);
                let start = if full {
                    0
                } else {
                    markers.last().copied().unwrap_or(0)
                };
                markers
                    .into_iter()
                    .filter(|i| *i >= start)
                    .map(|i| {
                        let ts = messages[i].timestamp.clone();
                        RolloutEntry {
                            index: 0,
                            entry_type: "compaction".to_string(),
                            timestamp: ts.clone(),
                            record: serde_json::json!({
                                "type": "compaction",
                                "message": i + 1,
                                "ts": ts.unwrap_or_default(),
                            }),
                        }
                    })
                    .collect()
            }
            "questions" => {
                let pairs = match adapter.read_qa_pairs_window(session_id, full) {
                    Ok(p) => p,
                    Err(e) => {
                        notices.push(format!("type 'questions' unavailable: {e}"));
                        continue;
                    }
                };
                pairs
                    .into_iter()
                    .map(|p| RolloutEntry {
                        index: 0,
                        entry_type: "questions".to_string(),
                        timestamp: p.timestamp.clone(),
                        record: serde_json::to_value(&p).unwrap_or_default(),
                    })
                    .collect()
            }
            "model_change" => {
                let changes = match adapter.read_model_changes(session_id, full) {
                    Ok(changes) => changes,
                    Err(e) => {
                        notices.push(format!("type 'model_change' unavailable: {e}"));
                        continue;
                    }
                };
                changes
                    .into_iter()
                    .map(|change| RolloutEntry {
                        index: 0,
                        entry_type: "model_change".to_string(),
                        timestamp: change.timestamp.clone(),
                        record: serde_json::json!({
                            "model": change.model,
                            "previous": change.previous,
                        }),
                    })
                    .collect()
            }
            _ => unreachable!("derived kinds are closed over DERIVED_KINDS"),
        };
        out.extend(wanted);
    }
    // Indexes are assigned after the merge, dense over the derived block.
    for (n, e) in out.iter_mut().enumerate() {
        e.index = n;
    }
    DerivedEntries {
        entries: out,
        notices,
    }
}

/// The derived entries plus the per-kind skip notices: a kind the harness
/// cannot serve is skipped with its reason surfaced to the caller.
pub struct DerivedEntries {
    pub entries: Vec<RolloutEntry>,
    pub notices: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool_result(id: Option<&str>) -> RolloutMessage {
        RolloutMessage {
            role: "tool".to_string(),
            content: "ok".to_string(),
            tool_call_id: id.map(String::from),
            ..Default::default()
        }
    }

    #[test]
    fn result_identity_omits_an_unknown_call_id() {
        let details = vec![ToolCallDetail {
            id: None,
            name: "bash".to_string(),
            input: json!({"command": "pwd"}),
        }];
        let summaries = vec!["bash: pwd".to_string()];
        let mut record = json!({"role": "tool", "content": "ok"});
        let mut cursor = 0;

        attach_result_identity(
            &mut record,
            &tool_result(None),
            &summaries,
            &details,
            &mut cursor,
        );

        assert!(record.get("tool_call_id").is_none(), "{record}");
        assert_eq!(record["tool_call_name"], "bash");
        assert_eq!(record["tool_call_input"], json!({"command": "pwd"}));
    }

    #[test]
    fn id_matches_do_not_consume_the_positional_fallback() {
        let details = vec![
            ToolCallDetail {
                id: Some("call-1".to_string()),
                name: "bash".to_string(),
                input: json!({"command": "pwd"}),
            },
            ToolCallDetail {
                id: Some("call-2".to_string()),
                name: "read".to_string(),
                input: json!({"path": "README.md"}),
            },
        ];
        let summaries = vec!["bash: pwd".to_string(), "read(README.md)".to_string()];
        let mut cursor = 0;
        let mut first = json!({});
        let mut second = json!({});

        attach_result_identity(
            &mut first,
            &tool_result(Some("call-2")),
            &summaries,
            &details,
            &mut cursor,
        );
        assert_eq!(cursor, 0);
        attach_result_identity(
            &mut second,
            &tool_result(None),
            &summaries,
            &details,
            &mut cursor,
        );

        assert_eq!(first["tool_call_id"], "call-2");
        assert_eq!(second["tool_call_id"], "call-1");
        assert_eq!(cursor, 1);
    }
}
