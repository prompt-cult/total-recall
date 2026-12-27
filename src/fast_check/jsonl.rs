//! `fast-check` over the JSONL file backends — vibe (legacy and unified),
//! codex and pi: the same time-bounded exact-literal scan as the store scan,
//! with the file stores' own enumeration, clock and identity conventions.
//!
//! One single-threaded straight line per store: the payload files inside the
//! window (`mtime_in_window`, the adapters' file-store window test, on the
//! payload clock — the newest chunk/journal mtime for a vibe unified store,
//! the file mtime elsewhere), one raw-byte `find_sub` pass per line with the
//! dual needle (the raw literal or its JSON-body-escaped form), one bullet
//! per matching line, and the finished string through the same capped print
//! path as every other report. Nothing is written to the store, and no line
//! is ever serde-parsed for MATCHING — a hit line is parsed only for its
//! `timestamp` field (the `first_last_timestamps` convention), falling back
//! to the payload clock.
//!
//! Session identity follows each adapter's filename conventions: the vibe
//! legacy directory name, the vibe unified `<uuid>` directory, the codex
//! `rollout-<ts>-<uuid>[_<segment-uuid>].jsonl` composite and the pi
//! `<ISOts>_<uuid>.jsonl` UUID. Duplicate vibe rollout directories —
//! `dedupe_vibe_sessions`'s alias groups — are byte-identical payloads and
//! are reported once, under the canonical id.
//!
//! The scan is content-agnostic over the raw bytes: a codex `reasoning`
//! record is encrypted at rest, and a literal that happens to occur inside
//! an encrypted blob surfaces as a hit. That is accepted — the pre-filter
//! over-reports rather than under-reports.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::rollout::opencode::{ms_to_iso8601, now_ms};
use crate::rollout::{
    CODEX_ROOT_ENV_VAR, MISTRAL_VIBE_ROOT_ENV_VAR, PI_ROOT_ENV_VAR, VIBE_ROOT_ENV_VAR, env_root,
    mtime_in_window, resolve_root,
};

use super::{
    FastCheckReport, find_sub, needle_pair, push_hit, render_header, render_trailer,
    validate_literal,
};

/// One payload file of a session.
struct Payload {
    path: PathBuf,
    /// The bare file name — the scope the line ordinals of multi-file
    /// sessions are keyed under.
    name: String,
}

/// One session's scan: the identity and canonical-rule inputs the vibe alias
/// dedupe reads, plus the rendered hits.
struct Scanned {
    id: String,
    /// The `meta.json` `start_time` — the dedupe canonical rule's clock.
    start_time: String,
    /// The window clock: the payload mtime (the newest payload file's mtime
    /// for a unified store).
    clock: Option<SystemTime>,
    /// `(payload bytes, payload bytes hash)` — the alias identity.
    identity: (u64, u64),
    body: String,
    hits: usize,
}

/// Run the file-backend scan and render the full TEXT: 1 header line
/// (literal, window, cutoff, harness), 1 line per hit, 1 trailer — the same
/// contract as the store scan. `hours = 0` is unbounded; otherwise the window
/// is the payload mtime.
pub fn run(
    harness: &str,
    literal: &str,
    hours: u64,
    root: Option<&Path>,
) -> Result<FastCheckReport, String> {
    validate_literal(literal)?;
    let started = Instant::now();
    let root = match harness {
        "vibe" | "codex" | "pi" => store_root(harness, root),
        other => {
            return Err(format!(
                "fast-check scans the opencode, vibe, codex and pi stores (harness '{other}' is outside that scope)"
            ));
        }
    };
    std::fs::read_dir(&root)
        .map_err(|e| format!("cannot read the {harness} store at {}: {e}", root.display()))?;
    let (raw, escaped) = needle_pair(literal);
    let mut scanned = match harness {
        "vibe" => {
            let mut scanned = scan_vibe_legacy(&root, hours, &raw, &escaped);
            scanned.extend(scan_vibe_unified(&root, hours, &raw, &escaped));
            // Byte-identical duplicate rollout directories are one rollout
            // (`dedupe_vibe_sessions`'s alias groups): report the canonical.
            dedupe_vibe(scanned)
        }
        "codex" => scan_codex(&root, hours, &raw, &escaped),
        _ => scan_pi(&root, hours, &raw, &escaped),
    };
    // Deterministic order — the scan's `ORDER BY time_created, id`.
    scanned.sort_by(|a, b| a.clock.cmp(&b.clock).then_with(|| a.id.cmp(&b.id)));
    let hit_count = scanned.iter().map(|s| s.hits).sum();
    let cutoff = now_ms() - (hours as i64).saturating_mul(3_600_000);
    let mut text = render_header(literal, hours, harness, cutoff);
    for session in &scanned {
        text.push_str(&session.body);
    }
    text.push_str(&render_trailer(hit_count, started));
    Ok(FastCheckReport { text, hit_count })
}

/// The store directory: the explicit `--root` or the environment override /
/// `$HOME` default of the named adapter (`VibeAdapter::new` and friends).
fn store_root(harness: &str, explicit: Option<&Path>) -> PathBuf {
    if let Some(root) = explicit {
        return root.to_path_buf();
    }
    match harness {
        "vibe" => env_root(VIBE_ROOT_ENV_VAR)
            .or_else(|| env_root(MISTRAL_VIBE_ROOT_ENV_VAR))
            .unwrap_or_else(|| resolve_root(VIBE_ROOT_ENV_VAR, &[".vibe", "logs", "session"])),
        "codex" => resolve_root(CODEX_ROOT_ENV_VAR, &[".codex", "sessions"]),
        _ => resolve_root(PI_ROOT_ENV_VAR, &[".pi", "agent", "sessions"]),
    }
}

/// The vibe legacy store: `session_YYYYMMDD_HHMMSS_<id>/messages.jsonl`, one
/// JSON object per line (the adapter's `session_dirs`).
fn scan_vibe_legacy(root: &Path, hours: u64, raw: &str, escaped: &str) -> Vec<Scanned> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return out;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let id = entry.file_name().to_string_lossy().into_owned();
        if !id.starts_with("session_") {
            continue;
        }
        let payload = dir.join("messages.jsonl");
        if !payload.is_file() {
            continue;
        }
        let clock = file_mtime(&payload);
        if !mtime_in_window(clock, hours) {
            continue;
        }
        let payloads = [Payload {
            path: payload,
            name: "messages.jsonl".to_string(),
        }];
        out.push(scan_file(
            &id,
            meta_start_time(&dir),
            clock,
            false,
            &payloads,
            raw,
            escaped,
        ));
    }
    out
}

/// The vibe 3.0.3 unified store: `unified/<uuid>/` directories with the
/// session's meta and payload files. The window clock is the newest payload
/// mtime (`unified_payload_mtime`).
fn scan_vibe_unified(root: &Path, hours: u64, raw: &str, escaped: &str) -> Vec<Scanned> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(root.join("unified")) else {
        return out;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let id = entry.file_name().to_string_lossy().into_owned();
        let clock = unified_payload_mtime(&dir);
        if !mtime_in_window(clock, hours) {
            continue;
        }
        let payloads = unified_payloads(&dir);
        if payloads.is_empty() {
            continue;
        }
        out.push(scan_file(
            &id,
            meta_start_time(&dir),
            clock,
            true,
            &payloads,
            raw,
            escaped,
        ));
    }
    out
}

/// A unified store's payload files in deterministic (name) order: the chunk
/// store when it exists — the journal is the recovery log and replays the
/// chunk tail, and the adapter reads the chunks instead of the journal, so
/// the scan does too and no record is reported twice — the journal segments
/// otherwise.
fn unified_payloads(dir: &Path) -> Vec<Payload> {
    for (sub, ext) in [("chunks", "json"), ("journal", "jsonl")] {
        let mut payloads = payload_dir(&dir.join(sub), ext);
        if !payloads.is_empty() {
            payloads.sort_by(|a, b| a.name.cmp(&b.name));
            return payloads;
        }
    }
    Vec::new()
}

/// The payload files of one unified-store subdirectory.
fn payload_dir(sub: &Path, ext: &str) -> Vec<Payload> {
    let Ok(entries) = std::fs::read_dir(sub) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| e.path().is_file())
        .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some(ext))
        .map(|e| {
            let path = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            Payload { path, name }
        })
        .collect()
}

/// The write stamp of a unified store: the newest modification among its
/// payload files — the chunk files of the chunk store, the journal segments
/// of a store that has only a journal (the `unified_payload_mtime` idiom).
fn unified_payload_mtime(dir: &Path) -> Option<SystemTime> {
    let mut latest: Option<SystemTime> = None;
    for sub in ["chunks", "journal"] {
        if let Ok(entries) = std::fs::read_dir(dir.join(sub)) {
            for entry in entries.flatten() {
                if let Ok(m) = entry.metadata().and_then(|m| m.modified()) {
                    latest = Some(latest.map_or(m, |l| l.max(m)));
                }
            }
        }
    }
    latest
}

/// The codex store: `YYYY/MM/DD/rollout-<ts>-<uuid>.jsonl` under a date tree,
/// walked recursively (the adapter's `session_files` walk).
fn scan_codex(root: &Path, hours: u64, raw: &str, escaped: &str) -> Vec<Scanned> {
    let mut files: Vec<(Payload, String)> = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned())
                && let Some(id) = codex_session_id(&name)
            {
                files.push((Payload { path, name }, id));
            }
        }
    }
    scan_session_files(files, hours, raw, escaped)
}

/// The pi store: `<project-slug>/<ISOts>_<uuid>.jsonl` — one level of project
/// directories (the adapter's `session_files` walk).
fn scan_pi(root: &Path, hours: u64, raw: &str, escaped: &str) -> Vec<Scanned> {
    let mut files: Vec<(Payload, String)> = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Ok(dir_entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for f in dir_entries.flatten() {
            let path = f.path();
            if !path.is_file() {
                continue;
            }
            if let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned())
                && let Some(id) = pi_session_id(&name)
            {
                files.push((Payload { path, name }, id));
            }
        }
    }
    scan_session_files(files, hours, raw, escaped)
}

/// One payload file per session (codex, pi): window on the file mtime and
/// scan.
fn scan_session_files(
    files: Vec<(Payload, String)>,
    hours: u64,
    raw: &str,
    escaped: &str,
) -> Vec<Scanned> {
    files
        .into_iter()
        .filter_map(|(payload, id)| {
            let clock = file_mtime(&payload.path);
            mtime_in_window(clock, hours).then(|| {
                let payloads = [payload];
                scan_file(&id, String::new(), clock, false, &payloads, raw, escaped)
            })
        })
        .collect()
}

/// Read and scan one session's payload files into a [`Scanned`]. The payload
/// bytes are hashed as they are read — the alias identity — and never held.
/// An unreadable payload is warned and skipped (the adapter convention for a
/// damaged payload), so the failure is diagnosable rather than silent.
fn scan_file(
    id: &str,
    start_time: String,
    clock: Option<SystemTime>,
    file_scoped: bool,
    payloads: &[Payload],
    raw: &str,
    escaped: &str,
) -> Scanned {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut identity_bytes = 0u64;
    let mut body = String::new();
    let mut hits = 0usize;
    for payload in payloads {
        let bytes = match std::fs::read(&payload.path) {
            Ok(b) => b,
            Err(e) => {
                tracing::warn!(
                    "fast-check {id}: cannot read {}: {e}",
                    payload.path.display()
                );
                continue;
            }
        };
        identity_bytes += bytes.len() as u64;
        if file_scoped {
            // A file set's identity covers the file names too.
            payload.name.hash(&mut hasher);
        }
        bytes.hash(&mut hasher);
        scan_lines(
            &mut body,
            &mut hits,
            id,
            &bytes,
            &payload.name,
            file_scoped,
            clock_ms(clock),
            raw,
            escaped,
        );
    }
    Scanned {
        id: id.to_string(),
        start_time,
        clock,
        identity: (identity_bytes, hasher.finish()),
        body,
        hits,
    }
}

/// The raw-line scan: one `find_sub` pass per line over the raw bytes with
/// the dual needle — the raw literal or its JSON-body-escaped form — and one
/// bullet per matching line. Ordinals are 1-based over every line of the file
/// (`str::lines` numbering, blanks counted); multi-file sessions key them
/// under the payload file name. The hit line is serde-parsed only for its
/// `timestamp` and falls back to the payload clock — matching never parses.
#[allow(clippy::too_many_arguments)]
fn scan_lines(
    body: &mut String,
    hits: &mut usize,
    session_id: &str,
    bytes: &[u8],
    file_name: &str,
    file_scoped: bool,
    clock_ms: i64,
    raw: &str,
    escaped: &str,
) {
    let raw_bytes = raw.as_bytes();
    let escaped_bytes = escaped.as_bytes();
    for (i, mut line) in bytes.split(|&b| b == b'\n').enumerate() {
        if let Some(stripped) = line.strip_suffix(b"\r") {
            line = stripped;
        }
        if find_sub(line, raw_bytes, 0).is_none() && find_sub(line, escaped_bytes, 0).is_none() {
            continue;
        }
        let text = String::from_utf8_lossy(line);
        let timestamp = line_timestamp(&text).unwrap_or_else(|| ms_to_iso8601(clock_ms));
        let message_id = if file_scoped {
            format!("{file_name}:line:{}", i + 1)
        } else {
            format!("line:{}", i + 1)
        };
        push_hit(
            body,
            hits,
            &timestamp,
            session_id,
            &message_id,
            &text,
            raw,
            escaped,
        );
    }
}

/// The hit line's own record clock: the top-level `timestamp` field (the
/// `first_last_timestamps` convention), when the line parses and carries one.
fn line_timestamp(line: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    value
        .get("timestamp")
        .and_then(|t| t.as_str())
        .map(String::from)
}

/// A payload clock as epoch milliseconds; `0` when the clock is unknown.
fn clock_ms(clock: Option<SystemTime>) -> i64 {
    clock
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The payload's modification time — the file-store window clock.
fn file_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// The session's `meta.json` `start_time` — the dedupe canonical rule's
/// clock. Empty when absent or unparseable.
fn meta_start_time(dir: &Path) -> String {
    std::fs::read(dir.join("meta.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|m| {
            m.get("start_time")
                .and_then(|t| t.as_str())
                .map(String::from)
        })
        .unwrap_or_default()
}

/// Group scanned vibe rollouts by payload identity and keep one canonical
/// entry per group — the alias rule of `dedupe_vibe_sessions`. Payloads that
/// share identity are byte-identical, so the canonical member's own hits are
/// the group's hits and the aliased copies are simply dropped. Canonical =
/// the member whose directory-name date prefix best agrees with its
/// `meta.json` `start_time` (smallest absolute digit difference), tie-break
/// lexicographically smallest id. Empty payloads never group.
fn dedupe_vibe(scanned: Vec<Scanned>) -> Vec<Scanned> {
    let mut groups: HashMap<(u64, u64), Vec<usize>> = HashMap::new();
    for (i, session) in scanned.iter().enumerate() {
        if session.identity.0 == 0 {
            continue; // empty stores stay unique
        }
        groups.entry(session.identity).or_default().push(i);
    }
    let mut keep = vec![true; scanned.len()];
    for members in groups.values() {
        if members.len() < 2 {
            continue;
        }
        let Some(&canonical) = members.iter().min_by(|&&a, &&b| {
            let sa = &scanned[a];
            let sb = &scanned[b];
            let da = dir_name_datetime(&sa.id);
            let db = dir_name_datetime(&sb.id);
            let ta = iso_datetime_digits(&sa.start_time);
            let tb = iso_datetime_digits(&sb.start_time);
            datetime_diff(&da, &ta)
                .cmp(&datetime_diff(&db, &tb))
                .then_with(|| sa.id.cmp(&sb.id))
        }) else {
            continue; // a group is never empty; and never a panic
        };
        for &i in members {
            if i != canonical {
                keep[i] = false;
            }
        }
    }
    scanned
        .into_iter()
        .zip(keep)
        .filter(|(_, keep)| *keep)
        .map(|(session, _)| session)
        .collect()
}

/// Parse the `session_YYYYMMDD_HHMMSS_<id>` directory-name prefix into a
/// compact `YYYYMMDDHHMMSS` digit string for comparison against meta times.
/// Empty when the name does not match the expected shape (the vibe
/// `dir_name_datetime` convention).
fn dir_name_datetime(name: &str) -> String {
    let rest = match name.strip_prefix("session_") {
        Some(r) => r,
        None => return String::new(),
    };
    let mut parts = rest.splitn(3, '_');
    let date = parts.next().unwrap_or("");
    let time = parts.next().unwrap_or("");
    if date.len() == 8
        && time.len() == 6
        && date.bytes().all(|b| b.is_ascii_digit())
        && time.bytes().all(|b| b.is_ascii_digit())
    {
        format!("{date}{time}")
    } else {
        String::new()
    }
}

/// Compact an ISO8601 meta timestamp to `YYYYMMDDHHMMSS` digits (dropping
/// separators, fractional seconds, and the zone) for comparison with the
/// directory-name prefix. Empty when unparseable (the vibe
/// `iso_datetime_digits` convention).
fn iso_datetime_digits(iso: &str) -> String {
    iso.chars()
        .filter(|c| c.is_ascii_digit())
        .take(14)
        .collect()
}

/// Absolute difference between two `YYYYMMDDHHMMSS` digit strings, as an
/// integer ordering key. Missing/unparseable sides sort as "worst"
/// (u64::MAX) so entries whose dir-name agrees with meta start_time win (the
/// vibe `datetime_diff` convention).
fn datetime_diff(dir: &str, iso: &str) -> u64 {
    if dir.len() != 14 || iso.len() != 14 {
        return u64::MAX;
    }
    let (Ok(a), Ok(b)) = (dir.parse::<u64>(), iso.parse::<u64>()) else {
        return u64::MAX;
    };
    a.abs_diff(b)
}

/// The UUID in a codex rollout filename: `rollout-<ts>-<uuid>.jsonl`, or for
/// a resumed conversation `rollout-<ts>-<conv-uuid>_<segment-uuid>.jsonl` —
/// the composite `<conv-uuid>_<segment-uuid>` id keeps both segments of one
/// conversation addressable (the codex `uuid_from_filename` convention).
fn codex_session_id(name: &str) -> Option<String> {
    let stem = name.strip_prefix("rollout-")?.strip_suffix(".jsonl")?;
    let (conv_part, seg_part) = match stem.split_once('_') {
        Some((c, s)) => (c, Some(s)),
        None => (stem, None),
    };
    let conv_uuid = trailing_uuid(conv_part)?;
    match seg_part {
        Some(s) => Some(format!("{conv_uuid}_{}", trailing_uuid(s)?)),
        None => Some(conv_uuid),
    }
}

/// The UUID in a pi session filename: `<ISOts>_<uuid>.jsonl` (the pi
/// `uuid_from_filename` convention).
fn pi_session_id(name: &str) -> Option<String> {
    let stem = name.strip_suffix(".jsonl")?;
    let uuid = stem.rsplit('_').next()?;
    parse_uuid(uuid)
}

/// The trailing dash-separated tail of `stem` when it forms a UUID
/// (8-4-4-4-12 hex); `None` otherwise.
fn trailing_uuid(stem: &str) -> Option<String> {
    let tokens: Vec<&str> = stem.split('-').collect();
    if tokens.len() < 5 {
        return None;
    }
    parse_uuid(tokens[tokens.len() - 5..].join("-").as_str())
}

/// A `8-4-4-4-12` hex UUID as its canonical string; `None` otherwise.
fn parse_uuid(candidate: &str) -> Option<String> {
    let tokens: Vec<&str> = candidate.split('-').collect();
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

#[cfg(test)]
mod tests {
    use super::*;

    fn scan_one(bytes: &[u8], raw: &str, escaped: &str) -> (String, usize) {
        let mut body = String::new();
        let mut hits = 0;
        scan_lines(
            &mut body,
            &mut hits,
            "ses",
            bytes,
            "messages.jsonl",
            false,
            0,
            raw,
            escaped,
        );
        (body, hits)
    }

    /// One bullet per matching line, keyed by its 1-based file ordinal —
    /// blanks counted, so the key matches `str::lines` numbering.
    #[test]
    fn line_ordinals_count_every_line_of_the_file() {
        let (body, hits) = scan_one(
            b"first\n\nthird NEEDLE\nfourth NEEDLE\n",
            "NEEDLE",
            "NEEDLE",
        );
        assert_eq!(hits, 2, "{body}");
        assert!(body.contains("| line:3 |"), "{body}");
        assert!(body.contains("| line:4 |"), "{body}");
    }

    /// The dual needle's second half over raw line bytes: a literal carrying
    /// a quote exists in the JSON line only as its JSON-body-escaped form.
    #[test]
    fn the_escaped_needle_matches_the_json_line() {
        let (raw, escaped) = needle_pair("say \"hi\"");
        assert_ne!(raw, escaped);
        let (body, hits) = scan_one(br#"{"text":"the say \"hi\" moment"}"#, &raw, &escaped);
        assert_eq!(hits, 1, "{body}");
        assert!(body.contains(r#"say \"hi\""#), "{body}");
    }

    /// A unified-store hit's key names the payload file its line sits in.
    #[test]
    fn unified_keys_carry_the_payload_file_name() {
        let mut body = String::new();
        let mut hits = 0;
        scan_lines(
            &mut body,
            &mut hits,
            "ses",
            b"quiet\nchunk NEEDLE\n",
            "chunkabc.json",
            true,
            0,
            "NEEDLE",
            "NEEDLE",
        );
        assert_eq!(hits, 1, "{body}");
        assert!(body.contains("| chunkabc.json:line:2 |"), "{body}");
    }

    /// The hit line's own `timestamp` field is the record clock; a line
    /// without one falls back to the payload clock.
    #[test]
    fn a_hit_line_carries_its_record_timestamp_or_the_payload_clock() {
        assert_eq!(
            line_timestamp(r#"{"timestamp":"2026-12-27T10:00:00Z","text":"x"}"#).as_deref(),
            Some("2026-12-27T10:00:00Z")
        );
        assert_eq!(line_timestamp(r#"{"text":"x"}"#), None);
        assert_eq!(line_timestamp("not json"), None);
    }

    fn scanned(id: &str, start_time: &str, identity: (u64, u64)) -> Scanned {
        Scanned {
            id: id.to_string(),
            start_time: start_time.to_string(),
            clock: None,
            identity,
            body: format!("body of {id}\n"),
            hits: 1,
        }
    }

    /// Byte-identical duplicate rollout directories are one rollout: the
    /// canonical member (dir-name date prefix closest to its meta
    /// `start_time`) is the one reported, the aliased copy is dropped.
    #[test]
    fn byte_identical_rollouts_report_once_under_the_canonical_id() {
        let identity = (321, 42);
        let out = dedupe_vibe(vec![
            scanned(
                "session_20260101_010101_aaa",
                "2026-01-01T02:02:02Z",
                identity,
            ),
            scanned(
                "session_20260101_020202_bbb",
                "2026-01-01T02:02:02Z",
                identity,
            ),
            scanned(
                "session_20260101_030303_ccc",
                "2026-01-01T03:03:03Z",
                (999, 7),
            ),
        ]);
        let ids: Vec<&str> = out.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["session_20260101_020202_bbb", "session_20260101_030303_ccc"],
            "bbb's dir-name prefix agrees with the shared meta start_time exactly"
        );
    }

    /// An empty payload is never grouped with another (the `hash 0` rule).
    #[test]
    fn empty_payloads_never_group() {
        let out = dedupe_vibe(vec![
            scanned("session_20260101_010101_aaa", "", (0, 1)),
            scanned("session_20260101_020202_bbb", "", (0, 1)),
        ]);
        assert_eq!(out.len(), 2);
    }
}
