//! Bounded extraction: the shared paging/normalization primitives. The
//! per-window math is [`window`] (offset omitted = the most recent `limit`
//! records — the tail), and the response caps normalize through
//! [`normalize_max_bytes`]/[`normalize_max_record_bytes`]. The text output
//! path (laws 4-5) caps via `crate::report_cap::cap_text`; per-record clips
//! carry their `sid://` pointer in `crate::output`.

/// Default number of records returned when the caller gives no explicit bound.
pub const DEFAULT_RECORD_LIMIT: usize = 100;
/// Upper bound on `limit`; requests above it are rejected.
pub const MAX_RECORD_LIMIT: usize = 1000;
/// Hard byte ceiling on the payload. ~2x headroom under the observed >16 MiB
/// client failure (pretty JSON + JSON-RPC framing inflate).
pub const DEFAULT_MAX_BYTES: usize = 8 * 1024 * 1024;
/// The ceiling `max_bytes` is clamped to; never "unbounded" on the MCP side.
pub const MAX_BYTES_CEILING: usize = DEFAULT_MAX_BYTES;
/// Per-record clamp for `content`/`thinking`, guarding a pathological
/// multi-MiB single record. 0 = no clamp.
pub const DEFAULT_MAX_RECORD_BYTES: usize = 256 * 1024;

/// Normalize a requested `limit` against the defaults. `0` = default.
/// Errors when the request exceeds `MAX_RECORD_LIMIT`.
pub fn normalize_limit(limit: usize) -> Result<usize, String> {
    if limit == 0 {
        return Ok(DEFAULT_RECORD_LIMIT);
    }
    if limit > MAX_RECORD_LIMIT {
        return Err(format!(
            "limit {} exceeds the maximum {}; use offset/limit to page",
            limit, MAX_RECORD_LIMIT
        ));
    }
    Ok(limit)
}

/// Normalize a requested `max_bytes`. `0` = default ceiling; anything larger
/// is clamped to the ceiling.
pub fn normalize_max_bytes(max_bytes: usize) -> usize {
    if max_bytes == 0 || max_bytes > MAX_BYTES_CEILING {
        MAX_BYTES_CEILING
    } else {
        max_bytes
    }
}

/// Normalize a per-record clamp. `0` = no clamp (usize::MAX sentinel).
pub fn normalize_max_record_bytes(max_record_bytes: usize) -> usize {
    if max_record_bytes == 0 {
        usize::MAX
    } else {
        max_record_bytes
    }
}

/// Select the `[start, end)` window into `total` records.
/// `offset = None` selects the most-recent `limit` (a tail window);
/// `offset = Some(k)` selects records `k .. k+limit` (an index-range walk).
/// Returns `(start, end)` with `end` exclusive, clamped to `total`.
pub fn window(total: usize, offset: Option<usize>, limit: usize) -> (usize, usize) {
    match offset {
        None => {
            let start = total.saturating_sub(limit);
            (start, total)
        }
        Some(k) => {
            let start = k.min(total);
            let end = start.saturating_add(limit).min(total);
            (start, end)
        }
    }
}
