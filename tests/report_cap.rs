//! Flood control for the TEXT path (laws 3-5): every tool's output is text,
//! capped by `cap_text`. Over the cap the whole text is published to a
//! private overflow file and the return is cut at a line boundary with an
//! EOF marker carrying the `file://` pointer and the `next_offset`
//! continuation (#148/#149). Publication is fail-closed.
//!
//! File-system-coupled assertions live in tests that own their scratch dir.

mod common;

use common::scratch::scratch;
fn input() -> String {
    let mut s = String::new();
    for i in 0..40 {
        s.push_str(&format!(
            "line {i} with enough words to pass any cap check\n"
        ));
    }
    s
}

// --- slice 4 (laws 3/4/0, #148/#149): the text cap is fail-closed and every
// truncation carries a resolvable pointer plus an explicit continuation. ---

/// #148: when the overflow file cannot be published, the call is an ERROR —
/// never a marker pointing at a missing or partial "complete" file.
/// Written RED.
#[test]
fn overflow_publication_fails_closed_when_the_file_cannot_be_written() {
    let dir = scratch("cap_text_fail_closed");
    // A FILE where the overflow root should be: create_dir_all fails.
    let blocker = dir.join("blocker");
    std::fs::write(&blocker, "not a dir").unwrap();
    let content = input();
    let result = total_recall::report_cap::cap_text_at("test_tool", "scope", content, 64, &blocker);
    assert!(
        result.is_err(),
        "a failed overflow write must be an error, not a marker: {result:?}"
    );
    let err = result.unwrap_err();
    assert!(
        err.contains("overflow") || err.contains("failed"),
        "the error names the failed publication: {err}"
    );
    assert!(
        !blocker.join("test_tool").exists(),
        "no partial overflow file may be left behind"
    );
}

/// Laws 3/4 + #149: an over-cap text response is cut at a line boundary and
/// the marker carries the `file://` pointer to the whole file (a truncation
/// without a pointer is illegal) plus `next_offset`, the explicit 1-based
/// line in the full report where continuation resumes. Written RED.
#[test]
fn overflow_marker_carries_file_pointer_and_next_offset() {
    let dir = scratch("cap_text_marker");
    let content = input(); // 40 lines
    let out =
        total_recall::report_cap::cap_text_at("test_tool", "scope", content.clone(), 200, &dir)
            .expect("publication succeeds");
    let marker_pos = out
        .find("--- [EOF-TRUNCATED] ---")
        .expect("the marker: {out}");
    let head = &out[..marker_pos];
    let marker = &out[marker_pos..];
    assert!(
        head.len() <= 200,
        "the cut is at or under the cap: {}",
        head.len()
    );
    assert!(head.ends_with('\n'), "the cut is at a line boundary");
    let full_line = marker
        .lines()
        .find(|l| l.starts_with("full_report: "))
        .expect("the marker names the full report");
    let pointer = full_line.trim_start_matches("full_report: ").trim();
    assert!(
        pointer.starts_with("file://"),
        "the pointer is a file:// URL to the real overflow file: {pointer}"
    );
    let file = std::path::PathBuf::from(pointer.trim_start_matches("file://"));
    assert!(file.is_file(), "the pointer resolves: {pointer}");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        content,
        "the overflow file carries the WHOLE content"
    );
    let next = marker
        .lines()
        .find(|l| l.starts_with("next_offset: "))
        .expect("the marker states the continuation offset: {marker}");
    let next: usize = next
        .trim_start_matches("next_offset: ")
        .trim()
        .parse()
        .unwrap();
    let head_lines = head.lines().count();
    assert_eq!(
        next,
        head_lines + 1,
        "next_offset is the first full_report line NOT returned"
    );
    assert!(marker.contains("total_bytes: ") && marker.contains("returned_bytes: "));
}

/// Under the cap the text is returned untouched and no overflow file is
/// written. Written RED.
#[test]
fn cap_text_under_the_cap_returns_untouched_and_writes_nothing() {
    let dir = scratch("cap_text_under");
    let content = "short text\n".to_string();
    let out =
        total_recall::report_cap::cap_text_at("test_tool", "scope", content.clone(), 4096, &dir)
            .expect("under the cap is not an error");
    assert_eq!(out, content);
    let leftovers: Vec<_> = std::fs::read_dir(&*dir).unwrap().collect();
    assert!(
        leftovers.is_empty(),
        "no overflow file under the cap: {leftovers:?}"
    );
}
