use std::path::PathBuf;
use std::time::Instant;

use total_recall::{RolloutAdapter, VibeAdapter, build_structured_prompt};

#[test]
fn test_vibe_format_speed() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("rollouts/vibe_sessions");
    let adapter = VibeAdapter::with_root(root);
    let messages = adapter
        .read_session_mmap("2a421f21")
        .expect("healthy fixture mmap read");

    // Measure steady-state formatting, not the first call's code-cache warm-up.
    // The median keeps the 10 ms budget while ignoring scheduler noise.
    let _warmup = build_structured_prompt(&messages);
    let mut samples = Vec::with_capacity(9);
    for _ in 0..9 {
        let start = Instant::now();
        let _prompt = build_structured_prompt(&messages);
        samples.push(start.elapsed());
    }
    samples.sort_unstable();
    let format_time = samples[4];

    assert!(
        format_time.as_millis() < 10,
        "Median format time should be < 10ms, took {format_time:?}; samples: {samples:?}"
    );
}
