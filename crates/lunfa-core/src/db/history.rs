//! A Link & Sync transfer kept until its import commits (#31): the phone's one-time
//! history key and how far the transfer got, so a quit or a crash resumes it instead of
//! losing the phone's offer (`research/link-and-sync.md`). One per account database.
//!
//! The key never leaves this encrypted file except into the backend's memory, and is
//! never logged: [`PendingHistory`]'s `Debug` hides it and the CDN key.

use std::fmt;

use zeroize::Zeroizing;

use super::{AppDb, DbError};

/// The transfer as far as it got.
pub struct PendingHistory {
    /// The phone's one-time history key: the archive's keys derive from it.
    pub key: Zeroizing<[u8; 32]>,
    /// When the phone offered history, in ms since the Unix epoch.
    pub offered_at_ms: u64,
    /// Where the phone uploaded the archive, once it did: CDN number and key.
    pub location: Option<(u32, String)>,
    /// The encrypted archive is saved next to the database.
    pub downloaded: bool,
    /// Runs started from this row before, this one included.
    pub attempts: u32,
}

impl fmt::Debug for PendingHistory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingHistory")
            .field("offered_at_ms", &self.offered_at_ms)
            .field("uploaded", &self.location.is_some())
            .field("downloaded", &self.downloaded)
            .field("attempts", &self.attempts)
            .finish_non_exhaustive()
    }
}

impl AppDb {
    /// Keeps a new transfer's key, replacing any older transfer (a new link's offer
    /// makes the old one useless).
    ///
    /// # Errors
    ///
    /// [`DbError::Invalid`] if the time does not fit; [`DbError::Sql`] if the database
    /// cannot be written.
    pub async fn save_history_offer(
        &self,
        key: &[u8; 32],
        offered_at_ms: u64,
    ) -> Result<(), DbError> {
        let offered_at =
            i64::try_from(offered_at_ms).map_err(|_| DbError::Invalid("offered_at_ms"))?;
        sqlx::query("INSERT OR REPLACE INTO history_import (id, backup_key, offered_at_ms) VALUES (1, ?, ?)")
            .bind(key.as_slice())
            .bind(offered_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// The transfer not yet imported, if any.
    ///
    /// # Errors
    ///
    /// [`DbError::Sql`] if the database cannot be read, [`DbError::Invalid`] if the row
    /// does not hold what this version wrote.
    pub async fn pending_history(&self) -> Result<Option<PendingHistory>, DbError> {
        type Row = (Vec<u8>, i64, Option<i64>, Option<String>, bool, i64);
        let row: Option<Row> = sqlx::query_as(
            "SELECT backup_key, offered_at_ms, cdn, cdn_key, downloaded, attempts \
             FROM history_import WHERE id = 1",
        )
        .fetch_optional(&self.pool)
        .await?;
        let Some((key, offered_at, cdn, cdn_key, downloaded, attempts)) = row else {
            return Ok(None);
        };
        let key = Zeroizing::new(key);
        let key: [u8; 32] = key
            .as_slice()
            .try_into()
            .map_err(|_| DbError::Invalid("backup_key"))?;
        let location = match (cdn, cdn_key) {
            (Some(cdn), Some(cdn_key)) => Some((
                u32::try_from(cdn).map_err(|_| DbError::Invalid("cdn"))?,
                cdn_key,
            )),
            _ => None,
        };
        Ok(Some(PendingHistory {
            key: Zeroizing::new(key),
            offered_at_ms: u64::try_from(offered_at)
                .map_err(|_| DbError::Invalid("offered_at_ms"))?,
            location,
            downloaded,
            attempts: u32::try_from(attempts).unwrap_or(u32::MAX),
        }))
    }

    /// Notes where the phone uploaded the archive.
    ///
    /// # Errors
    ///
    /// [`DbError::NotFound`] if no transfer is kept; [`DbError::Sql`] if the database
    /// cannot be written.
    pub async fn set_history_location(&self, cdn: u32, cdn_key: &str) -> Result<(), DbError> {
        self.update_history(
            sqlx::query("UPDATE history_import SET cdn = ?, cdn_key = ? WHERE id = 1")
                .bind(i64::from(cdn))
                .bind(cdn_key),
        )
        .await
    }

    /// Notes that the encrypted archive is saved next to the database.
    ///
    /// # Errors
    ///
    /// [`DbError::NotFound`] if no transfer is kept or it has no location yet;
    /// [`DbError::Sql`] if the database cannot be written.
    pub async fn set_history_downloaded(&self) -> Result<(), DbError> {
        self.update_history(sqlx::query(
            "UPDATE history_import SET downloaded = 1 WHERE id = 1 AND cdn IS NOT NULL",
        ))
        .await
    }

    /// Counts one more run of the kept transfer and returns how many there have been.
    ///
    /// # Errors
    ///
    /// [`DbError::NotFound`] if no transfer is kept; [`DbError::Sql`] if the database
    /// cannot be written.
    pub async fn count_history_attempt(&self) -> Result<u32, DbError> {
        let attempts: Option<i64> = sqlx::query_scalar(
            "UPDATE history_import SET attempts = attempts + 1 WHERE id = 1 RETURNING attempts",
        )
        .fetch_optional(&self.pool)
        .await?;
        let attempts = attempts.ok_or(DbError::NotFound("history transfer"))?;
        Ok(u32::try_from(attempts).unwrap_or(u32::MAX))
    }

    /// Forgets the kept transfer and its key: the import committed, or it can't succeed.
    ///
    /// # Errors
    ///
    /// [`DbError::Sql`] if the database cannot be written.
    pub async fn clear_history(&self) -> Result<(), DbError> {
        sqlx::query("DELETE FROM history_import")
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn update_history(
        &self,
        query: sqlx::query::Query<'_, sqlx::Sqlite, sqlx::sqlite::SqliteArguments>,
    ) -> Result<(), DbError> {
        let done = query.execute(&self.pool).await?;
        if done.rows_affected() == 0 {
            return Err(DbError::NotFound("history transfer"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{APP_DB_FILE, DbKey};

    async fn open(dir: &tempfile::TempDir) -> AppDb {
        AppDb::open(&dir.path().join(APP_DB_FILE), &DbKey::from_bytes([7; 32]))
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_transfer_is_kept_step_by_step_until_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let db = open(&dir).await;
        assert!(db.pending_history().await.unwrap().is_none());
        assert!(matches!(
            db.set_history_location(1, "k").await,
            Err(DbError::NotFound(_))
        ));

        db.save_history_offer(&[9; 32], 1_000).await.unwrap();
        let kept = db.pending_history().await.unwrap().unwrap();
        assert_eq!(*kept.key, [9; 32]);
        assert_eq!(kept.offered_at_ms, 1_000);
        assert!(kept.location.is_none());
        assert!(!kept.downloaded);
        assert_eq!(kept.attempts, 0);
        // Not downloaded before the phone said where.
        assert!(matches!(
            db.set_history_downloaded().await,
            Err(DbError::NotFound(_))
        ));

        db.set_history_location(3, "cdn-key").await.unwrap();
        db.set_history_downloaded().await.unwrap();
        assert_eq!(db.count_history_attempt().await.unwrap(), 1);
        assert_eq!(db.count_history_attempt().await.unwrap(), 2);
        let kept = db.pending_history().await.unwrap().unwrap();
        assert_eq!(kept.location, Some((3, "cdn-key".to_owned())));
        assert!(kept.downloaded);
        assert_eq!(kept.attempts, 2);

        // Survives a reopen.
        db.close().await;
        let db = open(&dir).await;
        assert!(db.pending_history().await.unwrap().is_some());

        // A new offer starts over.
        db.save_history_offer(&[1; 32], 2_000).await.unwrap();
        let kept = db.pending_history().await.unwrap().unwrap();
        assert_eq!((kept.offered_at_ms, kept.attempts), (2_000, 0));
        assert!(kept.location.is_none());

        db.clear_history().await.unwrap();
        assert!(db.pending_history().await.unwrap().is_none());
        assert!(matches!(
            db.count_history_attempt().await,
            Err(DbError::NotFound(_))
        ));
        db.close().await;
    }

    #[test]
    fn debug_hides_the_keys() {
        let kept = PendingHistory {
            key: Zeroizing::new([0xab; 32]),
            offered_at_ms: 5,
            location: Some((2, "secret-cdn-key".to_owned())),
            downloaded: false,
            attempts: 1,
        };
        let printed = format!("{kept:?}");
        assert!(!printed.contains("secret-cdn-key"), "{printed}");
        assert!(!printed.contains("171"), "{printed}");
        assert!(printed.contains("uploaded: true"), "{printed}");
    }
}
