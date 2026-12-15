//! Read marks: for each chat, the time of the newest message read in it.
//!
//! presage's store keeps no read state, and Lunfa's own app database (encrypted, with
//! the keyring) comes in M1. Until then the marks live in a small SQLite file next to
//! presage's store, [`MARKS_FILE`], unencrypted like that store is today (Nico,
//! 06/12/2026). It holds chat ids and timestamps only, never text or numbers. In M1 the
//! marks move into the app database.
//!
//! A mark only moves forward: reading an older message never makes newer ones unread.

use std::path::Path;

use lunfa_core::{BackendError, ChatId};
use sqlx::Row as _;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};

/// The marks file inside an account directory.
pub const MARKS_FILE: &str = "read-marks.sqlite";

/// One account's read marks. Cheap to clone: clones share one connection.
#[derive(Debug, Clone)]
pub(crate) struct Marks {
    pool: SqlitePool,
}

impl Marks {
    /// Opens the marks file at `path`, creating it if needed.
    ///
    /// # Errors
    ///
    /// [`BackendError`] if the file cannot be opened or set up.
    pub(crate) async fn open(path: &Path) -> Result<Self, BackendError> {
        let failed =
            |err: sqlx::Error| BackendError::new(format!("could not open the read marks: {err}"));
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .map_err(failed)?;
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS read_marks (\
             chat TEXT PRIMARY KEY NOT NULL, \
             read_up_to INTEGER NOT NULL) STRICT",
        )
        .execute(&pool)
        .await
        .map_err(failed)?;
        Ok(Self { pool })
    }

    /// Closes the connection and waits for it. Call before the process exits: a
    /// connection still closing on sqlx's worker thread races SQLite's exit cleanup.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only tests close marks for now")
    )]
    pub(crate) async fn close(&self) {
        self.pool.close().await;
    }

    /// The time of the newest message read in `chat`; 0 if none was.
    ///
    /// # Errors
    ///
    /// [`BackendError`] if the file cannot be read.
    pub(crate) async fn get(&self, chat: &ChatId) -> Result<u64, BackendError> {
        let row = sqlx::query("SELECT read_up_to FROM read_marks WHERE chat = ?")
            .bind(chat.as_str())
            .fetch_optional(&self.pool)
            .await
            .map_err(|err| BackendError::new(format!("could not read the read marks: {err}")))?;
        Ok(row
            .and_then(|row| row.try_get::<i64, _>(0).ok())
            .and_then(|time| u64::try_from(time).ok())
            .unwrap_or(0))
    }

    /// Moves `chat`'s mark forward to `time`; an older `time` changes nothing. Returns
    /// the mark from before.
    ///
    /// # Errors
    ///
    /// [`BackendError`] if the file cannot be written.
    pub(crate) async fn raise(&self, chat: &ChatId, time: u64) -> Result<u64, BackendError> {
        let before = self.get(chat).await?;
        let time = i64::try_from(time)
            .map_err(|_| BackendError::new("a message time is out of range (a bug)"))?;
        sqlx::query(
            "INSERT INTO read_marks (chat, read_up_to) VALUES (?, ?) \
             ON CONFLICT (chat) DO UPDATE SET read_up_to = max(read_up_to, excluded.read_up_to)",
        )
        .bind(chat.as_str())
        .bind(time)
        .execute(&self.pool)
        .await
        .map_err(|err| BackendError::new(format!("could not save a read mark: {err}")))?;
        Ok(before)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn marks_only_move_forward_and_survive_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(MARKS_FILE);
        let chat = ChatId::try_from("note-to-self").unwrap();
        let other = ChatId::try_from("aci:00000000-0000-4000-8000-000000000001").unwrap();
        rt().block_on(async {
            let marks = Marks::open(&path).await.unwrap();
            assert_eq!(marks.get(&chat).await.unwrap(), 0);
            assert_eq!(marks.raise(&chat, 200).await.unwrap(), 0);
            assert_eq!(marks.raise(&chat, 100).await.unwrap(), 200);
            assert_eq!(marks.get(&chat).await.unwrap(), 200);
            assert_eq!(marks.raise(&chat, 300).await.unwrap(), 200);
            marks.close().await;

            let marks = Marks::open(&path).await.unwrap();
            assert_eq!(marks.get(&chat).await.unwrap(), 300);
            assert_eq!(marks.get(&other).await.unwrap(), 0);
            marks.close().await;
        });
    }
}
