//! Where Lunfa keeps its data on disk, kept apart per Signal server.
//!
//! ```text
//! <root>/                    LUNFA_DATA_DIR, or the platform data dir
//!   staging/                 one directory per Server
//!     lunfa-server           marker: the server this directory belongs to
//!     acc-1/                 one directory per account
//!   production/
//!     ...
//! ```
//!
//! The marker makes the separation checkable: opening a directory for the wrong server
//! fails with [`StorageError::WrongServer`] instead of reusing staging keys on production
//! (or the reverse), even if someone copies or renames directories by hand.
//!
//! **Not encrypted yet.** Account stores are plain SQLite until the keyring lands (M1);
//! see `lunfa-presage`, which refuses to link a production account until then.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::ids::AccountId;
use crate::server::Server;

/// Environment variable that overrides the data root.
pub const DATA_DIR_ENV: &str = "LUNFA_DATA_DIR";
/// The marker file in each server directory.
pub const SERVER_MARKER: &str = "lunfa-server";

/// Failure to find or prepare a data directory.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StorageError {
    /// The platform has no data directory (no home directory) and none was given.
    #[error("no data directory: set {DATA_DIR_ENV} or pass --data-dir")]
    NoDataDir,
    /// The directory belongs to another server.
    #[error("{path} holds data for the {found} servers, not {wanted}; Lunfa never mixes them")]
    WrongServer {
        /// The server directory.
        path: PathBuf,
        /// The server asked for.
        wanted: Server,
        /// What the marker says (as written, in case it is not a known server).
        found: String,
    },
    /// The directory exists but has no marker and is not empty, so its origin is unknown.
    #[error("{0} is not empty and has no {SERVER_MARKER} marker; refusing to use it")]
    Unmarked(PathBuf),
    /// Reading or writing failed.
    #[error("could not use {path}")]
    Io {
        /// What we were touching.
        path: PathBuf,
        /// Why it failed.
        #[source]
        source: std::io::Error,
    },
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> StorageError + '_ {
    move |source| StorageError::Io {
        path: path.to_owned(),
        source,
    }
}

/// The data root: `explicit` if given, else `LUNFA_DATA_DIR`, else the platform's data
/// directory for Lunfa (`~/.local/share/lunfa` on Linux).
///
/// # Errors
///
/// [`StorageError::NoDataDir`] if none of them is available.
pub fn data_root(explicit: Option<&Path>) -> Result<PathBuf, StorageError> {
    if let Some(path) = explicit {
        return Ok(path.to_owned());
    }
    if let Some(path) = std::env::var_os(DATA_DIR_ENV).filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(path));
    }
    directories::ProjectDirs::from("", "", "lunfa")
        .map(|dirs| dirs.data_dir().to_owned())
        .ok_or(StorageError::NoDataDir)
}

/// The directory for one server under `root`. Pure: touches nothing.
#[must_use]
pub fn server_dir(root: &Path, server: Server) -> PathBuf {
    root.join(server.as_str())
}

/// The directory for one account inside a server directory. Pure: touches nothing.
#[must_use]
pub fn account_dir(server_dir: &Path, account: &AccountId) -> PathBuf {
    server_dir.join(account.as_str())
}

/// Creates (or checks) the directory for `server` under `root` and returns it.
///
/// A new directory gets a marker naming the server. An existing one must carry the
/// marker for the same server.
///
/// # Errors
///
/// [`StorageError::WrongServer`] if the directory belongs to the other server,
/// [`StorageError::Unmarked`] if it has data but no marker, [`StorageError::Io`] on I/O
/// failure.
pub fn open_server_dir(root: &Path, server: Server) -> Result<PathBuf, StorageError> {
    let dir = server_dir(root, server);
    std::fs::create_dir_all(&dir).map_err(io(&dir))?;
    let marker = dir.join(SERVER_MARKER);
    match std::fs::read_to_string(&marker) {
        Ok(found) => {
            let found = found.trim();
            if found == server.as_str() {
                Ok(dir)
            } else {
                Err(StorageError::WrongServer {
                    path: dir,
                    wanted: server,
                    found: found.to_owned(),
                })
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            let mut entries = std::fs::read_dir(&dir).map_err(io(&dir))?;
            if entries.next().is_some() {
                return Err(StorageError::Unmarked(dir));
            }
            std::fs::write(&marker, format!("{server}\n")).map_err(io(&marker))?;
            Ok(dir)
        }
        Err(err) => Err(io(&marker)(err)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn staging_and_production_never_share_a_directory() {
        let root = root();
        let staging = open_server_dir(root.path(), Server::Staging).unwrap();
        let production = open_server_dir(root.path(), Server::Production).unwrap();
        assert_ne!(staging, production);
        assert!(!staging.starts_with(&production) && !production.starts_with(&staging));
        let acc = AccountId::try_from("acc-1").unwrap();
        assert_ne!(account_dir(&staging, &acc), account_dir(&production, &acc));
    }

    #[test]
    fn reopening_with_the_same_server_works() {
        let root = root();
        let first = open_server_dir(root.path(), Server::Staging).unwrap();
        std::fs::create_dir(first.join("acc-1")).unwrap();
        let again = open_server_dir(root.path(), Server::Staging).unwrap();
        assert_eq!(first, again);
    }

    #[test]
    fn a_directory_for_the_other_server_is_refused() {
        let root = root();
        let staging = open_server_dir(root.path(), Server::Staging).unwrap();
        // Someone renames staging/ to production/ by hand.
        std::fs::rename(&staging, server_dir(root.path(), Server::Production)).unwrap();
        let err = open_server_dir(root.path(), Server::Production).unwrap_err();
        assert!(
            matches!(
                &err,
                StorageError::WrongServer { wanted: Server::Production, found, .. } if found == "staging"
            ),
            "{err:?}"
        );
        assert!(err.to_string().contains("never mixes"), "{err}");
    }

    #[test]
    fn an_unmarked_directory_with_data_is_refused() {
        let root = root();
        let dir = server_dir(root.path(), Server::Staging);
        std::fs::create_dir_all(dir.join("acc-1")).unwrap();
        let err = open_server_dir(root.path(), Server::Staging).unwrap_err();
        assert!(matches!(err, StorageError::Unmarked(_)), "{err:?}");
    }

    #[test]
    fn an_explicit_root_wins() {
        let root = root();
        assert_eq!(data_root(Some(root.path())).unwrap(), root.path());
    }
}
