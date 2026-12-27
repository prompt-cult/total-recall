//! `fast-check` over fixture file stores only — never a real user store:
//! the vibe legacy and unified layouts (with the alias dedupe), the codex
//! date tree and resumed segments, the pi project-slug store, the payload
//! mtime window, the hit-bullet contract and the CLI routing.

mod common;

use common::scratch::{child_cwd, scratch};
use common::text;
use std::path::Path;
use std::process::Command;

/// Write one fixture file, creating its parent directories.
fn write_file(path: &Path, contents: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

/// Age a fixture payload's mtime — the file-store window clock.
fn age(path: &Path, hours: u64) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(hours * 3600))
        .unwrap();
}

fn line(value: serde_json::Value) -> String {
    format!("{}\n", value)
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

fn ts(bullet: &str) -> &str {
    bullet
        .strip_prefix("- ")
        .unwrap()
        .split(" | ")
        .next()
        .unwrap()
}

fn session_of(bullet: &str) -> &str {
    bullet.split(" | ").nth(1).unwrap()
}

fn message_of(bullet: &str) -> &str {
    bullet.split(" | ").nth(2).unwrap()
}

/// One vibe legacy session whose raw lines carry the raw needle, the
/// JSON-escaped needle, a quiet line and a credential beside a hit.
fn build_vibe_legacy(root: &Path) {
    let dir = root.join("session_20260101_010101_aaa");
    let mut payload = String::new();
    payload.push_str(&line(serde_json::json!({
        "role": "user", "content": "rawneedle one", "timestamp": "2026-12-27T10:00:00Z"
    })));
    payload.push_str(&line(serde_json::json!({
        "role": "assistant", "content": "the say \"hi\" moment"
    })));
    payload.push_str(&line(serde_json::json!({
        "role": "assistant", "content": "nothing to see"
    })));
    payload.push_str(&line(serde_json::json!({
        "role": "user", "content": "standalone key sk-abcdefghijkl and rawneedle here"
    })));
    write_file(&dir.join("messages.jsonl"), &payload);
    write_file(
        &dir.join("meta.json"),
        &serde_json::json!({"title": "t", "start_time": "2026-01-01T01:01:01Z"}).to_string(),
    );
}

/// Dual-needle matching over raw line bytes, the hit-bullet contract, the
/// record-timestamp probe and mandatory redaction — on the vibe legacy
/// layout.
#[test]
fn vibe_legacy_scans_raw_lines_with_the_dual_needle() {
    let root = scratch("fc_jsonl_vibe_legacy");
    build_vibe_legacy(&root);

    let report = total_recall::fast_check::jsonl::run("vibe", "rawneedle", 0, Some(&root)).unwrap();
    assert_eq!(report.hit_count, 2, "{}", report.text);
    let bullets = text::bullets(&report.text);
    assert_eq!(bullets.len(), 2, "{}", report.text);
    for b in &bullets {
        assert_eq!(
            b.strip_prefix("- ").unwrap().splitn(4, " | ").count(),
            4,
            "one line per hit: timestamp | session_id | message_id | excerpt: {b}"
        );
    }
    assert_eq!(message_of(&bullets[0]), "line:1");
    assert_eq!(message_of(&bullets[1]), "line:4");
    assert!(
        bullets[0].contains("session_20260101_010101_aaa"),
        "{bullets:?}"
    );
    // The hit line's own `timestamp` is the record clock …
    assert!(
        bullets[0].contains("2026-12-27T10:00:00Z"),
        "{}",
        bullets[0]
    );
    // … and a hit line without one carries the payload clock instead.
    assert!(
        !bullets[1].contains("2026-12-27T10:00:00Z"),
        "{}",
        bullets[1]
    );
    assert!(ts(&bullets[1]).starts_with("20"), "{}", bullets[1]);
    // Excerpts are output, so the credential never survives.
    assert!(
        bullets[1].contains("[REDACTED:vendor-key]"),
        "{}",
        bullets[1]
    );
    assert!(!bullets[1].contains("sk-abcdef"), "{}", bullets[1]);
    assert!(bullets[1].contains("rawneedle"), "{}", bullets[1]);
    let header = report.text.lines().next().unwrap();
    assert!(header.contains("literal: \"rawneedle\""), "{header}");
    assert!(header.contains("window: unbounded | cutoff: -"), "{header}");
    assert!(header.contains("harness: vibe"), "{header}");
    assert_eq!(trailer_hits(&report.text), 2);

    // The escaped half of the dual needle: the literal's raw form never
    // occurs in the JSON line, its JSON-body-escaped form does.
    let escaped =
        total_recall::fast_check::jsonl::run("vibe", "say \"hi\"", 0, Some(&root)).unwrap();
    assert_eq!(escaped.hit_count, 1, "{}", escaped.text);
    let bullets = text::bullets(&escaped.text);
    assert_eq!(message_of(&bullets[0]), "line:2");
    assert!(bullets[0].contains(r#"say \"hi\""#), "{}", bullets[0]);
}

/// Duplicate rollout directories are byte-identical payloads — one rollout,
/// reported once under the canonical id (the `dedupe_vibe_sessions` alias
/// rule).
#[test]
fn vibe_alias_rollouts_report_once_under_the_canonical_id() {
    let root = scratch("fc_jsonl_vibe_alias");
    let shared = line(serde_json::json!({"role": "user", "content": "rawneedle shared"}));
    for (dir, start_time) in [
        ("session_20260101_010101_aaa", "2026-01-01T02:02:02Z"),
        ("session_20260101_020202_bbb", "2026-01-01T02:02:02Z"),
    ] {
        let dir = root.join(dir);
        write_file(&dir.join("messages.jsonl"), &shared);
        write_file(
            &dir.join("meta.json"),
            &serde_json::json!({"start_time": start_time}).to_string(),
        );
    }
    let ccc = root.join("session_20260101_030303_ccc");
    write_file(
        &ccc.join("messages.jsonl"),
        &line(serde_json::json!({"role": "user", "content": "rawneedle unique"})),
    );
    write_file(
        &ccc.join("meta.json"),
        &serde_json::json!({"start_time": "2026-01-01T03:03:03Z"}).to_string(),
    );

    let report = total_recall::fast_check::jsonl::run("vibe", "rawneedle", 0, Some(&root)).unwrap();
    assert_eq!(report.hit_count, 2, "{}", report.text);
    let bullets = text::bullets(&report.text);
    assert_eq!(
        bullets
            .iter()
            .filter(|b| b.contains("session_20260101_020202_bbb"))
            .count(),
        1,
        "bbb's dir-name prefix agrees with the shared meta start_time exactly: {bullets:?}"
    );
    assert!(
        !bullets.iter().any(|b| b.contains("_aaa")),
        "the aliased copy is never double-reported: {bullets:?}"
    );
    assert_eq!(
        bullets
            .iter()
            .filter(|b| b.contains("session_20260101_030303_ccc"))
            .count(),
        1,
        "distinct payloads stay distinct: {bullets:?}"
    );
}

/// A unified session is scanned over its chunk store — the journal is the
/// recovery log and replays the chunk tail, so it is not scanned twice —
/// and the window clock is the newest payload mtime.
#[test]
fn vibe_unified_scans_the_chunk_store_not_the_journal() {
    let root = scratch("fc_jsonl_vibe_unified");
    let dir = root.join("unified/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee");
    let chunk = dir.join("chunks/chunkabc123.json");
    let journal = dir.join("journal/00000000000001.jsonl");
    write_file(
        &chunk,
        &line(serde_json::json!({"parts": [{"text": "chunkneedle here"}]})),
    );
    write_file(
        &journal,
        &line(serde_json::json!({
            "type": "core_input", "payload": {"input": {"command": [{"text": "journalneedle"}]}}
        })),
    );
    write_file(
        &dir.join("meta.json"),
        &serde_json::json!({"start_time": "2026-01-01T05:05:05Z"}).to_string(),
    );

    let report =
        total_recall::fast_check::jsonl::run("vibe", "chunkneedle", 0, Some(&root)).unwrap();
    assert_eq!(report.hit_count, 1, "{}", report.text);
    let bullets = text::bullets(&report.text);
    assert_eq!(
        session_of(&bullets[0]),
        "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"
    );
    assert_eq!(message_of(&bullets[0]), "chunkabc123.json:line:1");

    let journal = total_recall::fast_check::jsonl::run("vibe", "journalneedle", 0, Some(&root));
    assert_eq!(
        journal.unwrap().hit_count,
        0,
        "the journal tail is not scanned twice"
    );

    // The window clock is the NEWEST payload mtime — both files aged out.
    age(&chunk, 100);
    age(&dir.join("journal/00000000000001.jsonl"), 100);
    let bounded =
        total_recall::fast_check::jsonl::run("vibe", "chunkneedle", 48, Some(&root)).unwrap();
    assert_eq!(bounded.hit_count, 0, "{}", bounded.text);
    let unbounded =
        total_recall::fast_check::jsonl::run("vibe", "chunkneedle", 0, Some(&root)).unwrap();
    assert_eq!(unbounded.hit_count, 1, "{}", unbounded.text);
}

/// The codex date tree, resumed-segment composite ids, and the
/// content-agnostic raw scan: a literal inside an encrypted `reasoning`
/// blob surfaces as a hit (documented, accepted).
#[test]
fn codex_walks_the_date_tree_and_resumed_segments() {
    let root = scratch("fc_jsonl_codex");
    let main = root
        .join("2026/12/27/rollout-2026-12-27T10-10-10-11111111-2222-3333-4444-555555555555.jsonl");
    let mut payload = String::new();
    payload.push_str(&line(serde_json::json!({
        "type": "session_meta", "timestamp": "2026-12-27T10:00:00Z",
        "payload": {"id": "11111111-2222-3333-4444-555555555555"}
    })));
    payload.push_str(&line(serde_json::json!({
        "type": "response_item", "timestamp": "2026-12-27T10:00:01Z",
        "payload": {"type": "message", "role": "user",
                    "content": [{"type": "input_text", "text": "codexneedle please"}]}
    })));
    payload.push_str(&line(serde_json::json!({
        "type": "response_item", "timestamp": "2026-12-27T10:00:02Z",
        "payload": {"type": "reasoning", "encrypted_content": "QUJDcodexneedleRB=="}
    })));
    write_file(&main, &payload);
    let segment = root.join(
        "2026/12/27/rollout-2026-12-27T11-11-11-22222222-3333-4444-5555-666666666666_77777777-8888-9999-0000-aaaaaaaaaaaa.jsonl",
    );
    write_file(
        &segment,
        &line(serde_json::json!({
            "type": "response_item", "timestamp": "2026-12-27T11:00:01Z",
            "payload": {"type": "message", "role": "assistant",
                        "content": [{"type": "output_text", "text": "codexneedle segment"}]}
        })),
    );

    let report =
        total_recall::fast_check::jsonl::run("codex", "codexneedle", 0, Some(&root)).unwrap();
    assert_eq!(report.hit_count, 3, "{}", report.text);
    assert!(
        report
            .text
            .lines()
            .next()
            .unwrap()
            .contains("harness: codex")
    );
    let bullets = text::bullets(&report.text);
    let main_hits: Vec<&String> = bullets
        .iter()
        .filter(|b| session_of(b) == "11111111-2222-3333-4444-555555555555")
        .collect();
    assert_eq!(main_hits.len(), 2, "{}", report.text);
    assert_eq!(message_of(main_hits[0]), "line:2");
    assert_eq!(message_of(main_hits[1]), "line:3");
    assert!(
        main_hits[1].contains("encrypted"),
        "the encrypted-blob hit is content-agnostic: {}",
        main_hits[1]
    );
    assert!(
        bullets.iter().any(|b| session_of(b)
            == "22222222-3333-4444-5555-666666666666_77777777-8888-9999-0000-aaaaaaaaaaaa"),
        "a resumed segment keeps its composite id: {bullets:?}"
    );

    // The window is the payload mtime: the aged segment drops out first.
    age(&segment, 100);
    let bounded =
        total_recall::fast_check::jsonl::run("codex", "codexneedle", 48, Some(&root)).unwrap();
    assert_eq!(bounded.hit_count, 2, "{}", bounded.text);
    let unbounded =
        total_recall::fast_check::jsonl::run("codex", "codexneedle", 0, Some(&root)).unwrap();
    assert_eq!(unbounded.hit_count, 3, "{}", unbounded.text);
}

/// The pi project-slug store: `<ISOts>_<uuid>.jsonl`, keyed by the filename
/// UUID and the 1-based line ordinal, windowed by the payload mtime.
#[test]
fn pi_scans_the_project_slug_store() {
    let root = scratch("fc_jsonl_pi");
    let file =
        root.join("my-project/2026-12-27T10.00.00_33333333-4444-5555-6666-777777777777.jsonl");
    let mut payload = String::new();
    payload.push_str(&line(serde_json::json!({
        "type": "session", "timestamp": "2026-12-27T10:00:00Z",
        "message": {"id": "33333333-4444-5555-6666-777777777777", "cwd": "/work"}
    })));
    payload.push_str(&line(serde_json::json!({
        "type": "message", "timestamp": "2026-12-27T10:00:05Z",
        "message": {"role": "user", "content": [{"type": "text", "text": "pineedle here"}]}
    })));
    write_file(&file, &payload);

    let report = total_recall::fast_check::jsonl::run("pi", "pineedle", 0, Some(&root)).unwrap();
    assert_eq!(report.hit_count, 1, "{}", report.text);
    assert!(report.text.lines().next().unwrap().contains("harness: pi"));
    let bullets = text::bullets(&report.text);
    assert_eq!(
        session_of(&bullets[0]),
        "33333333-4444-5555-6666-777777777777"
    );
    assert_eq!(message_of(&bullets[0]), "line:2");
    assert!(
        bullets[0].contains("2026-12-27T10:00:05Z"),
        "{}",
        bullets[0]
    );

    age(&file, 100);
    let bounded = total_recall::fast_check::jsonl::run("pi", "pineedle", 48, Some(&root)).unwrap();
    assert_eq!(bounded.hit_count, 0, "{}", bounded.text);
    let unbounded = total_recall::fast_check::jsonl::run("pi", "pineedle", 0, Some(&root)).unwrap();
    assert_eq!(unbounded.hit_count, 1, "{}", unbounded.text);
}

/// The CLI routes every file backend (and the `mistral-vibe` alias) to this
/// scan, keeps the no-hits exit 1 doctrine, and rejects a harness name
/// outside the set before any store is touched.
#[test]
fn cli_routes_the_file_backends() {
    let root = scratch("fc_jsonl_cli");
    build_vibe_legacy(&root);
    let cwd = child_cwd("fc_jsonl_cli");
    let binary = env!("CARGO_BIN_EXE_total-recall");

    let run = |harness: &str, literal: &str| {
        Command::new(binary)
            .args([
                "--harness",
                harness,
                "--root",
                root.to_str().unwrap(),
                "fast-check",
                "--literal",
                literal,
                "--hours",
                "0",
            ])
            .current_dir(&cwd)
            .env_remove("GROQ_API_KEY")
            .env_remove("MISTRAL_API_KEY")
            .output()
            .expect("binary ran")
    };

    let out = run("vibe", "rawneedle");
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("harness: vibe"), "{stdout}");
    assert!(stdout.contains("hits: 2"), "{stdout}");

    // The product's own name for the harness resolves to the same scan.
    let out = run("mistral-vibe", "rawneedle");
    assert!(out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("harness: vibe"),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );

    // No hits: the report still renders, and the exit code is 1.
    let out = run("vibe", "absent-xyzzy");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("hits: 0"),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );

    // A harness name outside the set is a house-form error naming the valid
    // values — and no store is scanned.
    let out = Command::new(binary)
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

/// The empty literal is a front-door refusal: house-form error, exit 2,
/// before any store is read — the nonexistent root proves the ordering (a
/// store touch would name the store instead).
#[test]
fn cli_rejects_an_empty_literal_before_any_store_is_read() {
    let cwd = child_cwd("fc_jsonl_cli_empty");
    let out = Command::new(env!("CARGO_BIN_EXE_total-recall"))
        .args([
            "--harness",
            "vibe",
            "--root",
            "/nonexistent-fixture-root-for-fast-check",
            "fast-check",
            "--literal",
            "",
            "--hours",
            "0",
        ])
        .current_dir(&cwd)
        .env_remove("GROQ_API_KEY")
        .env_remove("MISTRAL_API_KEY")
        .output()
        .expect("binary ran");
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("--literal must not be empty"), "{stderr}");
    assert!(!stderr.contains("cannot read the vibe store"), "{stderr}");
    let _ = std::fs::remove_dir_all(&cwd);
}
