# Data model laws and read pipeline

Issue #89 defines the only architecture implemented by total-recall. The
read path is a per-harness, read-through pipeline over live session metadata;
it is not a collection of durable search or profile caches.

## The seven laws

0. **Bounded output.** Every response is bounded by its byte and record caps.
   A clipped response preserves context with an explicit pointer to the next
   page or to the complete overflow representation.
1. **Live session metadata.** Session identity, scope, and source metadata are
   resolved from the harness on every read. No cached listing is authoritative.
2. **Validity by source clock.** A materialized intermediate is valid only
   when the source maximum timestamp/mtime is no newer than its write time.
   Missing or stale intermediates are absent. Rebuilds are deterministic and
   replace the previous artifact only after a complete write.
3. **Pointers on every clip.** A clipped record carries a pointer. Use
   `file://` for an overflow file and `sid://<session-id>?record=<record-id>`
   for a record-level continuation. The grammar, the append-only JSONL
   assumption behind the line-number key, the SQLite part-key decision, and the
   emitted-copied-resolved ownership rule are specified in
   [the read pipeline's pointer proof slice](read-pipeline.md#pointer-proof-slice).
4. **Textual transport.** MCP and CLI outputs are textual and use the standard
   encoding crate; callers never need to decode an implementation-specific
   binary envelope.
5. **Independent schemas.** Each output has a schema for its own component.
   Components do not share a grand response object or hidden coupling.
6. **Columnar intermediates.** Read-through intermediates use an off-the-shelf
   compressed columnar format (Arrow/Parquet), with source metadata sufficient
   to apply Law 2.
7. **Harness-local specialization.** Each harness owns its intermediate and
   reader specialization, co-located with its adapter. There is no unified
   cross-harness parquet or cache protocol.

## Read pipeline

1. Resolve the invocation scope and obtain the live session map.
2. Check each selected source clock against its harness-local intermediate.
3. Materialize missing/stale sessions with a deterministic full rebuild.
4. Run the specialized columnar query for the component being read.
5. Apply caps and attach record/file pointers before rendering.
6. Render the component's textual schema and consume it in the caller.

The old Tantivy shadow indexes, profile-cache freshness heuristic, summary
ledger, listing markers, comma-separated JSON arrays, and pointerless clamps
are not part of this design.
