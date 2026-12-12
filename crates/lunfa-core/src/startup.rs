//! Opening an account's app database with its key from the OS keyring, the first steps
//! of `SPEC.md`'s startup ("keyring → open database → ..."; #28, #29).
//!
//! [`open_app_db`] holds the account's [`AccountLock`] from reading the key until the
//! database file exists, so two processes starting a new account at once (the app and
//! `lunfa-cli`) cannot each store a key: the second would overwrite the first's in the
//! keyring and leave its database unreadable (review of #72, point 3).

use std::path::Path;

use crate::api::StartupState;
use crate::db::{APP_DB_FILE, AppDb, DbError};
use crate::ids::AccountId;
use crate::secrets::{KeyError, SecretName, SecretStore, app_db_key};
use crate::server::Server;
use crate::storage::{ACCOUNT_LOCK_WAIT, AccountLock, StorageError, account_dir};

/// Where the core finds the app databases at startup, and the keyring holding their
/// keys. Without one (the fake and demo backends), the core opens no database.
#[derive(Debug)]
pub struct StartupPlan<S> {
    /// The servers the accounts belong to; part of each key's name.
    pub server: Server,
    /// The server's data directory, from [`crate::storage::open_server_dir`].
    pub server_dir: std::path::PathBuf,
    /// The keyring.
    pub store: S,
}

/// Why an app database did not open. Never holds a key.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum OpenError {
    /// The account directory or its lock.
    #[error(transparent)]
    Storage(#[from] StorageError),
    /// The keyring.
    #[error(transparent)]
    Key(#[from] KeyError),
    /// The database.
    #[error(transparent)]
    Db(#[from] DbError),
}

/// Opens `account`'s app database, creating it and its key if this is a new account.
///
/// Calls `on_step` with [`StartupState::Keyring`] before asking the keyring and
/// [`StartupState::OpenDatabase`] before opening the file.
///
/// # Errors
///
/// [`OpenError::Storage`] if the directory cannot be used or another process holds its
/// lock past [`ACCOUNT_LOCK_WAIT`]; [`OpenError::Key`] if the keyring times out, fails,
/// or has no key for an existing database; [`OpenError::Db`] if the key does not open
/// the file or the file cannot be opened.
pub async fn open_app_db(
    store: &impl SecretStore,
    server: Server,
    server_dir: &Path,
    account: &AccountId,
    on_step: &mut dyn FnMut(StartupState),
) -> Result<AppDb, OpenError> {
    let dir = account_dir(server_dir, account);
    let lock = AccountLock::acquire(&dir, ACCOUNT_LOCK_WAIT).await?;
    let path = dir.join(APP_DB_FILE);
    let exists = path.try_exists().map_err(|source| StorageError::Io {
        path: path.clone(),
        source,
    })?;
    on_step(StartupState::Keyring);
    let key = app_db_key(store, &SecretName::app_db(server, account), exists).await?;
    on_step(StartupState::OpenDatabase);
    let db = AppDb::open(&path, &key).await?;
    // The file exists now: a second process will find it and read the same key.
    drop(lock);
    Ok(db)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemorySecretStore;

    fn account() -> AccountId {
        AccountId::try_from("acc-1").unwrap()
    }

    #[tokio::test]
    async fn a_new_account_gets_a_database_that_opens_again_with_the_same_key() {
        let root = tempfile::tempdir().unwrap();
        let store = MemorySecretStore::new();
        let mut steps = Vec::new();
        let mut on_step = |s| steps.push(s);
        let db = open_app_db(
            &store,
            Server::Staging,
            root.path(),
            &account(),
            &mut on_step,
        )
        .await
        .unwrap();
        db.close().await;
        assert_eq!(steps, [StartupState::Keyring, StartupState::OpenDatabase]);
        assert!(root.path().join("acc-1").join(APP_DB_FILE).exists());

        let again = open_app_db(
            &store,
            Server::Staging,
            root.path(),
            &account(),
            &mut |_| {},
        )
        .await
        .unwrap();
        assert!(again.schema_version().await.unwrap() > 0);
        again.close().await;
    }

    #[tokio::test]
    async fn an_existing_database_whose_key_is_gone_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let db = open_app_db(
            &MemorySecretStore::new(),
            Server::Staging,
            root.path(),
            &account(),
            &mut |_| {},
        )
        .await
        .unwrap();
        db.close().await;
        let err = open_app_db(
            &MemorySecretStore::new(),
            Server::Staging,
            root.path(),
            &account(),
            &mut |_| {},
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, OpenError::Key(KeyError::Missing(_))),
            "{err:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_is_made_while_another_process_holds_the_account() {
        let root = tempfile::tempdir().unwrap();
        let dir = account_dir(root.path(), &account());
        let _other = AccountLock::try_acquire(&dir).unwrap().unwrap();
        let store = MemorySecretStore::new();
        let err = open_app_db(
            &store,
            Server::Staging,
            root.path(),
            &account(),
            &mut |_| {},
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, OpenError::Storage(StorageError::Busy(_))),
            "{err:?}"
        );
        let name = SecretName::app_db(Server::Staging, &account());
        assert!(store.get(&name).await.unwrap().is_none(), "no key made");
        assert!(!dir.join(APP_DB_FILE).exists(), "no database made");
    }
}
