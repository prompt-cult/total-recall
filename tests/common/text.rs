//! Parsers for the slice-4 TEXT output formats (GH #89 laws 3-5). Test-side
//! only: the contract is the text itself, so these parse the delimited
//! blocks, bullets, headers, and the EOF marker back into pieces.

/// One delimited block: `--- #N <kind> ts ---` + body lines until the next
/// block or EOF.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub ordinal: usize,
    pub kind: String,
    pub ts: String,
    pub body: String,
}

/// Parse `--- #N type=… ts=… ---` (entries) or `--- #N [ROLE] ts ---`
/// (messages) blocks. `kind` keeps the raw middle (`type=tool` or `[USER]`).
pub fn blocks(text: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut cur: Option<Block> = None;
    let mut body: Vec<String> = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("--- #") {
            if let Some(c) = cur.take() {
                out.push(Block {
                    body: body.join("\n"),
                    ..c
                });
                body.clear();
            }
            let mut parts = rest.splitn(3, ' ');
            let ordinal = parts.next().and_then(|n| n.parse().ok()).unwrap_or(0);
            let kind = parts.next().unwrap_or("").to_string();
            let ts = parts
                .next()
                .and_then(|t| t.strip_suffix(" ---"))
                .unwrap_or("")
                .to_string();
            cur = Some(Block {
                ordinal,
                kind,
                ts,
                body: String::new(),
            });
        } else if cur.is_some() {
            body.push(line.to_string());
        }
    }
    if let Some(c) = cur.take() {
        out.push(Block {
            body: body.join("\n"),
            ..c
        });
    }
    out
}

/// The header block: everything before the first `## ` section, `- ` bullet,
/// or `--- ` record delimiter.
pub fn header(text: &str) -> String {
    text.lines()
        .take_while(|l| !(l.starts_with("## ") || l.starts_with("- ") || l.starts_with("--- ")))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Bullet lines (`- …`).
pub fn bullets(text: &str) -> Vec<String> {
    text.lines()
        .filter(|l| l.starts_with("- "))
        .map(|l| l.to_string())
        .collect()
}

/// The paging header fields: `(start, end, total, next_offset_text)` from
/// `records {start}..{end} of {total} — next_offset: …`.
pub fn paging(text: &str) -> Option<(usize, usize, usize, String)> {
    let line = text
        .lines()
        .find(|l| l.contains("records ") && l.contains(" of "))?;
    // records 10..15 of 200 — next_offset: 15
    let seg = line.split("records ").nth(1)?;
    let mut it = seg.splitn(2, " of ");
    let range = it.next()?;
    let total: usize = it.next()?.split_whitespace().next()?.parse().ok()?;
    let mut bounds = range.splitn(2, "..");
    let start: usize = bounds.next()?.parse().ok()?;
    let end: usize = bounds.next()?.parse().ok()?;
    let next = line
        .split("next_offset: ")
        .nth(1)
        .unwrap_or("")
        .trim()
        .to_string();
    Some((start, end, total, next))
}

/// The EOF marker fields when present: (head, tool, returned_bytes,
/// total_bytes, total_lines, file_path, next_offset).
pub fn marker(text: &str) -> Option<(String, String, usize, usize, usize, String, usize)> {
    let pos = text.find("--- [EOF-TRUNCATED] ---")?;
    let head = text[..pos].to_string();
    let m = &text[pos..];
    let get = |prefix: &str| -> String {
        m.lines()
            .find(|l| l.starts_with(prefix))
            .map(|l| l.trim_start_matches(prefix).trim().to_string())
            .unwrap_or_default()
    };
    let path = get("full_report: ")
        .trim_start_matches("file://")
        .to_string();
    let next: usize = get("next_offset: ").parse().unwrap_or(0);
    Some((
        head,
        get("tool: "),
        get("returned_bytes: ").parse().unwrap_or(0),
        get("total_bytes: ").parse().unwrap_or(0),
        get("total_lines: ").parse().unwrap_or(0),
        path,
        next,
    ))
}
