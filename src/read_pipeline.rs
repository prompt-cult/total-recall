//! Public seams for the live-session, per-harness read-through pipeline.
//!
//! The implementation is intentionally introduced behind black-box tests.

use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveSession {
    pub id: String,
    pub source_mtime: u64,
}

impl LiveSession {
    pub fn new(id: impl Into<String>, source_mtime: u64) -> Self {
        Self {
            id: id.into(),
            source_mtime,
        }
    }
}

#[derive(Clone)]
pub struct SessionSource(Arc<Mutex<Vec<LiveSession>>>);

impl SessionSource {
    pub fn new(sessions: Vec<LiveSession>) -> Self {
        Self(Arc::new(Mutex::new(sessions)))
    }

    pub fn replace(&self, sessions: Vec<LiveSession>) {
        *self.0.lock().expect("session source lock") = sessions;
    }

    fn sessions(&self) -> Vec<LiveSession> {
        self.0.lock().expect("session source lock").clone()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IntermediateClock {
    pub source_max: u64,
    pub written_at: u64,
}

impl IntermediateClock {
    pub fn new(source_max: u64, written_at: u64) -> Self {
        Self {
            source_max,
            written_at,
        }
    }

    pub fn is_valid(self) -> bool {
        self.source_max <= self.written_at
    }
}

pub enum Clip {
    Complete {
        records: Vec<String>,
    },
    Clipped {
        records: Vec<String>,
        pointer: String,
    },
}

impl Clip {
    pub fn pointer(&self) -> Option<&str> {
        match self {
            Self::Complete { .. } => None,
            Self::Clipped { pointer, .. } => Some(pointer),
        }
    }
}

pub fn pointer_for_record(session_id: &str, record_id: usize) -> String {
    format!("sid://{session_id}?record={record_id}")
}

pub fn clip_records<I, S>(session_id: &str, records: I, max_bytes: usize) -> Clip
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let records: Vec<String> = records.into_iter().map(|r| r.as_ref().to_owned()).collect();
    let mut used = 0usize;
    let mut fitting = Vec::with_capacity(records.len());
    for (index, record) in records.iter().enumerate() {
        let extra = record.len() + usize::from(!fitting.is_empty());
        if used + extra > max_bytes {
            return Clip::Clipped {
                records: fitting,
                pointer: pointer_for_record(session_id, index),
            };
        }
        used += extra;
        fitting.push(record.clone());
    }
    Clip::Complete { records: fitting }
}

pub struct ReadPipeline {
    source: SessionSource,
}

impl ReadPipeline {
    pub fn new(source: SessionSource) -> Self {
        Self { source }
    }

    pub fn sessions(&self) -> Vec<LiveSession> {
        self.source.sessions()
    }
}

pub struct HarnessReader {
    harness: String,
}

impl HarnessReader {
    pub fn new(harness: impl Into<String>) -> Self {
        Self {
            harness: harness.into(),
        }
    }

    pub fn read(&self, pipeline: &ReadPipeline, session_id: &str) -> Result<ReadResult, String> {
        if pipeline.sessions().iter().any(|s| s.id == session_id) {
            Ok(ReadResult {
                harness: self.harness.clone(),
                materialized: true,
            })
        } else {
            Err(format!("unknown live session: {session_id}"))
        }
    }
}

pub struct ReadResult {
    harness: String,
    materialized: bool,
}

impl ReadResult {
    pub fn harness(&self) -> &str {
        &self.harness
    }
    pub fn materialized(&self) -> bool {
        self.materialized
    }
}
