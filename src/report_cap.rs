//! Flood control for tool responses — law 0's text path (laws 3-5).
//!
//! Every tool's primary output is TEXT (law 5: each tool picks its own
//! textual format; law 4: the MCP modality JSON-escapes it via the standard
//! crate). [`cap_text`] caps it: under `max_bytes` the text is returned
//! untouched; over it the WHOLE text is published to a private overflow file
//! under the user's temp directory and the return is cut at a line boundary
//! with an EOF marker carrying the `file://` pointer to the whole (law 3) and
//! the `next_offset` continuation line. Publication is FAIL-CLOSED: a write
//! failure is an error, never a marker pointing at a missing file.
//!
//! The line histogram comes from the vendored `scripts/line_histogram.awk`
//! (embedded at compile time), invoked with a direct `awk -f` spawn — the
//! script's shebang is never relied on. [`line_histogram`] exposes the same
//! runner as an MCP tool, the paging companion for overflow files.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The default flood-control window: 16 KiB, a small-model-sensible size.
pub const DEFAULT_MAX_BYTES: usize = 16_384;

/// Overflow files older than this are pruned on every capped call.
pub const PRUNE_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// The vendored `scripts/line_histogram.awk`, embedded at compile time.
const LINE_HISTOGRAM_AWK: &str = include_str!("../scripts/line_histogram.awk");

/// The temp-directory root holding overflow files: `$TMPDIR/total-recall/`.
pub fn temp_root() -> PathBuf {
    std::env::temp_dir().join("total-recall")
}

/// Remove overflow report files (`.md`) and streamed JSONL overflow files
/// (`.jsonl`) older than `cutoff` from [`temp_root`]. The vendored awk script
/// is never pruned. Trivial by design: no manifest, no locks — a sweep per
/// capped call.
pub fn prune_older_than(cutoff: SystemTime) {
    prune_older_than_in(&temp_root(), cutoff);
}

/// [`prune_older_than`] against an explicit root.
///
/// The sweep is split out so its two halves — an older-than-cutoff report goes,
/// the vendored script never does — can be asserted against a directory the
/// caller owns. Pruning the shared [`temp_root`] with a cutoff in the future is
/// how a test proves the second half, and it deletes every report every other
/// caller in the process has just written, including one that is mid-flight
/// into its own histogram.
pub fn prune_older_than_in(root: &Path, cutoff: SystemTime) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        // Overflow files are plain-text reports (`.txt`; legacy `.md`/`.jsonl`
        // from older builds) pruned on the same policy; anything else — in
        // particular the vendored awk script — is left alone.
        if path
            .extension()
            .is_none_or(|e| e != "md" && e != "jsonl" && e != "txt")
        {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        // ctime is not exposed portably by std; the creation time is the
        // honest reading of "how long has this file existed", with mtime as
        // the fallback.
        let age_marker = meta
            .created()
            .unwrap_or_else(|_| meta.modified().unwrap_or(SystemTime::now()));
        if age_marker < cutoff {
            let _ = fs::remove_file(&path);
        }
    }
}

/// Staging serial for [`stage_awk_script`]: the staging file names must not
/// collide between threads or processes staging the script at the same moment.
static STAGING_SERIAL: AtomicU64 = AtomicU64::new(0);

/// Stage the embedded awk script for `awk -f` and return its path. The
/// shebang in the script is never executed; a direct spawn of `awk` is.
///
/// The staging file is UNIQUE per call — no other thread, process, or
/// histogram invocation ever names it — so `awk -f` can only ever see the
/// whole completed script. Shared published names (plain or versioned) are
/// not robust: on Windows a rename over a file a concurrent `awk -f` holds
/// open hits sharing-violation territory, and any reader racing the very
/// first publication can observe a partial file — the symptom being a
/// histogram call that returns no histogram (the overflow marker silently
/// losing the bucket distribution it exists to carry). The caller removes
/// the file after the `awk` run; the temp-root pruning sweeps abandoned
/// stagings too.
fn stage_awk_script() -> PathBuf {
    let _ = fs::create_dir_all(temp_root());
    let staging = temp_root().join(format!(
        ".line_histogram.awk.{}.{}",
        std::process::id(),
        STAGING_SERIAL.fetch_add(1, Ordering::Relaxed)
    ));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let staged = opts.open(&staging).and_then(|mut f| {
        use std::io::Write;
        f.write_all(LINE_HISTOGRAM_AWK.as_bytes())
    });
    if staged.is_err() {
        // Nothing usable was staged; the caller's awk spawn will fail with
        // its own error naming the missing file, the house error form.
        return staging;
    }
    staging
}

/// Run the vendored `line_histogram.awk` over `file`.
///
/// `mode` selects the awk modes: `histogram` (default) profiles the file by
/// line-size distribution; `extract` returns the line at `line`, or the
/// inclusive range `start`..=`end`. A direct `awk -f <script> <file>` spawn
/// — no shell, no shebang reliance.
pub fn line_histogram(
    file: &Path,
    mode: Option<&str>,
    line: Option<u64>,
    start: Option<u64>,
    end: Option<u64>,
) -> Result<String, String> {
    if !file.is_file() {
        return Err(format!("no file at {}: cannot histogram", file.display()));
    }
    let script = stage_awk_script();
    let mut cmd = Command::new("awk");
    cmd.arg("-f").arg(&script);
    if let Some(mode) = mode {
        cmd.arg(format!("-vmode={mode}"));
    }
    if let Some(line) = line {
        cmd.arg(format!("-vline={line}"));
    }
    if let Some(start) = start {
        cmd.arg(format!("-vstart={start}"));
    }
    if let Some(end) = end {
        cmd.arg(format!("-vend={end}"));
    }
    cmd.arg(file);
    let output = match cmd.output() {
        Ok(output) => output,
        Err(_) => return rust_line_histogram(file, mode, line, start, end),
    };
    let _ = fs::remove_file(&script);
    if !output.status.success() {
        return Err(format!(
            "line_histogram.awk failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

/// Portable fallback for hosts that do not ship an `awk` executable (notably
/// Windows). Keep the same output shape as the vendored script so overflow
/// markers and the MCP paging tool remain useful without an extra runtime.
fn rust_line_histogram(
    file: &Path,
    mode: Option<&str>,
    line: Option<u64>,
    start: Option<u64>,
    end: Option<u64>,
) -> Result<String, String> {
    let content =
        fs::read_to_string(file).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    let lines: Vec<&str> = content.lines().collect();

    if mode == Some("extract") {
        if let Some(line) = line {
            let index = line.checked_sub(1).and_then(|n| usize::try_from(n).ok());
            return index
                .and_then(|i| lines.get(i).copied())
                .map(|text| format!("{text}\n"))
                .ok_or_else(|| format!("line {line} out of range (1-{})", lines.len()));
        }
        if let (Some(start), Some(end)) = (start, end) {
            if start > end {
                return Err(format!("start {start} > end {end}"));
            }
            let first = start.saturating_sub(1) as usize;
            let last = end.min(lines.len() as u64) as usize;
            if first >= last {
                return Err(format!("start {start} > end {end}"));
            }
            return Ok(lines[first..last].join("\n") + "\n");
        }
        return Err("extract mode requires line or start and end".to_string());
    }

    let total_lines = lines.len();
    let sizes: Vec<usize> = lines.iter().map(|line| line.chars().count()).collect();
    let total_bytes: usize = sizes.iter().sum();
    let num_buckets = total_lines.min(10);
    let bucket_size = if total_lines <= 10 {
        1
    } else {
        total_lines / 10
    };
    let mut buckets = [0usize; 10];
    for (index, size) in sizes.iter().enumerate() {
        let bucket = if total_lines <= 10 {
            index
        } else {
            (index / bucket_size).min(9)
        };
        buckets[bucket] += size;
    }
    let max_bytes = buckets[..num_buckets].iter().copied().max().unwrap_or(0);
    let mut out = format!(
        "File: {}\nTotal bytes: {total_bytes}\nTotal lines: {total_lines}\n\nBucket Distribution:\n\n",
        file.display()
    );
    if total_lines == 0 {
        out.push_str("Empty file\n");
        return Ok(out);
    }
    out.push_str("Line Range      | Bytes        | Distribution\n");
    out.push_str("─────────────────┼──────────────┼──────────────────────────────────────────\n");
    for (bucket, bucket_bytes) in buckets.iter().enumerate() {
        let (first, last) = if total_lines <= 10 {
            if bucket < total_lines {
                (bucket + 1, bucket + 1)
            } else {
                (0, 0)
            }
        } else {
            let first = bucket * bucket_size + 1;
            (
                first,
                if bucket == 9 {
                    total_lines
                } else {
                    (bucket + 1) * bucket_size
                },
            )
        };
        let range = if first == 0 {
            "      -".to_string()
        } else if first == last {
            format!("{first:>7}")
        } else {
            format!("{first}-{last}")
        };
        let bar_len = bucket_bytes
            .saturating_mul(40)
            .checked_div(max_bytes)
            .unwrap_or(0);
        out.push_str(&format!(
            "{range:<15} | {:>12} | {}\n",
            bucket_bytes,
            "█".repeat(bar_len)
        ));
    }
    out.push_str("─────────────────┼──────────────┼──────────────────────────────────────────\n");
    Ok(out)
}

/// Per-process sequence for overflow filenames: two overflowing calls in the
/// same millisecond must never clobber each other's file. The scratch-helper
/// race taught this class of collision once already — a name keyed on time
/// alone collides; pid separates processes, the counter separates calls.
static OVERFLOW_SEQ: AtomicU64 = AtomicU64::new(0);

pub fn overflow_file(tool: &str, scope: &str, ext: &str) -> PathBuf {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let seq = OVERFLOW_SEQ.fetch_add(1, Ordering::Relaxed);
    let clean_tool = tool.replace(['/', ' '], "_");
    let clean_scope = if scope.is_empty() {
        "all".to_string()
    } else {
        scope.replace(['/', ' '], "_")
    };
    let pid = std::process::id();
    temp_root().join(format!(
        "{clean_tool}_{clean_scope}_{millis}_{pid}_{seq}.{ext}"
    ))
}

/// The law-0 text cap (laws 3-5): every tool's primary output is TEXT. Under
/// `max_bytes` the content is returned untouched. Over it, the WHOLE content
/// is published to a private overflow file (mode 600, temp file + atomic
/// rename) and the return is the content cut at a line boundary, followed by
/// the EOF marker carrying:
///
/// - `full_report: file://<path>` — law 3: a truncation without a pointer is
///   illegal, and the whole is a real file, so the pointer is an ordinary
///   `file://` URL that resolves;
/// - `next_offset: K` — the paging/continuation contract (#149): the 1-based
///   line in the full report where continuation resumes (the first line NOT
///   returned); pass it to the line_histogram tool's `mode=extract` as
///   `start`;
/// - the byte/line counts and the prune policy.
///
/// FAIL-CLOSED (#148): if the overflow file cannot be created, written, or
/// published, the call returns `Err` — the response never points at a
/// missing or partial "complete" file. Every capped call first prunes
/// overflow files older than 24 hours.
pub fn cap_text(
    tool: &str,
    scope: &str,
    content: String,
    max_bytes: usize,
) -> Result<String, String> {
    cap_text_at(tool, scope, content, max_bytes, &temp_root())
}

/// [`cap_text`] against an explicit overflow root (the tests' seam).
pub fn cap_text_at(
    tool: &str,
    scope: &str,
    content: String,
    max_bytes: usize,
    root: &Path,
) -> Result<String, String> {
    prune_older_than_in(
        root,
        SystemTime::now()
            .checked_sub(PRUNE_AFTER)
            .unwrap_or(SystemTime::UNIX_EPOCH),
    );
    let total = content.len();
    if total <= max_bytes {
        return Ok(content);
    }

    let path = overflow_file_at(root, tool, scope, "txt");
    // Publish fail-closed: write a unique temp file, flush, rename into place.
    // Any failure is an error, never a marker.
    let tmp = path.with_extension(format!("txt.{}.tmp", std::process::id()));
    let publish = (|| -> std::io::Result<()> {
        fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        {
            use std::io::Write;
            f.write_all(content.as_bytes())?;
            f.flush()?;
        }
        fs::rename(&tmp, &path)?;
        Ok(())
    })();
    if let Err(e) = publish {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "overflow publication failed for {tool}: {e} — the full report was NOT written, so no pointer is emitted"
        ));
    }
    let total_lines = content.lines().count();

    // Cut at a line boundary at or under the cap, never mid-UTF-8.
    let mut cut = max_bytes.min(total);
    while cut > 0 && (content.as_bytes()[cut - 1] != b'\n' || !content.is_char_boundary(cut)) {
        cut -= 1;
    }
    if cut == 0 {
        cut = max_bytes.min(total);
        while cut > 0 && !content.is_char_boundary(cut) {
            cut -= 1;
        }
    }
    let head = content[..cut].to_string();
    let returned = head.len();
    let head_lines = head.lines().count();
    let next_offset = head_lines + 1; // first full-report line NOT returned

    Ok(format!(
        "{head}--- [EOF-TRUNCATED] ---\ntool: {tool}\nreturned_bytes: {returned}\ntotal_bytes: {total}\ntotal_lines: {total_lines}\nfull_report: file://{}\nnext_offset: {next_offset}\nnote: overflow files older than 24 hours are pruned on every capped call; continue from full_report line {next_offset} (line_histogram mode=extract start={next_offset})\n",
        path.display()
    ))
}

/// [`overflow_file`] against an explicit root (the tests' seam).
/// Filename-safe form of a scope: every character outside `[A-Za-z0-9._-]` is
/// replaced with `_`, and the result is bounded so a long scope (a Windows
/// path, a deep repo path) cannot push the overflow file past the platform's
/// path limit. `:` and `\` matter most: a Windows drive path used verbatim as a
/// filename is `os error 123` (ERROR_INVALID_NAME), which took the whole
/// overflow path down on win32.
fn filename_safe_scope(scope: &str) -> String {
    const MAX_SCOPE_CHARS: usize = 80;
    let mut out: String = scope
        .chars()
        .take(MAX_SCOPE_CHARS)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    // A name of all dots is not a writable file name on Windows either.
    if out.is_empty() || out.chars().all(|c| c == '.') {
        out = "all".to_string();
    }
    out
}

pub fn overflow_file_at(root: &Path, tool: &str, scope: &str, ext: &str) -> PathBuf {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let seq = OVERFLOW_SEQ.fetch_add(1, Ordering::Relaxed);
    let clean_tool = tool.replace(['/', ' '], "_");
    let clean_scope = if scope.is_empty() {
        "all".to_string()
    } else {
        filename_safe_scope(scope)
    };
    let pid = std::process::id();
    root.join(format!(
        "{clean_tool}_{clean_scope}_{millis}_{pid}_{seq}.{ext}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scope that is a Windows path must never reach the filename verbatim:
    /// `:` and `\` are ERROR_INVALID_NAME on win32 (os error 123), which took
    /// the whole overflow path down for `line_histogram` on Windows CI.
    #[test]
    fn a_windows_path_scope_produces_a_writable_filename() {
        let path = overflow_file_at(
            Path::new("/tmp/x"),
            "line_histogram",
            r"C:\Users\me\AppData\Local\Temp\total-recall\list_abc_123.txt",
            "txt",
        );
        let name = path.file_name().unwrap().to_str().unwrap();
        assert!(!name.contains(':'), "no drive colon: {name}");
        assert!(!name.contains('\\'), "no backslash: {name}");
        assert!(!name.contains('/'), "no forward slash: {name}");
        // It is still recognisably the tool's overflow file.
        assert!(name.starts_with("line_histogram_"), "{name}");
    }

    /// A long scope is bounded: a deep path must not push the overflow file
    /// past the platform path limit.
    #[test]
    fn a_long_scope_is_bounded() {
        let long = "a".repeat(500);
        let path = overflow_file_at(Path::new("/tmp/x"), "search", &long, "txt");
        let name = path.file_name().unwrap().to_str().unwrap();
        assert!(name.len() < 120, "bounded name, got {} chars", name.len());
    }

    /// A scope of only dots is not a writable Windows name; it falls back.
    #[test]
    fn a_dot_only_scope_falls_back_to_all() {
        let path = overflow_file_at(Path::new("/tmp/x"), "list", "...", "txt");
        let name = path.file_name().unwrap().to_str().unwrap();
        assert!(name.contains("_all_"), "{name}");
    }
}
