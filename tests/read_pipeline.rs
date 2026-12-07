use total_recall::read_pipeline::{
    Clip, HarnessReader, IntermediateClock, LiveSession, ReadPipeline, SessionSource, clip_records,
    pointer_for_record,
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
