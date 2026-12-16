//! The live-session, per-harness read-through columnar pipeline — the
//! machinery behind GH #89's data-model laws 1-3 and 6-7.
//!
//! * **Law 1 (session map, never cached):** [`ReadPipeline::sessions`] asks the
//!   harness store for its live session map on EVERY call — no session list is
//!   ever cached by this module.
//! * **Law 2 (clock check):** an intermediate is valid iff the session's
//!   source clock (`source_max`, the store's last-modified stamp in
//!   MILLISECONDS) is `<=` the intermediate's `written_at` (also millis)
//!   ([`IntermediateClock::is_valid`]). Invalid
//!   means absent: the rebuild is a whole-file delete-then-write at a
//!   deterministic address (same session id ⇒ same artifact path), published
//!   atomically (temp file + rename), so a rebuild lands exactly on its
//!   predecessor and no reader ever sees two builds of one session.
//! * **Laws 6-7 (columnar intermediate, per-harness, read-through):**
//!   [`ColumnarStore::materialize`] writes one parquet per harness per session
//!   with `record_key` / `role` / `timestamp` columns, co-located with the
//!   harness's store under [`RolloutAdapter::intermediate_root`];
//!   [`ColumnarStore::read_records`] reads those columns back straight off the
//!   parquet — the default query route.
//! * **Law 3 (every clip carries a pointer):** [`clip_records`] truncates a
//!   record stream at a byte cap and the truncation carries a
//!   `sid://<session>?record=<record-key>` pointer (grammar in
//!   [`crate::sid_uri`]) naming the first record that did not fit.
//!
//! [`ReadPipeline::read_through`] is the end-to-end pass: live resolve (law 1) →
//! clock check (law 2) → materialize when absent/stale (laws 6-7) → read the
//! record columns back off the parquet (law 7).

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use arrow_array::{Array, ArrayRef, Int64Array, RecordBatch, StringArray};
use arrow_schema::{DataType, Field, Schema};
use parquet::arrow::ArrowWriter;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use serde::{Deserialize, Serialize};

use crate::rollout::{RecordRef, RolloutAdapter, SessionMapScope};
use crate::sid_uri::{SidUri, SidUriError};

/// Per-process uniqueness for intermediate temp files, so concurrent rebuilds
/// of one session never share a temp path.
static TMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// One row of the live session map (law 1): the session's canonical id and its
/// source clock — the session's last-modification time in MILLISECONDS since
/// the Unix epoch (file mtime, or the max timestamp in the database).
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

/// The law-2 clock pair of one intermediate: the source's maximum
/// last-modified time and the intermediate's own write time, both
/// MILLISECONDS since the Unix epoch (#142: sub-second edits invalidate).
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

    /// Law 2: an intermediate is valid iff the session's last-modification
    /// time is less than or equal to the intermediate's written time.
    pub fn is_valid(self) -> bool {
        self.source_max <= self.written_at
    }
}

/// A clipped record stream (law 3): the records that fit, plus — when the
/// stream was cut — the `sid://` pointer naming the first record that did
/// not fit. A truncation without a pointer is illegal, so `Clipped` always
/// carries one.
#[derive(Debug)]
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

/// Law 3: emit the pointer to one record inside a session —
/// `sid://<session-id>?record=<record-key>` — through the shared grammar, so
/// every emitted pointer round-trips through [`crate::sid_uri::parse`].
pub fn pointer_for_record(session_id: &str, record_key: &str) -> Result<String, SidUriError> {
    Ok(SidUri::with_record(session_id, record_key)?.format())
}

/// Clip a keyed record stream at `max_bytes`. Each item is
/// `(record_key, text)`; the records that fit are returned inline and, the
/// first time one does not fit, the clip carries the `sid://` pointer to
/// THAT record's key — the full fact the caller hands back verbatim.
pub fn clip_records<K, S, I>(
    session_id: &str,
    records: I,
    max_bytes: usize,
) -> Result<Clip, SidUriError>
where
    K: AsRef<str>,
    S: AsRef<str>,
    I: IntoIterator<Item = (K, S)>,
{
    let records: Vec<(String, String)> = records
        .into_iter()
        .map(|(key, text)| (key.as_ref().to_owned(), text.as_ref().to_owned()))
        .collect();
    let mut used = 0usize;
    let mut fitting = Vec::with_capacity(records.len());
    for (key, text) in &records {
        let extra = text.len() + usize::from(!fitting.is_empty());
        if used + extra > max_bytes {
            let pointer = pointer_for_record(session_id, key)?;
            return Ok(Clip::Clipped {
                records: fitting,
                pointer,
            });
        }
        used += extra;
        fitting.push(text.clone());
    }
    Ok(Clip::Complete { records: fitting })
}

/// One record of the columnar intermediate (laws 6-7): the parquet row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterializedRecord {
    pub record_key: String,
    pub role: String,
    pub timestamp: Option<i64>,
}

impl From<&RecordRef> for MaterializedRecord {
    fn from(record: &RecordRef) -> Self {
        Self {
            record_key: record.record_key.clone(),
            role: record.role.clone(),
            timestamp: record.ts,
        }
    }
}

/// The per-harness, co-located columnar read-through store (laws 6-7): one
/// parquet artifact per session at a deterministic address
/// (`<root>/<harness>/<session-id>.parquet`) plus its clock metadata, both
/// published atomically.
#[derive(Clone, Debug)]
pub struct ColumnarStore {
    root: PathBuf,
    harness: String,
}

/// The clock metadata sidecar of one artifact: the source clock the build
/// saw and the wall clock it was written at (law 2).
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
struct ArtifactMeta {
    source_max: u64,
    written_at: u64,
}

/// The intermediate's column schema (laws 6-7): `record_key` is the stable
/// per-record identity the `sid://` `record=` key carries, `role` the
/// normalized role, `timestamp` the record time when known.
fn intermediate_schema() -> Schema {
    Schema::new(vec![
        Field::new("record_key", DataType::Utf8, false),
        Field::new("role", DataType::Utf8, false),
        Field::new("timestamp", DataType::Int64, true),
    ])
}

impl ColumnarStore {
    pub fn new(root: impl Into<PathBuf>, harness: impl Into<String>) -> Self {
        Self {
            root: root.into(),
            harness: harness.into(),
        }
    }

    /// The deterministic artifact address: a rebuild lands exactly on its
    /// predecessor (law 2).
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

    /// Law 2: the intermediate is valid iff the artifact exists and the
    /// source clock is covered by the write clock
    /// (`source_max <= written_at`). Anything else is absent.
    pub fn is_valid(&self, session_id: &str, source_max: u64) -> bool {
        let Ok(meta) = fs::read(self.meta_path(session_id)) else {
            return false;
        };
        let Ok(meta) = serde_json::from_slice::<ArtifactMeta>(&meta) else {
            return false;
        };
        self.artifact_path(session_id).is_file()
            && IntermediateClock::new(source_max, meta.written_at).is_valid()
    }

    /// Materialize the per-harness parquet for one session (laws 6-7). A
    /// still-valid artifact is reused untouched; otherwise the session is
    /// rebuilt WHOLE — delete-then-write at the deterministic address,
    /// temp file + atomic rename for both artifact and metadata, never an
    /// incremental patch.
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
        // A rebuild lands exactly on its predecessor via rename, which
        // atomically replaces — so the old artifact is NEVER deleted first:
        // a concurrent reader always sees one whole build, never a missing
        // file. The temp names are unique per writer, so two concurrent
        // rebuilds cannot corrupt each other's temp file.
        let unique = format!(
            "{}.{}",
            std::process::id(),
            TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let tmp_path = path.with_extension(format!("parquet.{unique}.tmp"));
        let tmp_meta = meta_path.with_extension(format!("json.{unique}.tmp"));

        let schema = Arc::new(intermediate_schema());
        let keys = StringArray::from_iter_values(records.iter().map(|r| r.record_key.as_str()));
        let roles = StringArray::from_iter_values(records.iter().map(|r| r.role.as_str()));
        let timestamps = Int64Array::from(records.iter().map(|r| r.timestamp).collect::<Vec<_>>());
        let columns: Vec<ArrayRef> = vec![Arc::new(keys), Arc::new(roles), Arc::new(timestamps)];
        let batch =
            RecordBatch::try_new(schema.clone(), columns).context("build intermediate batch")?;
        let file = File::create(&tmp_path).context("create parquet temporary")?;
        let mut writer = ArrowWriter::try_new(file, schema, None).context("open parquet writer")?;
        writer.write(&batch).context("write parquet batch")?;
        writer.close().context("close parquet writer")?;
        // Atomic publish: the artifact appears whole or not at all.
        fs::rename(&tmp_path, &path).context("publish parquet intermediate")?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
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

    /// Law 7 read-back: read the record columns straight off the parquet —
    /// the default query route off the intermediate.
    pub fn read_records(&self, session_id: &str) -> Result<Vec<MaterializedRecord>> {
        let path = self.artifact_path(session_id);
        let file = File::open(&path)
            .with_context(|| format!("open parquet intermediate {}", path.display()))?;
        let builder =
            ParquetRecordBatchReaderBuilder::try_new(file).context("open parquet reader")?;
        let mut records = Vec::new();
        for batch in builder.build().context("build parquet record reader")? {
            let batch = batch.context("read parquet batch")?;
            let keys = batch
                .column(0)
                .as_any()
                .downcast_ref::<StringArray>()
                .context("record_key column")?;
            let roles = batch
                .column(1)
                .as_any()
                .downcast_ref::<StringArray>()
                .context("role column")?;
            let timestamps = batch
                .column(2)
                .as_any()
                .downcast_ref::<Int64Array>()
                .context("timestamp column")?;
            for i in 0..batch.num_rows() {
                records.push(MaterializedRecord {
                    record_key: keys.value(i).to_string(),
                    role: roles.value(i).to_string(),
                    timestamp: if timestamps.is_null(i) {
                        None
                    } else {
                        Some(timestamps.value(i))
                    },
                });
            }
        }
        Ok(records)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

/// The result of one end-to-end read-through pass over a session.
#[derive(Clone, Debug)]
pub struct ReadThrough {
    /// The canonical session id the live map resolved (law 1).
    pub session_id: String,
    /// The law-2 source clock the artifact was validated against.
    pub source_max: u64,
    /// The per-harness parquet artifact that backs this read (laws 6-7).
    pub artifact: PathBuf,
    /// Whether this call rebuilt the intermediate (false = fresh, reused).
    pub rebuilt: bool,
    /// The record stream read back off the parquet (law 7).
    pub records: Vec<MaterializedRecord>,
}

/// The read pipeline: law 1's live session map plus the law 2/6/7
/// read-through, bound to one harness adapter. The session map is read off
/// the harness store on EVERY call — this struct caches nothing.
pub struct ReadPipeline<'a> {
    adapter: &'a dyn RolloutAdapter,
    scope: SessionMapScope,
}

impl<'a> ReadPipeline<'a> {
    pub fn new(adapter: &'a dyn RolloutAdapter) -> Self {
        Self {
            adapter,
            scope: SessionMapScope::default(),
        }
    }

    pub fn with_scope(adapter: &'a dyn RolloutAdapter, scope: SessionMapScope) -> Self {
        Self { adapter, scope }
    }

    pub fn adapter(&self) -> &'a dyn RolloutAdapter {
        self.adapter
    }

    /// Law 1: the live session map, read off the harness store at call time —
    /// never cached. Each row carries the session's source clock (the store's
    /// own stamp when the harness answers one, else the map's last-modified).
    pub fn sessions(&self) -> Vec<LiveSession> {
        self.adapter
            .session_map(&self.scope)
            .into_iter()
            .map(|entry| {
                let stamp = self
                    .adapter
                    .payload_stamp(&entry.canonical_id)
                    .or(entry.last_modified);
                LiveSession {
                    id: entry.canonical_id,
                    source_mtime: stamp.unwrap_or_default().max(0) as u64,
                }
            })
            .collect()
    }

    /// The law-2 source clock of one session: the store's own last-touched
    /// stamp (file mtime, or max timestamp in the database).
    pub fn source_max(&self, session_id: &str) -> u64 {
        self.adapter
            .payload_stamp(session_id)
            .map(|t| t.max(0) as u64)
            .unwrap_or(0)
    }

    /// Resolve a session selector against the live map: empty selects the
    /// most recent session of the live map; a partial id takes the same
    /// store-side resolution the listings apply.
    pub fn resolve(&self, session_id: &str) -> Result<String, String> {
        let sessions = self.sessions();
        if sessions.is_empty() {
            return Err("No sessions found".to_string());
        }
        if session_id.is_empty() {
            return Ok(sessions[0].id.clone());
        }
        let canonical = crate::harness::canonical_session_id(self.adapter, session_id);
        if canonical.is_empty() {
            return Err("No sessions found".to_string());
        }
        Ok(canonical)
    }

    /// One end-to-end read-through pass: resolve against the live session map
    /// (law 1), take the source clock, reuse the per-harness parquet when the
    /// clock check passes and rebuild it whole when it does not (law 2,
    /// laws 6-7), then read the record columns back off the parquet (law 7).
    pub fn read_through(&self, session_id: &str) -> Result<ReadThrough, String> {
        let canonical = self.resolve(session_id)?;
        let source_max = self.source_max(&canonical);
        let store = ColumnarStore::new(self.adapter.intermediate_root(), self.adapter.name());
        let rebuilt = !store.is_valid(&canonical, source_max);
        if rebuilt {
            let refs = self.adapter.record_stream(&canonical)?;
            let rows = refs
                .iter()
                .map(MaterializedRecord::from)
                .collect::<Vec<_>>();
            store
                .materialize(&canonical, source_max, &rows)
                .map_err(|err| format!("materialize {canonical}: {err:#}"))?;
        }
        let records = store
            .read_records(&canonical)
            .map_err(|err| format!("read intermediate {canonical}: {err:#}"))?;
        let artifact = store.artifact_path(&canonical);
        Ok(ReadThrough {
            session_id: canonical,
            source_max,
            artifact,
            rebuilt,
            records,
        })
    }
}
