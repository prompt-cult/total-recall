//! Unit tests for the bounded-extraction primitives.

use total_recall::bound::*;
use total_recall::rollout::RolloutMessage;

fn msg(content: &str) -> RolloutMessage {
    RolloutMessage {
        role: "user".to_string(),
        content: content.to_string(),
        thinking: None,
        tool_calls_summary: Vec::new(),
        tool_call_details: Vec::new(),
        tool_call_input: None,
        tool_call_id: None,
        tool_call_name: None,
        tool_call_output: None,
        model: None,
        timestamp: Some("2026-09-15T09:59:55Z".to_string()),
        injected: false,
    }
}

#[test]
fn normalize_limit_defaults_and_caps() {
    assert_eq!(normalize_limit(0).unwrap(), DEFAULT_RECORD_LIMIT);
    assert_eq!(normalize_limit(50).unwrap(), 50);
    assert!(normalize_limit(MAX_RECORD_LIMIT + 1).is_err());
}

#[test]
fn normalize_max_bytes_clamps_to_ceiling() {
    assert_eq!(normalize_max_bytes(0), MAX_BYTES_CEILING);
    assert_eq!(normalize_max_bytes(1024), 1024);
    assert_eq!(normalize_max_bytes(usize::MAX), MAX_BYTES_CEILING);
}

#[test]
fn window_tail_selects_most_recent() {
    // offset None -> tail of the list
    assert_eq!(window(1000, None, 100), (900, 1000));
    // fewer records than the limit -> whole list
    assert_eq!(window(50, None, 100), (0, 50));
}

#[test]
fn window_offset_walks_from_index() {
    assert_eq!(window(1000, Some(0), 100), (0, 100));
    assert_eq!(window(1000, Some(950), 100), (950, 1000));
    // offset past the end clamps to empty
    assert_eq!(window(1000, Some(5000), 100), (1000, 1000));
}

#[test]
fn clamp_message_respects_char_boundaries() {
    let mut m = msg(&"é".repeat(1000)); // 2-byte chars, 2000 bytes
    let clamped = clamp_message(&mut m, 100);
    assert!(clamped);
    assert!(m.content.len() <= 100);
    // did not split a UTF-8 char
    assert!(m.content.chars().all(|c| c == 'é'));
}

#[test]
fn clamp_message_unlimited_is_noop() {
    let mut m = msg(&"x".repeat(1_000_000));
    assert!(!clamp_message(&mut m, usize::MAX));
    assert_eq!(m.content.len(), 1_000_000);
}

#[test]
fn clamp_record_stays_valid_json_within_every_positive_cap() {
    let record = serde_json::json!({
        "role": "user",
        "content": "é".repeat(2000),
        "timestamp": "2026-09-15T09:59:55Z",
        "injected": false
    });
    for cap in [1, 2, 18, 19, 20, 128, 1024] {
        let (clamped, was_clamped) = clamp_record(&record, cap);
        assert!(was_clamped, "cap {cap} should clamp");
        let json = serde_json::to_string(&clamped).expect("valid JSON");
        assert!(json.len() <= cap, "cap {cap}: {json}");
        serde_json::from_str::<serde_json::Value>(&json).expect("parse clamped JSON");
    }
    let (marker, _) = clamp_record(&record, 19);
    assert_eq!(marker, serde_json::json!({"_truncated": true}));
    let (unclamped, was_clamped) = clamp_record(&record, 0);
    assert!(!was_clamped);
    assert_eq!(unclamped, record);
}

#[test]
fn fit_count_stops_at_budget() {
    let records: Vec<SizedRecord> = (0..10)
        .map(|_| SizedRecord {
            json: "x".repeat(100),
            bytes: 100,
        })
        .collect();
    // budget 350 -> 3 records (3*101 = 303), 4th would be 404 > 350
    assert_eq!(fit_count(&records, 350), 3);
    // always emits at least one record even if it alone exceeds the budget
    assert_eq!(fit_count(&records, 1), 1);
}

#[test]
fn finalize_bounds_reports_truncation_and_next_offset() {
    let b = finalize_bounds(7525, 0, 100, 100, true, false, vec![], 8_388_608, 50_000);
    assert!(b.truncated);
    assert_eq!(b.truncation_reason, "record_limit");
    assert_eq!(b.next_offset, Some(100));
    assert!(b.notice.contains("next_offset=100"));

    let done = finalize_bounds(50, 0, 100, 50, false, false, vec![], 8_388_608, 5_000);
    assert!(!done.truncated);
    assert_eq!(done.next_offset, None);
    assert!(done.notice.is_empty());
}

#[test]
fn finalize_bounds_empty_window_never_signals_truncation() {
    // Paging past the end: offset clamps to total, returned 0 — nothing was
    // cut, so truncated must be false and the notice empty.
    let b = finalize_bounds(1000, 5000, 100, 0, true, false, vec![], 8_388_608, 0);
    assert_eq!(b.returned_records, 0);
    assert!(!b.truncated);
    assert!(b.truncation_reason.is_empty());
    assert!(b.notice.is_empty());
    assert_eq!(b.next_offset, None);
    // An empty session behaves the same.
    let empty = finalize_bounds(0, 0, 100, 0, false, false, vec![], 8_388_608, 0);
    assert!(!empty.truncated);
    assert!(empty.notice.is_empty());
}
