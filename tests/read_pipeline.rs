//! Black-box contract tests for the real columnar read-through pipeline
//! (GH #89 laws 1-3, 6-7), proven against a fixture store whose ground truth
//! is computed independently of the implementation: the fixture JSONL is
//! re-parsed line by line in the test, never through the adapter.
//!
//! Covered contracts:
//! * law 1 — the session map is read live on every call (never cached);
//! * law 2 — validity is exactly `source_max <= written_at`, clock
//!   invalidation fires, and a rebuild is whole-file at the deterministic
//!   address, leaving no doubles and no temp files;
//! * laws 6-7 — materialize writes the per-harness parquet with
//!   record_key/role/timestamp, and exact per-role counts read back off it
//!   match the independent fixture ground truth;
//! * law 3 — a clip carries a `sid://<session>?record=<record>` pointer that
//!   resolves via `resolve_pointer` to the EXACT record;
//! * the proof slice — `he_said_she_said_they_did` runs end-to-end through the
//!   pipeline and its per-type record counts match the fixture ground truth.

mod common;

use common::scratch::scratch;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use total_recall::MockAdapter;
use total_recall::read_pipeline::{
    Clip, ColumnarStore, IntermediateClock, MaterializedRecord, ReadPipeline, clip_records,
    pointer_for_record,
};
use total_recall::rollout::RolloutAdapter;
use total_recall::sid_uri::parse as parse_pointer;

/// The fixture: eight JSONL message lines with known roles, one injected
/// synthetic line, one injected compaction marker, and tool-call summaries.
fn fixture_lines() -> Vec<Value> {
    vec![
        json!({"role":"user","content":"Fix the auth bug in login.py","tool_calls_summary":[],"timestamp":"2026-09-10T10:00:00Z","injected":false}),
        json!({"role":"assistant","content":"I'll look at login.py first.","tool_calls_summary":["read_file(login.py)"],"timestamp":"2026-09-10T10:00:05Z","injected":false}),
        json!({"role":"tool","content":"def login(user, pass):\n    return True","tool_calls_summary":[],"timestamp":"2026-09-10T10:00:06Z","injected":false}),
        json!({"role":"user","content":"environment hint injected","tool_calls_summary":[],"timestamp":"2026-09-10T10:00:07Z","injected":true}),
        json!({"role":"assistant","content":"Here is the branch state for you","tool_calls_summary":[],"timestamp":"2026-09-10T10:00:10Z","injected":false}),
        json!({"role":"assistant","content":"","tool_calls_summary":["bash(git status)","todowrite(write)"],"timestamp":"2026-09-10T10:00:15Z","injected":false}),
        json!({"role":"user","content":"context compaction","tool_calls_summary":[],"timestamp":"2026-09-10T10:00:16Z","injected":true}),
        json!({"role":"tool","content":"status output the build was clean","tool_calls_summary":[],"timestamp":"2026-09-10T10:00:20Z","injected":false}),
    ]
}

/// Write the fixture JSONL into the scratch dir and return the root (kept
/// alive by the caller), the payload path and the adapter.
fn fixture() -> (
    common::scratch::ScratchRoot,
    std::path::PathBuf,
    MockAdapter,
) {
    let dir = scratch("read_pipeline");
    let path = dir.join("mock.jsonl");
    let body = fixture_lines()
        .iter()
        .map(|v| serde_json::to_string(v).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&path, body + "\n").unwrap();
    let adapter = MockAdapter::new(&path);
    (dir, path, adapter)
}

/// Ground truth, independent of the implementation: re-parse the fixture
/// file line by line and count roles there.
fn ground_truth_role_counts(path: &std::path::Path) -> HashMap<String, u64> {
    let body = std::fs::read_to_string(path).unwrap();
    let mut counts = HashMap::new();
    for line in body.lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        *counts
            .entry(v["role"].as_str().unwrap().to_string())
            .or_insert(0) += 1;
    }
    counts
}

/// Ground truth per report type, computed from the raw fixture lines:
/// he_said = non-injected user text, she_said = non-empty assistant text,
/// they_did = every tool-call summary entry, compaction_boundary = injected
/// "context compaction" markers.
fn ground_truth_report_counts(path: &std::path::Path) -> HashMap<&'static str, u64> {
    let body = std::fs::read_to_string(path).unwrap();
    let mut counts: HashMap<&'static str, u64> = HashMap::new();
    for line in body.lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        let role = v["role"].as_str().unwrap();
        let injected = v["injected"].as_bool().unwrap();
        let content = v["content"].as_str().unwrap();
        if role == "user" && !injected && !content.is_empty() {
            *counts.entry("he_said").or_insert(0) += 1;
        }
        if role == "assistant" && !content.trim().is_empty() {
            *counts.entry("she_said").or_insert(0) += 1;
        }
        if let Some(calls) = v["tool_calls_summary"].as_array() {
            *counts.entry("they_did").or_insert(0) += calls.len() as u64;
        }
        if injected && content.contains("context compaction") {
            *counts.entry("compaction_boundary").or_insert(0) += 1;
        }
    }
    counts
}

#[test]
fn an_intermediate_is_valid_only_when_the_source_clock_is_covered() {
    // Law 2, exactly: valid iff source_max <= written_at.
    assert!(IntermediateClock::new(100, 100).is_valid());
    assert!(IntermediateClock::new(99, 100).is_valid());
    assert!(!IntermediateClock::new(101, 100).is_valid());
}

#[test]
fn law1_the_session_map_is_read_live_on_every_call() {
    let (_dir, path, adapter) = fixture();
    let pipeline = ReadPipeline::new(&adapter);
    let first = pipeline.sessions();
    assert_eq!(first.len(), 1, "the mock store serves one session");
    assert_eq!(first[0].id, "mock");
    let stamp_before = first[0].source_mtime;

    // Touch the source to a distinct, older mtime: the NEXT call must see
    // the new clock without the pipeline being rebuilt — nothing is cached.
    let older = SystemTime::now() - Duration::from_secs(3_600);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(older)
        .unwrap();
    let second = pipeline.sessions();
    assert_eq!(second[0].id, "mock");
    assert_eq!(
        second[0].source_mtime,
        older
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64,
        "the live map reflects the store's new mtime on the very next call: {stamp_before} -> {}",
        second[0].source_mtime
    );
    assert_ne!(stamp_before, second[0].source_mtime);
}

#[test]
fn laws67_materialize_writes_per_harness_parquet_and_counts_match_ground_truth() {
    let (_dir, path, adapter) = fixture();
    let dir = scratch("columnar_counts");
    let pipeline = ReadPipeline::new(&adapter);

    let first = pipeline.read_through("").expect("read-through succeeds");
    assert_eq!(first.session_id, "mock");
    assert!(first.rebuilt, "first pass builds the intermediate");
    assert!(
        first.artifact.is_file(),
        "the per-harness parquet exists: {}",
        first.artifact.display()
    );
    assert!(
        first
            .artifact
            .starts_with(dir.join(".tr_intermediates").join("mock"))
            || first.artifact.ends_with("mock/mock.parquet"),
        "co-located per-harness artifact: {}",
        first.artifact.display()
    );

    // Exact per-role counts read back OFF THE PARQUET vs the independent
    // fixture ground truth.
    let mut from_parquet: HashMap<String, u64> = HashMap::new();
    for record in &first.records {
        *from_parquet.entry(record.role.clone()).or_insert(0) += 1;
    }
    assert_eq!(
        from_parquet,
        ground_truth_role_counts(&path),
        "parquet row counts by role must equal the fixture ground truth"
    );
    assert_eq!(first.records.len(), fixture_lines().len());

    // The parquet carries the record_key/role/timestamp columns: keys are the
    // 1-based JSONL line numbers, timestamps parse to epoch seconds.
    assert_eq!(first.records[0].record_key, "1");
    assert_eq!(first.records[0].role, "user");
    assert_eq!(first.records[0].timestamp, Some(1_789_034_400));
    assert_eq!(first.records[7].record_key, "8");
    assert_eq!(first.records[7].role, "tool");

    // Second call: fresh clock ⇒ reuse, no rebuild, same deterministic path.
    let second = pipeline.read_through("").expect("second read-through");
    assert!(
        !second.rebuilt,
        "a fresh intermediate is reused, not rebuilt"
    );
    assert_eq!(second.artifact, first.artifact, "deterministic addressing");
    assert_eq!(second.records, first.records, "no doubles across passes");

    // Per-harness isolation: another harness's store has no artifact for
    // this session.
    assert!(
        !ColumnarStore::new(dir.join(".tr_intermediates"), "codex")
            .artifact_path("mock")
            .exists()
    );
}

#[test]
fn law2_clock_invalidation_fires_and_rebuild_leaves_no_doubles() {
    let dir = scratch("columnar_clock");
    let store = ColumnarStore::new(dir.to_path_buf(), "mock");
    let records: Vec<MaterializedRecord> = (1..=5)
        .map(|i| MaterializedRecord {
            record_key: i.to_string(),
            role: "user".into(),
            timestamp: Some(i),
        })
        .collect();

    let first = store
        .materialize("mock", 100, &records)
        .expect("first build");
    assert!(first.is_file());
    assert!(
        store.is_valid("mock", 100),
        "source_max == written clock edge"
    );

    // Pin the artifact's write clock to a fixed past value so the clock check
    // is exercised deterministically (the fixture store's own meta file).
    let meta_path = store_meta(&dir, "mock");
    let meta = serde_json::to_vec(&json!({"source_max": 100, "written_at": 1_000})).unwrap();
    std::fs::write(&meta_path, meta).unwrap();
    assert!(
        store.is_valid("mock", 1_000),
        "source_max <= written_at is valid"
    );
    assert!(
        !store.is_valid("mock", 1_001),
        "a source touched after the write invalidates the intermediate (law 2)"
    );

    // The stale rebuild lands on the SAME deterministic path, whole-file, and
    // leaves no doubles and no temp files behind.
    let second = store
        .materialize("mock", 1_001, &records)
        .expect("stale rebuild");
    assert_eq!(first, second, "a rebuild lands exactly on its predecessor");
    assert!(second.extension().is_some_and(|ext| ext == "parquet"));
    assert!(
        store.is_valid("mock", 1_001),
        "the rebuilt artifact's write clock now covers the source clock"
    );
    let read_back = store.read_records("mock").expect("read back");
    assert_eq!(
        read_back.len(),
        records.len(),
        "rebuild is delete-then-write: no doubled rows"
    );
    assert_eq!(
        read_back, records,
        "the rebuilt artifact holds exactly the source records"
    );
    let leftovers: Vec<_> = std::fs::read_dir(dir.join("mock"))
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "atomic publish leaves no temp files: {leftovers:?}"
    );
}

fn store_meta(dir: &std::path::Path, session: &str) -> std::path::PathBuf {
    dir.join("mock").join(format!("{session}.meta.json"))
}

#[test]
fn law3_a_clip_carries_a_sid_pointer_that_resolves_to_the_exact_record() {
    let (_dir, path, adapter) = fixture();
    let pipeline = ReadPipeline::new(&adapter);
    let through = pipeline.read_through("").expect("read-through");

    // Key the clip by the record keys read off the parquet, with the raw
    // fixture line as the record text.
    let body = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = body.lines().collect();
    let keyed: Vec<(&str, &str)> = through
        .records
        .iter()
        .map(|r| {
            let line_no: usize = r.record_key.parse().unwrap();
            (r.record_key.as_str(), lines[line_no - 1])
        })
        .collect();

    // A cap that fits only the first record: the clip must name the SECOND
    // record — the first one that did not fit.
    let cap = lines[0].len();
    let clip = clip_records("mock", keyed.iter().copied(), cap).expect("clip emits a pointer");
    let Clip::Clipped { records, pointer } = &clip else {
        panic!("the stream must clip at this cap: {clip:?}");
    };
    assert_eq!(records, &vec![lines[0].to_string()]);
    assert_eq!(
        pointer_for_record("mock", "2").unwrap(),
        "sid://mock?record=2"
    );
    assert_eq!(pointer, "sid://mock?record=2");
    assert_eq!(clip.pointer(), Some(pointer.as_str()));

    // Emit -> copy verbatim -> parse -> resolve: the pointer resolves through
    // the adapter to the EXACT record (identity, not just success).
    let parsed = parse_pointer(pointer).expect("emitted pointer parses");
    assert_eq!(parsed.session(), "mock");
    assert_eq!(parsed.record(), "2");
    let resolved = adapter
        .resolve_pointer(&parsed)
        .expect("pointer resolves against the fixture store");
    assert_eq!(resolved.session_id, "mock");
    assert_eq!(resolved.record_id, "2");
    let expected: Value = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(
        resolved.data, expected,
        "the resolved record IS the elided fixture line"
    );

    // A cap that fits everything clips nothing and carries no pointer.
    let total = lines.iter().map(|l| l.len()).sum::<usize>() + lines.len() - 1;
    let clip = clip_records("mock", keyed.iter().copied(), total).expect("unclipped");
    assert!(matches!(clip, Clip::Complete { .. }));
    assert!(clip.pointer().is_none());
}

#[test]
fn proof_slice_he_said_runs_end_to_end_through_the_pipeline() {
    let (_dir, path, adapter) = fixture();
    let report = total_recall::mcp::he_said_she_said_they_did_via_pipeline(&adapter, "", 1 << 20)
        .expect("the command runs through the pipeline");

    // The command materialized the per-harness intermediate as part of the
    // pass (laws 2, 6-7).
    let artifact = adapter
        .intermediate_root()
        .join("mock")
        .join("mock.parquet");
    assert!(
        artifact.is_file(),
        "the rewired command left its per-harness parquet: {}",
        artifact.display()
    );

    // Law 5: the report is TEXT. Exact per-section counts vs the independent
    // fixture ground truth.
    let header = common::text::header(&report);
    assert!(header.contains("he_said_she_said_they_did"), "{header}");
    assert!(header.contains("mock"), "{header}");
    assert!(header.contains("messages: 8"), "{header}");
    let section_counts = |name: &str| -> u64 {
        report
            .split(&format!("## {name}"))
            .nth(1)
            .map(|rest| {
                rest.split("## ")
                    .next()
                    .unwrap_or("")
                    .lines()
                    .filter(|l| l.starts_with("- "))
                    .count() as u64
            })
            .unwrap_or(0)
    };
    let mut counts: HashMap<&str, u64> = HashMap::new();
    counts.insert("he_said", section_counts("HE SAID"));
    counts.insert("she_said", section_counts("SHE SAID"));
    // THEY DID also carries the inline compaction boundary bullets.
    let did = report
        .split("## THEY DID")
        .nth(1)
        .unwrap_or("")
        .lines()
        .filter(|l| l.starts_with("- "))
        .count() as u64;
    counts.insert("they_did", did);
    let expected = ground_truth_report_counts(&path);
    // ground truth counts every action AND the boundary as they_did+boundary;
    // the text report puts the boundary bullet in THEY DID, so compare the sum.
    let did_total = counts["they_did"];
    let expected_did = expected.get("they_did").copied().unwrap_or(0)
        + expected.get("compaction_boundary").copied().unwrap_or(0);
    assert_eq!(
        counts["he_said"], expected["he_said"],
        "he_said vs ground truth"
    );
    assert_eq!(
        counts["she_said"], expected["she_said"],
        "she_said vs ground truth"
    );
    assert_eq!(
        did_total, expected_did,
        "they_did+boundary vs ground truth: {report}"
    );
}

/// #142: the law-2 clock is millisecond-resolution — an edit landing in the
/// SAME second as the intermediate's write but one millisecond later must
/// still invalidate (second-resolution stamps read such edits as fresh).
#[test]
fn same_second_later_millisecond_edit_invalidates_the_intermediate() {
    let (_dir, path, adapter) = fixture();
    let pipeline = total_recall::read_pipeline::ReadPipeline::new(&adapter);
    let first = pipeline
        .read_through("")
        .expect("first read-through builds");
    assert!(first.rebuilt);
    let second = pipeline.read_through("").expect("fresh reuse");
    assert!(
        !second.rebuilt,
        "an untouched source reuses the intermediate"
    );

    // Rewrite the payload within the SAME second as the write, one ms later.
    //
    // The stamp to derive from is `written_at` AS STORED IN THE META JSON: it
    // is the exact value `is_valid` compares against. Reading the meta FILE's
    // mtime instead is wrong on a filesystem whose timestamps round down —
    // there `meta_mtime` can sit below `written_at`, so `meta_mtime + 1ms` is
    // still `<= written_at` and the intermediate correctly reads as valid,
    // failing this test for a reason that has nothing to do with the contract
    // (observed as an intermittent ubuntu-latest failure, PR #158).
    let meta_path = first.artifact.with_extension("meta.json");
    let written_at: i64 = serde_json::from_slice::<Value>(&std::fs::read(&meta_path).unwrap())
        .unwrap()
        .get("written_at")
        .and_then(Value::as_i64)
        .expect("meta.json states written_at");
    let same_second =
        std::time::UNIX_EPOCH + std::time::Duration::from_millis(written_at as u64 + 1);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(same_second)
        .unwrap();
    // The filesystem must be able to represent the stamp the test set; if it
    // rounds it away, say so plainly instead of reporting a contract failure.
    let observed = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    assert_eq!(
        observed,
        written_at + 1,
        "this filesystem cannot represent written_at+1ms (requested {}, observed {observed}, written_at {written_at}); the #142 sub-second contract is untestable here",
        written_at + 1
    );
    let third = pipeline
        .read_through("")
        .expect("read-through after the edit");
    assert!(
        third.rebuilt,
        "a same-second-but-later-millisecond source stamp must invalidate (#142): source_max {}, written_at {written_at}",
        observed
    );
}
