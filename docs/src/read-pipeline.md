# Read pipeline and data-model laws

Issue [#89](https://github.com/prompt-cult/total-recall/issues/89) is the
controlling design for new read-path work. It replaces bespoke cache
freshness rules with a live session map and per-harness, read-through
intermediates.

## Laws

0. **Conserve context.** Every response is bounded by rows, bytes, and per-
   value caps. A clip reports that it clipped and carries a pointer to the
   complete fact.
1. **The session map is live.** Session identity, store location, and start/end
   times are read from the harness store on every invocation; they are not
   cached.
2. **Freshness is a clock check.** An intermediate is valid only when its
   written time is at least the source session's last-modification time.
   Missing or stale intermediates are rebuilt in full at deterministic paths.
3. **Every clip has a pointer.** No truncation is silent or pointerless.
4. **Outputs are text.** MCP is transport encoding, not a data-model layer;
   each tool emits a readable textual format and may point to overflow text.
5. **Outputs are independent.** Tools choose the clearest textual shape for
   their purpose; there is no grand unified output schema.
6. **Intermediates are columnar.** Fit-for-purpose Arrow/Parquet libraries
   provide compression, projection, and predicate pushdown; the project does
   not build a second columnar engine.
7. **Specialise per harness.** Each harness keeps its intermediate beside its
   own store and chooses the mechanically sympathetic read path. Missing
   affordances are correct absence, not a failed attempt at parity.

## Pipeline

1. Resolve the requested sessions, repository, and date window from live
   harness metadata.
2. Compare each source session clock with its intermediate's written time.
3. Materialise missing or stale sessions with a full deterministic replace.
4. Query the harness-specific intermediate or store path.
5. Apply row, byte, and value caps; emit a pointer for every clipped value.
6. Render the tool's textual output and let MCP encode it.

## Pointer proof slice

The first vertical slice uses the fixed grammar:

```text
sid://<session-id>?record=<record-id>
```

This session-URI spelling is the one grammar; the pointer spec's original
`llm://<store>?sid=…&record=…` spelling is superseded and must not be emitted
or parsed. The backend is never encoded in the pointer — the session id sits
in the authority slot and the driver resolves the store.

The pointer is a query, not a connection. The agent copies a pointer emitted
by total-recall and hands it back; it never constructs a path or opens a
backend. JSONL backends use an append-only line number as `record`: rollouts
are append-only, and that is a contract, not an accident — a rewrite that
renumbers lines breaks the key. The OpenCode SQLite backend uses the **part
key**, not the message key, because a message can contain multiple parts and
only the part key identifies the exact elided value.

The core adapter exposes one resolver boundary. The OpenCode proof resolver
looks up `(session id, part id)` and returns the exact JSON part. Its fixture
test asserts identity of the elided tool part, not merely that a query
succeeded.
