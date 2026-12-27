//! `fast-check` over fixture opencode stores only — never a real user store:
//! dual-needle matching (raw + JSON-body-escaped), the legacy-gap arm
//! pruning, the window bound, the header/trailer contract, the CLI exit
//! codes, and flood control through the capped print path.

mod common;

use common::scratch::{child_cwd, scratch};
use common::text;
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::process::Command;

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// Create the table sets the scan probes for: the v2 pair (2.2 log) and/or
/// the legacy pair (pre-2.2 cover).
fn create_tables(conn: &Connection, v2: bool, legacy: bool) {
    if v2 {
        conn.execute_batch(
            "CREATE TABLE session_v2 (
                id text PRIMARY KEY, project_id text, parent_id text, slug text,
                directory text, title text,
                time_created integer NOT NULL, time_updated integer NOT NULL, model text);
             CREATE TABLE session_message (
                id text PRIMARY KEY, session_id text NOT NULL, type text NOT NULL,
                seq integer NOT NULL, time_created integer NOT NULL, data text NOT NULL);
             CREATE INDEX session_message_time_created_idx ON session_message (time_created);",
        )
        .unwrap();
    }
    if legacy {
        conn.execute_batch(
            "CREATE TABLE session (
                id text PRIMARY KEY, parent_id text, directory text, title text,
                time_created integer NOT NULL, time_updated integer NOT NULL);
             CREATE TABLE message (
                id text PRIMARY KEY, session_id text NOT NULL,
                time_created integer NOT NULL, time_updated integer NOT NULL,
                data text NOT NULL);
             CREATE TABLE part (
                id text PRIMARY KEY, message_id text NOT NULL, session_id text NOT NULL,
                time_created integer NOT NULL, time_updated integer NOT NULL,
                data text NOT NULL);",
        )
        .unwrap();
    }
}

fn insert_v2(conn: &Connection, id: &str, seq: i32, time: i64, text: &str) {
    let data = serde_json::json!({"text": text, "time": {"created": time}}).to_string();
    conn.execute(
        "INSERT INTO session_message (id, session_id, type, seq, time_created, data)
         VALUES (?1, 'ses_alpha', 'user', ?2, ?3, ?4)",
        rusqlite::params![id, seq, time, data],
    )
    .unwrap();
}

fn insert_legacy(conn: &Connection, msg_id: &str, time: i64, parts: &[(&str, &str)]) {
    conn.execute(
        "INSERT INTO message (id, session_id, time_created, time_updated, data)
         VALUES (?1, 'ses_legacy', ?2, ?2, '{\"role\":\"user\",\"time\":{\"created\":1}}')",
        rusqlite::params![msg_id, time],
    )
    .unwrap();
    for (part_id, text) in parts {
        let data = serde_json::json!({"type": "text", "text": text}).to_string();
        conn.execute(
            "INSERT INTO part (id, message_id, session_id, time_created, time_updated, data)
             VALUES (?1, ?2, 'ses_legacy', ?3, ?3, ?4)",
            rusqlite::params![part_id, msg_id, time, data],
        )
        .unwrap();
    }
}

/// A migrated store: the v2 tables AND the legacy tables, with a legacy
/// message-id gap of known size (five messages, six parts) plus one legacy
/// message whose id reached `session_message` — the anti-join must prune it.
fn build_migrated(dir: &Path) -> PathBuf {
    let db = dir.join("fixture.db");
    let conn = Connection::open(&db).unwrap();
    create_tables(&conn, true, true);
    let now = now_ms();
    insert_v2(&conn, "sm-hit-raw", 1, now, "rawneedle in the v2 row");
    insert_v2(&conn, "sm-hit-esc", 2, now, "the say \"hi\" moment");
    insert_v2(&conn, "sm-quiet", 3, now, "nothing to see");
    // The migrated copy: id present in session_message, matching part — arm 2
    // must never report it again.
    insert_legacy(
        &conn,
        "sm-hit-raw",
        now,
        &[("p-mig", "rawneedle must be pruned")],
    );
    // The gap: messages that never migrated, known size.
    insert_legacy(&conn, "gap1", now, &[("p-gap1", "rawneedle gap one")]);
    insert_legacy(
        &conn,
        "gap2",
        now,
        &[
            ("p-gap2a", "rawneedle gap two-a"),
            ("p-gap2b", "rawneedle gap two-b"),
        ],
    );
    insert_legacy(
        &conn,
        "gap-esc",
        now,
        &[("p-gap-esc", "quote say \"hi\" end")],
    );
    insert_legacy(&conn, "gap-old", 4000, &[("p-gap-old", "windowneedle old")]);
    insert_legacy(&conn, "gap-new", now, &[("p-gap-new", "windowneedle new")]);
    db
}

fn build_legacy_only(dir: &Path) -> PathBuf {
    let db = dir.join("fixture.db");
    let conn = Connection::open(&db).unwrap();
    create_tables(&conn, false, true);
    let now = now_ms();
    insert_legacy(&conn, "leg1", now, &[("p-leg1", "rawneedle legacy one")]);
    insert_legacy(&conn, "leg2", now, &[("p-leg2", "rawneedle legacy two")]);
    db
}

fn build_v2_only(dir: &Path) -> PathBuf {
    let db = dir.join("fixture.db");
    let conn = Connection::open(&db).unwrap();
    create_tables(&conn, true, false);
    let now = now_ms();
    insert_v2(&conn, "v2-a", 1, now, "rawneedle one");
    insert_v2(&conn, "v2-b", 2, now, "rawneedle two");
    db
}

/// One legacy message with 20 long matching parts — enough hits that the
/// rendered text overflows a tiny `max_bytes`.
fn build_flood(dir: &Path) -> PathBuf {
    let db = dir.join("fixture.db");
    let conn = Connection::open(&db).unwrap();
    create_tables(&conn, false, true);
    let now = now_ms();
    insert_legacy(&conn, "fmsg", now, &[]);
    for i in 0..20 {
        let text = format!("release finding {i} {}", "x".repeat(120));
        let data = serde_json::json!({"type": "text", "text": text}).to_string();
        conn.execute(
            "INSERT INTO part (id, message_id, session_id, time_created, time_updated, data)
             VALUES (?1, 'fmsg', 'ses_flood', ?2, ?2, ?3)",
            rusqlite::params![format!("fpart{i}"), now, data],
        )
        .unwrap();
    }
    db
}

fn trailer_hits(text: &str) -> usize {
    let line = text
        .lines()
        .find(|l| l.starts_with("# fast-check — hits: "))
        .expect("trailer line");
    line.split("hits: ")
        .nth(1)
        .and_then(|rest| rest.split(" |").next())
        .and_then(|n| n.parse().ok())
        .expect("trailer hit count")
}

/// Dual-needle matching and the arm pruning on a migrated store: arm 1 finds
/// the v2 row, arm 2 covers only the gap, and the migrated copy is never
/// reported twice. Header and trailer carry the contract fields and counts.
#[test]
fn dual_needle_matching_and_legacy_gap_pruning() {
    let dir = scratch("fast_check_migrated");
    let db = build_migrated(&dir);
    let report = total_recall::fast_check::run("rawneedle", 48, Some(&db)).unwrap();
    assert_eq!(report.hit_count, 4, "{}", report.text);
    let bullets = text::bullets(&report.text);
    assert_eq!(bullets.len(), 4, "{}", report.text);
    for b in &bullets {
        assert_eq!(
            b.strip_prefix("- ").unwrap().splitn(4, " | ").count(),
            4,
            "one line per hit: timestamp | session_id | message_id | excerpt: {b}"
        );
    }
    assert!(
        bullets[0].contains("| sm-hit-raw |"),
        "arm 1 serves first: {}",
        bullets[0]
    );
    assert_eq!(
        bullets
            .iter()
            .filter(|b| b.contains("| sm-hit-raw |"))
            .count(),
        1,
        "the migrated legacy copy is pruned by the anti-join: {bullets:?}"
    );
    assert_eq!(bullets.iter().filter(|b| b.contains("| gap1 |")).count(), 1);
    assert_eq!(bullets.iter().filter(|b| b.contains("| gap2 |")).count(), 2);
    let header = report.text.lines().next().unwrap();
    assert!(header.starts_with("# fast-check — literal: "), "{header}");
    assert!(header.contains("window: 48h"), "{header}");
    assert!(header.contains("cutoff: "), "{header}");
    assert!(header.contains("harness: opencode"), "{header}");
    assert_eq!(trailer_hits(&report.text), 4);
    assert_eq!(
        report.text.lines().count(),
        6,
        "1 header + 4 hits + 1 trailer: {}",
        report.text
    );
}

/// The dual needle's second half: a literal carrying a quote exists in the
/// stored JSON only as its JSON-body-escaped form, and exactly that shape is
/// found — in both arms.
#[test]
fn json_escaped_needle_matches_the_json_body() {
    let dir = scratch("fast_check_escaped");
    let db = build_migrated(&dir);
    let report = total_recall::fast_check::run("say \"hi\"", 48, Some(&db)).unwrap();
    assert_eq!(report.hit_count, 2, "{}", report.text);
    let bullets = text::bullets(&report.text);
    assert!(bullets.iter().any(|b| b.contains("| sm-hit-esc |")));
    assert!(bullets.iter().any(|b| b.contains("| gap-esc |")));
}

/// `--hours` bounds the record clock; 0 is unbounded.
#[test]
fn window_bounds_the_record_clock() {
    let dir = scratch("fast_check_window");
    let db = build_migrated(&dir);
    let day = total_recall::fast_check::run("windowneedle", 48, Some(&db)).unwrap();
    assert_eq!(day.hit_count, 1, "{}", day.text);
    assert!(
        text::bullets(&day.text)[0].contains("| gap-new |"),
        "{}",
        day.text
    );
    let all = total_recall::fast_check::run("windowneedle", 0, Some(&db)).unwrap();
    assert_eq!(all.hit_count, 2, "{}", all.text);
    let header = all.text.lines().next().unwrap();
    assert!(header.contains("window: unbounded | cutoff: -"), "{header}");
}

/// A legacy-only store: arm 1 is skipped and arm 2 runs without the
/// anti-join, so every legacy row is still a hit.
#[test]
fn legacy_only_store_runs_arm_two_without_the_anti_join() {
    let dir = scratch("fast_check_legacy");
    let db = build_legacy_only(&dir);
    let report = total_recall::fast_check::run("rawneedle", 0, Some(&db)).unwrap();
    assert_eq!(report.hit_count, 2, "{}", report.text);
    let bullets = text::bullets(&report.text);
    assert!(bullets.iter().any(|b| b.contains("| leg1 |")));
    assert!(bullets.iter().any(|b| b.contains("| leg2 |")));
}

/// A v2-only store (no legacy tables): arm 2 is skipped rather than failing
/// on tables the store never carried.
#[test]
fn v2_only_store_skips_the_legacy_cover() {
    let dir = scratch("fast_check_v2only");
    let db = build_v2_only(&dir);
    let report = total_recall::fast_check::run("rawneedle", 0, Some(&db)).unwrap();
    assert_eq!(report.hit_count, 2, "{}", report.text);
    let bullets = text::bullets(&report.text);
    assert!(bullets.iter().any(|b| b.contains("| v2-a |")));
    assert!(bullets.iter().any(|b| b.contains("| v2-b |")));
}

/// House CLI doctrine: no hits is exit 1, and the report still renders.
#[test]
fn cli_no_hits_exits_one() {
    let dir = scratch("fast_check_cli_nohits");
    let db = build_migrated(&dir);
    let cwd = child_cwd("fast_check_cli_nohits");
    let out = Command::new(env!("CARGO_BIN_EXE_total-recall"))
        .args([
            "--harness",
            "opencode",
            "--root",
            db.to_str().unwrap(),
            "fast-check",
            "--literal",
            "definitely-absent-xyzzy",
            "--hours",
            "0",
        ])
        .current_dir(&cwd)
        .env_remove("GROQ_API_KEY")
        .env_remove("MISTRAL_API_KEY")
        .output()
        .expect("binary ran");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("# fast-check — literal:"), "{stdout}");
    assert_eq!(trailer_hits(&stdout), 0);
    let _ = std::fs::remove_dir_all(&cwd);
}

/// Every harness fast-check supports routes to its own scan; a name outside
/// the set is a house-form error naming the valid values, before any store
/// is touched.
#[test]
fn cli_unknown_harness_is_an_error() {
    let cwd = child_cwd("fast_check_cli_unknown");
    let out = Command::new(env!("CARGO_BIN_EXE_total-recall"))
        .args(["--harness", "not-a-harness", "fast-check", "--literal", "x"])
        .current_dir(&cwd)
        .env_remove("GROQ_API_KEY")
        .env_remove("MISTRAL_API_KEY")
        .output()
        .expect("binary ran");
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("unknown harness 'not-a-harness'"),
        "{stderr}"
    );
    assert!(stderr.contains("Valid values"), "{stderr}");
    let _ = std::fs::remove_dir_all(&cwd);
}

/// Flood control through the capped print path: a tiny `max_bytes` cuts at a
/// line boundary, the standard marker fields follow, and `full_report`
/// resolves to the WHOLE text in the overflow `.txt`.
#[test]
fn cli_flood_control_tiny_max_bytes_cuts_and_publishes() {
    let tmp = scratch("fast_check_flood");
    let db = build_flood(&tmp);
    let cwd = child_cwd("fast_check_flood");
    let out = Command::new(env!("CARGO_BIN_EXE_total-recall"))
        .args([
            "--harness",
            "opencode",
            "--root",
            db.to_str().unwrap(),
            "--max-bytes",
            "300",
            "fast-check",
            "--literal",
            "release finding",
            "--hours",
            "0",
        ])
        .current_dir(&cwd)
        .env("TMPDIR", &*tmp)
        .env("TMP", &*tmp)
        .env("TEMP", &*tmp)
        .env_remove("GROQ_API_KEY")
        .env_remove("MISTRAL_API_KEY")
        .output()
        .expect("binary ran");
    assert!(
        out.status.success(),
        "exit 0 with hits, stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let (head, tool, returned, total, lines, path, next) =
        text::marker(&stdout).expect("the EOF marker follows the cut");
    assert_eq!(tool, "fast-check");
    assert!(
        head.is_empty() || head.ends_with('\n'),
        "cut at a line boundary"
    );
    assert_eq!(returned, head.len(), "{stdout}");
    assert!(Path::new(&path).is_file(), "full_report resolves: {path}");
    let full = std::fs::read_to_string(&path).expect("full report readable");
    assert_eq!(full.len(), total, "the WHOLE text is published");
    assert_eq!(full.lines().count(), lines);
    assert_eq!(lines, 22, "1 header + 20 hits + 1 trailer");
    assert!(full.starts_with("# fast-check — literal:"), "{full}");
    assert!(full.contains("hits: 20"), "{full}");
    assert_eq!(next, head.lines().count() + 1, "{stdout}");
    let _ = std::fs::remove_dir_all(&cwd);
}

/// Under the cap: clean full text, no marker, and no overflow file is ever
/// created.
#[test]
fn cli_flood_control_large_max_bytes_creates_no_file() {
    let tmp = scratch("fast_check_noflood");
    let db = build_flood(&tmp);
    let cwd = child_cwd("fast_check_noflood");
    let out = Command::new(env!("CARGO_BIN_EXE_total-recall"))
        .args([
            "--harness",
            "opencode",
            "--root",
            db.to_str().unwrap(),
            "--max-bytes",
            "1000000",
            "fast-check",
            "--literal",
            "release finding",
            "--hours",
            "0",
        ])
        .current_dir(&cwd)
        .env("TMPDIR", &*tmp)
        .env("TMP", &*tmp)
        .env("TEMP", &*tmp)
        .env_remove("GROQ_API_KEY")
        .env_remove("MISTRAL_API_KEY")
        .output()
        .expect("binary ran");
    assert!(
        out.status.success(),
        "exit 0 with hits, stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(text::marker(&stdout).is_none(), "under the cap: {stdout}");
    assert!(stdout.contains("hits: 20"), "{stdout}");
    let overflow_root = Path::new(&*tmp).join("total-recall");
    let overflowed = std::fs::read_dir(&overflow_root)
        .map(|entries| {
            entries
                .flatten()
                .any(|e| e.path().extension().is_some_and(|x| x == "txt"))
        })
        .unwrap_or(false);
    assert!(!overflowed, "under the cap: no overflow file is created");
    let _ = std::fs::remove_dir_all(&cwd);
}
