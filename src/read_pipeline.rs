//! Public seams for the live-session, per-harness read-through pipeline.
//!
//! The implementation is intentionally introduced behind black-box tests.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use arrow_array::{ArrayRef, Int64Array, RecordBatch, StringArray};
use arrow_schema::{DataType, Field, Schema};
use parquet::arrow::ArrowWriter;
use serde::{Deserialize, Serialize};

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterializedRecord {
    pub record_key: String,
    pub role: String,
    pub timestamp: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct ColumnarStore {
    root: PathBuf,
    harness: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
struct ArtifactMeta {
    source_max: u64,
    written_at: u64,
}

impl ColumnarStore {
    pub fn new(root: impl Into<PathBuf>, harness: impl Into<String>) -> Self {
        Self {
            root: root.into(),
            harness: harness.into(),
        }
    }

    pub fn artifact_path(&self, session_id: &str) -> PathBuf {
        self.root
            .join(&self.harness)
            .join(format!("{session_id}.parquet"))
    }

    fn meta_path(&self, session_id: &str) -> PathBuf {
        self.root
            .join(&self.harness)
            .join(format!("{session_id}.meta.json"))
    }

    pub fn is_valid(&self, session_id: &str, source_max: u64) -> bool {
        let Ok(meta) = fs::read(self.meta_path(session_id)) else {
            return false;
        };
        let Ok(meta) = serde_json::from_slice::<ArtifactMeta>(&meta) else {
            return false;
        };
        self.artifact_path(session_id).is_file()
            && IntermediateClock::new(source_max, meta.written_at).is_valid()
            && meta.source_max <= source_max
    }

    pub fn materialize(
        &self,
        session_id: &str,
        source_max: u64,
        records: &[MaterializedRecord],
    ) -> Result<PathBuf> {
        if self.is_valid(session_id, source_max) {
            return Ok(self.artifact_path(session_id));
        }
        let dir = self.root.join(&self.harness);
        fs::create_dir_all(&dir).context("create intermediate directory")?;
        let path = self.artifact_path(session_id);
        let meta_path = self.meta_path(session_id);
        let tmp_path = path.with_extension("parquet.tmp");
        let tmp_meta = meta_path.with_extension("json.tmp");
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&meta_path);

        let schema = Schema::new(vec![
            Field::new("record_key", DataType::Utf8, false),
            Field::new("role", DataType::Utf8, false),
            Field::new("timestamp", DataType::Int64, true),
        ]);
        let keys = StringArray::from_iter_values(records.iter().map(|r| r.record_key.as_str()));
        let roles = StringArray::from_iter_values(records.iter().map(|r| r.role.as_str()));
        let timestamps = Int64Array::from(records.iter().map(|r| r.timestamp).collect::<Vec<_>>());
        let columns: Vec<ArrayRef> = vec![Arc::new(keys), Arc::new(roles), Arc::new(timestamps)];
        let batch = RecordBatch::try_new(Arc::new(schema.clone()), columns)
            .context("build intermediate batch")?;
        let file = File::create(&tmp_path).context("create parquet temporary")?;
        let mut writer =
            ArrowWriter::try_new(file, Arc::new(schema), None).context("open parquet writer")?;
        writer.write(&batch).context("write parquet batch")?;
        writer.close().context("close parquet writer")?;
        fs::rename(&tmp_path, &path).context("publish parquet intermediate")?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        fs::write(
            &tmp_meta,
            serde_json::to_vec(&ArtifactMeta {
                source_max,
                written_at: now,
            })?,
        )
        .context("write intermediate metadata")?;
        fs::rename(&tmp_meta, &meta_path).context("publish intermediate metadata")?;
        Ok(path)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}
