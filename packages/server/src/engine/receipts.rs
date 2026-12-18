//! Request receipts make a retried command return its first result instead of repeating it.

use super::{Fault, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};
use uuid::Uuid;

/// Returns the stored result for `key`, or rejects a key reused with a different intent.
pub(super) fn prior<T: DeserializeOwned>(
    db: &Connection,
    key: Uuid,
    intent: &str,
) -> Result<Option<T>> {
    if let Some((original, reply)) = db
        .query_row(
            "SELECT intent,reply FROM receipts WHERE id=?1",
            [key.to_string()],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?
    {
        if original != intent {
            return Err(Fault::Conflict("Request ID reused with different input"));
        }
        return Ok(Some(serde_json::from_str(&reply)?));
    }
    Ok(None)
}

/// Stores the result for `key` in the same transaction as the effect it describes.
pub(super) fn receipt(
    db: &Connection,
    key: Uuid,
    intent: &str,
    result: &impl Serialize,
) -> Result<()> {
    db.execute(
        "INSERT INTO receipts VALUES(?1,?2,?3)",
        params![key.to_string(), intent, serde_json::to_string(result)?],
    )?;
    Ok(())
}
