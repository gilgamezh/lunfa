//! The app database's key never reaches the logs, even with every target at TRACE.
//!
//! Its own test binary, because it installs a global tracing subscriber: sqlx logs from
//! its connection worker thread, which a thread-local subscriber would not see.

use std::io::Write;
use std::sync::{Arc, Mutex, PoisonError};

use lunfa_core::db::{APP_DB_FILE, AppDb, DbKey};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn opening_the_database_logs_no_key() {
    let captured = Captured::default();
    let writer = captured.clone();
    tracing::subscriber::set_global_default(
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writer.clone())
            .with_ansi(false)
            .finish(),
    )
    .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let logs = || String::from_utf8_lossy(&captured.0.lock().unwrap()).into_owned();

    // First show that this capture sees sqlx's statement logs, from its worker thread, so
    // the check below has teeth: an ordinary connection logs what it runs.
    let plain = SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(dir.path().join("plain.sqlite"))
            .create_if_missing(true),
    )
    .await
    .unwrap();
    sqlx::query("SELECT 'capture-check'")
        .execute(&plain)
        .await
        .unwrap();
    plain.close().await;
    assert!(
        logs().contains("capture-check"),
        "sqlx logs were not captured"
    );

    let db = AppDb::open(
        &dir.path().join(APP_DB_FILE),
        &DbKey::from_bytes([0xab; 32]),
    )
    .await
    .unwrap();
    db.close().await;

    let logs = logs();
    for needle in ["ABABABABABABABAB", "ababababababab", "PRAGMA key"] {
        assert!(!logs.contains(needle), "the logs show {needle:?}");
    }
}
