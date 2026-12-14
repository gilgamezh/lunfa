//! `lunfa-cli --diagnose`: the startup checks without a UI (`SPEC.md`, "Startup"; #29).
//!
//! Every check has a time limit, says what it found in plain words, and changes nothing:
//! it never makes a key or a database.

use std::fmt;
use std::path::Path;

use crate::db::APP_DB_FILE;
use crate::ids::AccountId;
use crate::secrets::{SecretName, SecretStore, has_app_db_key, unlock};
use crate::server::Server;
use crate::storage::account_dir;

/// What a check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// All good.
    Ok(String),
    /// Startup would fail or hang: what to do about it.
    Fail(String),
}

/// One check and what it found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// What was checked, such as `keyring`.
    pub name: String,
    /// What it found.
    pub outcome: Outcome,
}

impl Check {
    pub(crate) fn ok(name: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            outcome: Outcome::Ok(text.into()),
        }
    }

    pub(crate) fn fail(name: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            outcome: Outcome::Fail(text.into()),
        }
    }

    /// True if the check failed.
    #[must_use]
    pub fn failed(&self) -> bool {
        matches!(self.outcome, Outcome::Fail(_))
    }
}

impl fmt::Display for Check {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.outcome {
            Outcome::Ok(text) => write!(f, "ok    {}: {text}", self.name),
            Outcome::Fail(text) => write!(f, "FAIL  {}: {text}", self.name),
        }
    }
}

/// The keyring checks: the platform's pre-flight (on Linux, Secret Service and its
/// default collection), then unlocking the keyring, then each account's database key.
/// Accounts are the directories in `server_dir`, which may not exist yet. Reading a key may show the keyring's
/// confirmation prompt, as at startup.
pub async fn keyring_checks(
    store: &impl SecretStore,
    server: Server,
    server_dir: &Path,
) -> Vec<Check> {
    let mut checks = store.preflight().await;
    if checks.iter().any(Check::failed) {
        // Unlocking would only wait for a keyring that isn't there.
        return checks;
    }
    match unlock(store).await {
        Ok(()) => checks.push(Check::ok("keyring", "opened and unlocked")),
        Err(err) => {
            checks.push(Check::fail("keyring", err.to_string()));
            return checks;
        }
    }
    let accounts = match accounts_on_disk(server_dir) {
        Ok(accounts) => accounts,
        Err(err) => {
            checks.push(Check::fail(
                "accounts",
                format!("could not list {}: {err}", server_dir.display()),
            ));
            return checks;
        }
    };
    if accounts.is_empty() {
        checks.push(Check::ok("accounts", "none linked yet"));
    }
    for account in accounts {
        checks.push(account_check(store, server, server_dir, &account).await);
    }
    checks
}

async fn account_check(
    store: &impl SecretStore,
    server: Server,
    server_dir: &Path,
    account: &AccountId,
) -> Check {
    let name = format!("account {account}");
    let db = account_dir(server_dir, account).join(APP_DB_FILE);
    let exists = match db.try_exists() {
        Ok(exists) => exists,
        Err(err) => return Check::fail(name, format!("could not look at {}: {err}", db.display())),
    };
    let secret = SecretName::app_db(server, account);
    match (exists, has_app_db_key(store, &secret).await) {
        (_, Err(err)) => Check::fail(name, err.to_string()),
        (true, Ok(true)) => Check::ok(name, "app database and its key are both there"),
        (true, Ok(false)) => Check::fail(
            name,
            format!(
                "the app database exists but the keyring has no key {secret}; Lunfa will not \
                 make a new one over it. Was the keyring reset, or is another keyring \
                 database open?"
            ),
        ),
        (false, Ok(true)) => Check::ok(name, "key there; the database is made at next start"),
        (false, Ok(false)) => Check::ok(name, "no app database yet; made at next start"),
    }
}

/// The account directories in `server_dir`, by name. Anything else is skipped. A
/// directory that doesn't exist yet holds no accounts.
fn accounts_on_disk(server_dir: &Path) -> std::io::Result<Vec<AccountId>> {
    let mut accounts = Vec::new();
    let entries = match std::fs::read_dir(server_dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(accounts),
        Err(err) => return Err(err),
    };
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        if let Some(account) = entry
            .file_name()
            .to_str()
            .and_then(|name| AccountId::try_from(name).ok())
        {
            accounts.push(account);
        }
    }
    accounts.sort();
    Ok(accounts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemorySecretStore;

    #[tokio::test]
    async fn accounts_with_and_without_keys_are_told_apart() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemorySecretStore::new();
        let fine = AccountId::try_from("acc-1").unwrap();
        let orphan = AccountId::try_from("acc-2").unwrap();
        let fresh = AccountId::try_from("acc-3").unwrap();
        for account in [&fine, &orphan] {
            let path = account_dir(dir.path(), account);
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join(APP_DB_FILE), b"x").unwrap();
        }
        std::fs::create_dir_all(account_dir(dir.path(), &fresh)).unwrap();
        std::fs::write(dir.path().join("lunfa-server"), b"staging\n").unwrap();
        store
            .set(&SecretName::app_db(Server::Staging, &fine), &[7; 32])
            .await
            .unwrap();

        let checks = keyring_checks(&store, Server::Staging, dir.path()).await;
        let lines: Vec<String> = checks.iter().map(ToString::to_string).collect();
        let failed: Vec<&Check> = checks.iter().filter(|c| c.failed()).collect();
        assert_eq!(failed.len(), 1, "{lines:#?}");
        assert_eq!(failed[0].name, "account acc-2");
        assert!(lines.iter().any(|l| l.starts_with("ok    account acc-1")));
        assert!(lines.iter().any(|l| l.starts_with("ok    account acc-3")));
        // Nothing was made.
        let made = SecretName::app_db(Server::Staging, &fresh);
        assert!(store.get(&made).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_server_directory_not_made_yet_has_no_accounts_and_stays_unmade() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("production");
        let checks = keyring_checks(&MemorySecretStore::new(), Server::Production, &dir).await;
        let lines: Vec<String> = checks.iter().map(ToString::to_string).collect();
        assert!(!checks.iter().any(Check::failed), "{lines:#?}");
        assert!(
            lines.iter().any(|l| l == "ok    accounts: none linked yet"),
            "{lines:#?}"
        );
        assert!(!dir.exists());
    }
}
