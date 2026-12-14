//! The live bound primitives: window math and cap normalization. The old
//! JSON-envelope clamp machinery (Bounds/SizedRecord/clamp_*/fit_count/
//! finalize_bounds) is deleted with the record-array sink; per-record clips
//! now live in `crate::output` and carry sid:// pointers (law 3).

use total_recall::bound::{
    DEFAULT_MAX_BYTES, DEFAULT_MAX_RECORD_BYTES, DEFAULT_RECORD_LIMIT, MAX_BYTES_CEILING,
    MAX_RECORD_LIMIT, normalize_limit, normalize_max_bytes, normalize_max_record_bytes, window,
};

#[test]
fn window_tail_default_and_explicit_offset() {
    // omitted offset = the most recent `limit` records (the tail)
    assert_eq!(window(3000, None, 100), (2900, 3000));
    assert_eq!(
        window(50, None, 100),
        (0, 50),
        "a small session is fully covered"
    );
    // explicit offset pages forward; past the end is an empty window
    assert_eq!(window(250, Some(0), 100), (0, 100));
    assert_eq!(window(250, Some(100), 100), (100, 200));
    assert_eq!(window(50, Some(99_999), 100), (50, 50));
}

#[test]
fn normalize_limit_caps_at_max_and_defaults_zero() {
    assert_eq!(normalize_limit(0).unwrap(), DEFAULT_RECORD_LIMIT);
    assert_eq!(normalize_limit(7).unwrap(), 7);
    assert!(normalize_limit(MAX_RECORD_LIMIT + 1).is_err());
}

#[test]
fn normalize_caps_clamp_to_the_ceiling() {
    assert_eq!(normalize_max_bytes(0), MAX_BYTES_CEILING);
    assert_eq!(normalize_max_bytes(500), 500);
    assert_eq!(
        normalize_max_bytes(DEFAULT_MAX_BYTES + 1),
        MAX_BYTES_CEILING
    );
    assert_eq!(
        normalize_max_record_bytes(0),
        usize::MAX,
        "0 disables the clamp"
    );
    assert_eq!(normalize_max_record_bytes(128), 128);
    assert_eq!(DEFAULT_MAX_RECORD_BYTES, 256 * 1024);
}
