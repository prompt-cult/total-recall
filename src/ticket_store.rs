//! ticket_store — `transfer_ticket`: novate or adopt a ticket between
//! sessions in the shared ticket store (GH #173).
//!
//! The store is the sqlite DB behind the ticket tools (the service on
//! 127.0.0.1:8099): `ticket` rows are namespaced to their owning session id by
//! `rollout_id`, `ticket_comment` is the append-only comment stream. This
//! module writes exactly what the store's own novate + appendComment write —
//! one transaction: the owner row is re-pointed (owner-gated on the current
//! owner, the namespace key of every ticket mutation) and one comment records
//! the novation as the before/after pair (before owner + ticket, after owner +
//! ticket), stamped with the mover as author. As the reference novate does,
//! the mover is stamped `last_actor`, `observed_session` is COALESCEd with the
//! mover, and `updated_at` is bumped. Nothing else on the ticket changes: the
//! body and the history ride along intact.
//!
//! DB SAFETY: [`transfer_ticket`] takes the store path explicitly and opens it
//! READ_WRITE only (never CREATE — a missing store is an error, never a silent
//! fresh database). [`ticket_db_path`] is the live path with the store's own
//! `TICKET_DB_HOME` test/isolation override; tests pass fixture paths.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

/// A successful novation: the before/after owner pair the comment records.
#[derive(Debug)]
pub struct Novation {
    pub ticket_id: i64,
    pub before_owner: String,
    pub after_owner: String,
    pub comment: String,
}

impl Novation {
    /// The one text line both surfaces print on success.
    pub fn summary(&self) -> String {
        format!(
            "transfer_ticket: ticket {} novated from {} to {}",
            self.ticket_id, self.before_owner, self.after_owner
        )
    }
}

/// The live ticket store's path: `$TICKET_DB_HOME/ticket.db` (the store's own
/// test/isolation override) or `~/.config/opencode/opencode_ticketing/ticket.db`
/// — the shared registry every harness's ticket tools write.
pub fn ticket_db_path() -> PathBuf {
    let root = std::env::var("TICKET_DB_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            std::env::var("HOME")
                .map(PathBuf::from)
                .unwrap_or_default()
                .join(".config")
                .join("opencode")
                .join("opencode_ticketing")
        });
    root.join("ticket.db")
}

/// The novation comment: before owner + ticket and after owner + ticket, both
/// pairs on the record.
fn novation_comment(id: i64, before: &str, after: &str) -> String {
    format!(
        "transfer_ticket novation: before owner={before} ticket={id}; after owner={after} ticket={id}"
    )
}

/// Move ticket `id` to a new owner session id (novate or adopt) and record the
/// novation as one comment naming the before owner + ticket and the after
/// owner + ticket.
///
/// Owner-gated like every ticket mutation: `from_session` must name the
/// ticket's current owner — a mismatch is refused and names the true owner.
/// Refused (and side-effect free) when the target is already the owner, the
/// ticket does not exist, or either session id is empty.
pub fn transfer_ticket(
    db_path: &Path,
    id: i64,
    from_session: &str,
    to_session: &str,
) -> Result<Novation, String> {
    if from_session.is_empty() {
        return Err(
            "transfer_ticket requires 'from_session' (the ticket's current owning session id)"
                .to_string(),
        );
    }
    if to_session.is_empty() {
        return Err("transfer_ticket requires 'to_session' (the target session id)".to_string());
    }
    if to_session == from_session {
        return Err(format!(
            "transfer_ticket refused: ticket {id} already belongs to session \"{from_session}\""
        ));
    }
    // Fail-closed on a missing store: never CREATE a fresh database at the
    // live path (or anywhere a caller mistyped).
    let mut conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|e| {
            format!(
                "transfer_ticket: cannot open the ticket store at {}: {e}",
                db_path.display()
            )
        })?;
    conn.busy_timeout(Duration::from_secs(5)).map_err(|e| {
        format!(
            "transfer_ticket: cannot lock the ticket store at {}: {e}",
            db_path.display()
        )
    })?;
    let owner: Option<String> = conn
        .query_row(
            "SELECT rollout_id FROM ticket WHERE id = ?1 AND deleted = 0",
            params![id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| format!("transfer_ticket: cannot read the ticket store: {e}"))?;
    let owner = match owner {
        Some(owner) => owner,
        None => return Err(format!("transfer_ticket: no ticket with number {id}")),
    };
    if owner != from_session {
        return Err(format!(
            "transfer_ticket refused: ticket {id} belongs to session \"{owner}\", not \"{from_session}\""
        ));
    }
    let comment = novation_comment(id, from_session, to_session);
    let now = crate::rollout::opencode::ms_to_iso8601(crate::rollout::opencode::now_ms());
    let tx = conn
        .transaction()
        .map_err(|e| format!("transfer_ticket: cannot write the ticket store: {e}"))?;
    tx.execute(
        "UPDATE ticket SET rollout_id = ?1, observed_session = COALESCE(observed_session, ?2), last_actor = ?3, updated_at = ?4 WHERE id = ?5 AND deleted = 0",
        params![to_session, from_session, from_session, now, id],
    )
    .map_err(|e| format!("transfer_ticket: cannot write the ticket store: {e}"))?;
    tx.execute(
        "INSERT INTO ticket_comment (ticket_id, created_at, content, author_rollout_id, author_session_id)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, now, comment, from_session, from_session],
    )
    .map_err(|e| format!("transfer_ticket: cannot write the ticket store: {e}"))?;
    tx.commit()
        .map_err(|e| format!("transfer_ticket: cannot write the ticket store: {e}"))?;
    Ok(Novation {
        ticket_id: id,
        before_owner: from_session.to_string(),
        after_owner: to_session.to_string(),
        comment,
    })
}
