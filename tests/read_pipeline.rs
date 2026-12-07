use total_recall::read_pipeline::{
    Clip, ColumnarStore, HarnessReader, IntermediateClock, LiveSession, MaterializedRecord,
    ReadPipeline, SessionSource, clip_records, pointer_for_record,
};

#[test]
fn an_intermediate_is_valid_only_when_the_source_clock_is_covered() {
    assert!(IntermediateClock::new(100, 100).is_valid());
    assert!(IntermediateClock::new(99, 100).is_valid());
    assert!(!IntermediateClock::new(101, 100).is_valid());
}

#[test]
fn every_clipped_record_has_a_record_pointer() {
    let clipped = clip_records("session-a", ["alpha", "beta", "gamma"], 10);
    assert!(matches!(clipped, Clip::Clipped { .. }));
    assert_eq!(
        pointer_for_record("session-a", 2),
        "sid://session-a?record=2"
    );
    assert!(clipped.pointer().is_some());
}

#[test]
fn live_session_metadata_is_resolved_on_each_read() {
    let source = SessionSource::new(vec![LiveSession::new("a", 10)]);
    let pipeline = ReadPipeline::new(source.clone());
    assert_eq!(pipeline.sessions()[0].id, "a");
    source.replace(vec![LiveSession::new("b", 20)]);
    assert_eq!(pipeline.sessions()[0].id, "b");
}

#[test]
fn a_harness_reader_materializes_only_its_own_intermediate() {
    let source = SessionSource::new(vec![LiveSession::new("a", 10)]);
    let pipeline = ReadPipeline::new(source);
    let reader = HarnessReader::new("vibe");
    let result = reader.read(&pipeline, "a").expect("read-through succeeds");
    assert_eq!(result.harness(), "vibe");
    assert!(result.materialized());
}

#[test]
fn stale_intermediates_are_rebuilt_deterministically_per_harness() {
    let root = std::env::temp_dir().join(format!("total-recall-columnar-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let store = ColumnarStore::new(&root, "vibe");
    let records = vec![MaterializedRecord {
        record_key: "0".into(),
        role: "user".into(),
        timestamp: Some(10),
    }];
    let first = store
        .materialize("session-a", 10, &records)
        .expect("first build");
    assert!(first.is_file());
    assert!(store.is_valid("session-a", 10));
    assert!(!store.is_valid("session-a", 9));
    let second = store
        .materialize("session-a", 11, &records)
        .expect("stale rebuild");
    assert_eq!(first, second);
    assert!(second.extension().is_some_and(|ext| ext == "parquet"));
    assert!(
        !ColumnarStore::new(&root, "codex")
            .artifact_path("session-a")
            .exists()
    );
    let _ = std::fs::remove_dir_all(root);
}
