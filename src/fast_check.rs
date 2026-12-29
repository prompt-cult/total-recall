//! `fast-check`: a time-bounded exact-literal scan over a harness's session
//! store — the fast pre-filter that finds hits without indexing and without
//! extraction, so extraction and reports run only on what it names.
//!
//! This module is the opencode SQLite half (the arms below); [`jsonl`] carries
//! the same scan over the file backends — vibe, codex and pi.
//!
//! One single-threaded straight line: the cutoff window on the record clock,
//! lazy `rusqlite` row iteration with the dual-needle (raw literal or its
//! JSON-body-escaped form) `instr()` match, one text line per hit in the
//! `search` hit-bullet shape, and the finished string handed to the house
//! capped print path — the only output/overflow path. The scan is read-only:
//! nothing is written to the store.
//!
//! Both store layouts are covered. Arm 1 scans `session_message` (the 2.2
//! log) over the window. Arm 2 covers what the v2 migration left behind: the
//! legacy `message`/`part` rows whose ids never reached `session_message`,
//! pruned by that anti-join so migrated rows are never reported twice. On a
//! legacy-only store arm 1 is skipped and arm 2 runs without the anti-join;
//! on a store without the legacy tables arm 2 is skipped.

pub mod jsonl;

use std::path::{Path, PathBuf};
use std::time::Instant;

use rusqlite::Connection;

use crate::redact::redact_secrets;
use crate::rollout::opencode::{ms_to_iso8601, now_ms};
use crate::rollout::{OPENCODE_ROOT_ENV_VAR, resolve_root};

/// Context bytes shown before and after the needle occurrence.
const WINDOW_RADIUS: usize = 160;

/// The excerpt's byte bound after redaction — 2 × [`WINDOW_RADIUS`].
const EXCERPT_MAX_BYTES: usize = 320;

/// The rendered scan and its hit count (the CLI's exit code reads it).
pub struct FastCheckReport {
    /// The finished TEXT: one header line, one bullet per hit, one trailer.
    pub text: String,
    /// How many rows matched; `0` is the CLI's exit 1.
    pub hit_count: usize,
}

/// Run the scan and render the full TEXT: 1 header line (literal, window,
/// cutoff, harness), 1 line per hit, 1 trailer line (hit count, elapsed).
/// `hours = 0` is unbounded (the `scoped_listing_sqlite` idiom); otherwise the
/// record clock is bounded by `now - hours`.
pub fn run(literal: &str, hours: u64, root: Option<&Path>) -> Result<FastCheckReport, String> {
    validate_literal(literal)?;
    let started = Instant::now();
    let path = db_path(root);
    let conn = connect(&path)?;
    let (raw, escaped) = needle_pair(literal);
    let cutoff = now_ms() - (hours as i64).saturating_mul(3_600_000);

    // The layout probe decides the arms: the v2 pair is the 2.2 log and the
    // migrated superset; the legacy pair is the pre-2.2 cover. Arms run in
    // order and stream their rows; nothing is collected.
    let v2 = has_tables(&conn, &["session_v2", "session_message"]);
    let legacy = has_tables(&conn, &["message", "part"]);
    let mut body = String::new();
    let mut hit_count = 0usize;
    if v2 {
        let (arm, hits) = arm_session_message(&conn, hours, cutoff, &raw, &escaped)?;
        body.push_str(&arm);
        hit_count += hits;
    }
    if legacy {
        let (arm, hits) = arm_legacy(&conn, v2, hours, cutoff, &raw, &escaped)?;
        body.push_str(&arm);
        hit_count += hits;
    }

    let mut text = render_header(literal, hours, "opencode", cutoff);
    text.push_str(&body);
    text.push_str(&render_trailer(hit_count, started));
    Ok(FastCheckReport { text, hit_count })
}

/// The shared CLI + MCP dispatch: run the harness-appropriate scan for a
/// literal over a store — the opencode columnar scan or the per-harness jsonl
/// scan. One code path, so the CLI `fast-check` command and the MCP
/// `fast_check` tool cannot drift apart.
pub fn run_harness(
    harness: &str,
    literal: &str,
    hours: u64,
    root: Option<&Path>,
) -> Result<FastCheckReport, String> {
    let canonical = crate::harness::canonical_harness(harness);
    match canonical.as_str() {
        "opencode" => run(literal, hours, root),
        "vibe" | "codex" | "pi" => jsonl::run(&canonical, literal, hours, root),
        other => Err(format!(
            "unknown harness '{other}'. Valid values: {}",
            crate::harness::valid_harnesses()
        )),
    }
}

/// The report header: the literal (debug-quoted), the window, the cutoff and
/// the harness the scan ran against.
fn render_header(literal: &str, hours: u64, harness: &str, cutoff: i64) -> String {
    let window = if hours == 0 {
        "unbounded".to_string()
    } else {
        format!("{hours}h")
    };
    let cutoff_text = if hours == 0 {
        "-".to_string()
    } else {
        ms_to_iso8601(cutoff)
    };
    format!(
        "# fast-check — literal: {literal:?} | window: {window} | cutoff: {cutoff_text} | harness: {harness}\n"
    )
}

/// The report trailer: the hit count and the elapsed seconds.
fn render_trailer(hit_count: usize, started: Instant) -> String {
    format!(
        "# fast-check — hits: {hit_count} | elapsed_s: {:.3}\n",
        started.elapsed().as_secs_f64()
    )
}

/// The flood-control overflow scope for a scan: the window shape. Never the
/// query text — the scope is rendered into the overflow FILENAME by
/// `report_cap::overflow_file_at`, and a search term can be as sensitive as
/// session content.
pub fn overflow_scope(hours: u64) -> String {
    if hours == 0 {
        "all".to_string()
    } else {
        format!("{hours}h")
    }
}

/// The literal's front-door guard: an empty literal would match every record
/// (`instr(data, '')` is always > 0), so it is refused before any store is
/// touched. A whitespace literal is a legitimate, if broad, exact literal and
/// stays allowed.
fn validate_literal(literal: &str) -> Result<(), String> {
    if literal.is_empty() {
        return Err(
            "--literal must not be empty (an empty literal matches every record)".to_string(),
        );
    }
    Ok(())
}

/// The store file: the explicit `--root` (file or directory) or the
/// environment override / `$HOME` default of the opencode adapter.
fn db_path(root: Option<&Path>) -> PathBuf {
    let path = match root {
        Some(r) => r.to_path_buf(),
        None => resolve_root(
            OPENCODE_ROOT_ENV_VAR,
            &[".local/share/opencode", "opencode.db"],
        ),
    };
    if path.is_dir() {
        path.join("opencode.db")
    } else {
        path
    }
}

/// Open the store read-only: `fast-check` never writes.
fn connect(path: &Path) -> Result<Connection, String> {
    Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("cannot open opencode database at {}: {e}", path.display()))
}

/// Does the store carry every named table?
fn has_tables(conn: &Connection, names: &[&str]) -> bool {
    names.iter().all(|name| {
        conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [name],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0)
            > 0
    })
}

/// The dual needle: the literal as typed and its JSON-body-escaped form — the
/// shape it takes inside the stored `data` JSON when it carries a quote, a
/// backslash or a control escape. The surrounding quotes `serde_json`
/// adds are stripped: the needle is the body.
fn needle_pair(literal: &str) -> (String, String) {
    let escaped = serde_json::to_string(literal)
        .map(|quoted| quoted[1..quoted.len() - 1].to_string())
        .unwrap_or_else(|_| literal.to_string());
    (literal.to_string(), escaped)
}

/// Byte offset of `needle` in `haystack` at or after `from` — the same
/// byte-window scan the redaction pass uses.
fn find_sub(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || from >= haystack.len() {
        return None;
    }
    haystack[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

/// One hit's excerpt: a ±[`WINDOW_RADIUS`]-byte window of the raw `data` JSON
/// around the first raw-else-escaped needle occurrence, trimmed to char
/// boundaries, newlines flattened to spaces so the hit stays one line,
/// `redact_secrets` (mandatory — an excerpt is output), then the clip bound.
fn excerpt(data: &str, raw: &str, escaped: &str) -> String {
    let bytes = data.as_bytes();
    let at = find_sub(bytes, raw.as_bytes(), 0)
        .or_else(|| find_sub(bytes, escaped.as_bytes(), 0))
        .unwrap_or(0);
    let mut start = at.saturating_sub(WINDOW_RADIUS);
    let mut end = (at + WINDOW_RADIUS).min(bytes.len());
    while start < end && !data.is_char_boundary(start) {
        start += 1;
    }
    while end > start && !data.is_char_boundary(end) {
        end -= 1;
    }
    let window = data[start..end].replace(['\n', '\r'], " ");
    clip_excerpt(&redact_secrets(&window), EXCERPT_MAX_BYTES)
}

/// The `output::clip_line` idiom, inlined: cut at `max_bytes` on a char
/// boundary and state what was dropped. The hit line already names the
/// session and message, so no record pointer is appended.
fn clip_excerpt(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let dropped = text.len() - end;
    format!("{}… [clipped {dropped} bytes]", &text[..end])
}

/// One hit line in the `search` hit-bullet shape:
/// `- timestamp | session_id | message_id | excerpt`. The timestamp is the
/// record clock rendered by the caller — the store's `time_created`, or the
/// file backends' record timestamp / payload clock.
#[allow(clippy::too_many_arguments)]
fn push_hit(
    body: &mut String,
    hit_count: &mut usize,
    timestamp: &str,
    session_id: &str,
    message_id: &str,
    data: &str,
    raw: &str,
    escaped: &str,
) {
    body.push_str(&format!(
        "- {} | {} | {} | {}\n",
        timestamp,
        session_id,
        message_id,
        excerpt(data, raw, escaped),
    ));
    *hit_count += 1;
}

fn row_err(e: rusqlite::Error) -> String {
    format!("cannot read opencode rows: {e}")
}

/// Arm 1: the `session_message` rows of the window (the 2.2 log), matched by
/// the dual needle in SQL — `session_message_time_created_idx` serves the
/// `time_created` window — and streamed row by row through `rows.next()`.
fn arm_session_message(
    conn: &Connection,
    hours: u64,
    cutoff: i64,
    raw: &str,
    escaped: &str,
) -> Result<(String, usize), String> {
    let sql = "SELECT session_id, id, time_created, data
                 FROM session_message
                WHERE (?1 = 0 OR time_created >= ?2)
                  AND (instr(data, ?3) > 0 OR instr(data, ?4) > 0)
                ORDER BY time_created ASC, id ASC";
    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| format!("cannot prepare the session_message scan: {e}"))?;
    let mut rows = stmt
        .query(rusqlite::params![hours as i64, cutoff, raw, escaped])
        .map_err(|e| format!("cannot scan session_message: {e}"))?;
    let mut body = String::new();
    let mut hit_count = 0usize;
    while let Some(row) = rows.next().map_err(row_err)? {
        let time_created: i64 = row.get(2).map_err(row_err)?;
        push_hit(
            &mut body,
            &mut hit_count,
            &ms_to_iso8601(time_created),
            &row.get::<_, String>(0).map_err(row_err)?,
            &row.get::<_, String>(1).map_err(row_err)?,
            &row.get::<_, String>(3).map_err(row_err)?,
            raw,
            escaped,
        );
    }
    Ok((body, hit_count))
}

/// Arm 2: the legacy `message JOIN part` cover — the rows the v2 migration
/// left behind, one line per matching part (legacy content lives in
/// `part.data`; the line names the owning message and its record time). On a
/// migrated store the anti-join prunes every message id that reached
/// `session_message`; on a legacy-only store there is nothing to prune and
/// the arm runs without it.
fn arm_legacy(
    conn: &Connection,
    migrated: bool,
    hours: u64,
    cutoff: i64,
    raw: &str,
    escaped: &str,
) -> Result<(String, usize), String> {
    let anti_join = if migrated {
        "AND m.id NOT IN (SELECT id FROM session_message)"
    } else {
        ""
    };
    let sql = format!(
        "SELECT m.session_id, m.id, m.time_created, p.data
           FROM message m
           JOIN part p ON m.id = p.message_id
          WHERE 1 = 1
            {anti_join}
            AND (?1 = 0 OR m.time_created >= ?2)
            AND (instr(p.data, ?3) > 0 OR instr(p.data, ?4) > 0)
          ORDER BY m.time_created ASC, m.id ASC, p.time_created ASC, p.id ASC"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("cannot prepare the legacy cover scan: {e}"))?;
    let mut rows = stmt
        .query(rusqlite::params![hours as i64, cutoff, raw, escaped])
        .map_err(|e| format!("cannot scan the legacy cover: {e}"))?;
    let mut body = String::new();
    let mut hit_count = 0usize;
    while let Some(row) = rows.next().map_err(row_err)? {
        let time_created: i64 = row.get(2).map_err(row_err)?;
        push_hit(
            &mut body,
            &mut hit_count,
            &ms_to_iso8601(time_created),
            &row.get::<_, String>(0).map_err(row_err)?,
            &row.get::<_, String>(1).map_err(row_err)?,
            &row.get::<_, String>(3).map_err(row_err)?,
            raw,
            escaped,
        );
    }
    Ok((body, hit_count))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window is ±160 bytes around the occurrence and stays one line.
    #[test]
    fn excerpt_window_is_centered_on_the_occurrence() {
        let data = format!("{}NEEDLE{}", "a".repeat(400), "b".repeat(400));
        let e = excerpt(&data, "NEEDLE", "NEEDLE");
        assert!(e.contains("NEEDLE"), "{e}");
        assert_eq!(e.len(), EXCERPT_MAX_BYTES, "the 320-byte window, unclipped");
        assert!(e.starts_with(&"a".repeat(160)), "{e}");
        assert!(e.ends_with(&"b".repeat(154)), "{e}");
    }

    /// A needle whose raw form is absent from the JSON body matches its
    /// JSON-body-escaped form — the dual needle's second half.
    #[test]
    fn excerpt_falls_back_to_the_escaped_occurrence() {
        let data = serde_json::json!({"text": "the say \"hi\" moment"}).to_string();
        let (raw, escaped) = needle_pair("say \"hi\"");
        assert_ne!(raw, escaped);
        assert!(find_sub(data.as_bytes(), raw.as_bytes(), 0).is_none());
        let e = excerpt(&data, &raw, &escaped);
        assert!(e.contains(r#"say \"hi\""#), "{e}");
    }

    /// Window edges trim to char boundaries: multibyte text can never panic
    /// the slice and the excerpt stays valid UTF-8.
    #[test]
    fn excerpt_trims_to_char_boundaries() {
        let data = format!("{}NEEDLE{}", "€".repeat(100), "€".repeat(100));
        let e = excerpt(&data, "NEEDLE", "NEEDLE");
        assert!(e.contains("NEEDLE"), "{e}");
        assert!(e.starts_with('€'), "{e}");
        assert_eq!(e.len(), 318, "both edges trimmed to a char boundary");
    }

    /// Newlines are flattened to spaces so a hit never breaks its one-line
    /// contract.
    #[test]
    fn excerpt_flattens_newlines() {
        let e = excerpt("l1\nl2\rNEEDLE", "NEEDLE", "NEEDLE");
        assert_eq!(e, "l1 l2 NEEDLE");
    }

    /// Redaction is mandatory: a credential in the window never survives.
    #[test]
    fn excerpt_redacts_secrets() {
        let e = excerpt("sk-abcdefghijkl NEEDLE end", "NEEDLE", "NEEDLE");
        assert!(e.contains("[REDACTED:vendor-key]"), "{e}");
        assert!(!e.contains("sk-abcdef"), "{e}");
        assert!(e.contains("NEEDLE"), "{e}");
    }

    /// Redaction growth past the window is caught by the 320-byte clip, which
    /// states what was dropped. The padding keeps both keys at token
    /// boundaries (a prefix glued to a word is not a credential), and each
    /// 15-byte key grows to the 21-byte marker.
    #[test]
    fn excerpt_clips_after_redaction_growth() {
        let data = format!(
            "{}{}NEEDLE{}",
            ".".repeat(150),
            "sk-abcdefghijkl sk-abcdefghijkl ",
            "q".repeat(200),
        );
        let e = excerpt(&data, "NEEDLE", "NEEDLE");
        assert!(e.contains("… [clipped 12 bytes]"), "{e}");
        let shown = e.split('…').next().unwrap();
        assert_eq!(shown.len(), EXCERPT_MAX_BYTES, "{e}");
    }

    /// The needle pair: the raw literal and its JSON-body-escaped form with
    /// the surrounding quotes stripped.
    #[test]
    fn needle_pair_strips_the_json_quotes() {
        let (raw, escaped) = needle_pair("say \"hi\"");
        assert_eq!(raw, "say \"hi\"");
        assert_eq!(escaped, r#"say \"hi\""#);
        let (raw, escaped) = needle_pair("plain");
        assert_eq!(raw, escaped);
    }

    /// The flood-control overflow scope is the window shape, never the query
    /// text: the scope is rendered into the overflow FILENAME, and a search
    /// term can be as sensitive as session content.
    #[test]
    fn overflow_scope_never_carries_the_query_text() {
        let literal = "sk-sensitive-needle";
        assert_eq!(overflow_scope(0), "all");
        assert_eq!(overflow_scope(48), "48h");
        for hours in [0, 1, 48] {
            let scope = overflow_scope(hours);
            assert!(!scope.contains(literal), "{scope}");
            let path = crate::report_cap::overflow_file_at(
                std::path::Path::new("."),
                "fast-check",
                &scope,
                "txt",
            );
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            assert!(name.starts_with(&format!("fast-check_{scope}_")), "{name}");
            assert!(!name.contains(literal), "{name}");
        }
    }

    /// The empty literal is refused at the front door — before any store is
    /// read (the nonexistent root proves the guard fires first) — because
    /// `instr(data, '')` matches every record.
    #[test]
    fn empty_literal_is_refused_before_any_store_is_read() {
        let missing = std::path::Path::new("/nonexistent-fixture-root-for-fast-check");
        let err = run("", 48, Some(missing))
            .err()
            .expect("empty literal refused");
        assert!(err.contains("--literal must not be empty"), "{err}");
        let err = jsonl::run("vibe", "", 0, Some(missing))
            .err()
            .expect("empty literal refused");
        assert!(err.contains("--literal must not be empty"), "{err}");
    }
}
