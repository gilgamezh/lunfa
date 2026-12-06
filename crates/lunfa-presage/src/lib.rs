//! Lunfa's Signal backend: [`lunfa_core::Backend`] on [presage].
//!
//! This is the only crate that knows presage (`cargo xtask layers` enforces it). The
//! core drives a [`PresageBackend`] on its own thread inside a tokio `LocalSet`, because
//! presage's futures are `!Send`; faro does the same (`crates/faro-presage`, its D30/D39).
//!
//! M0 scope, and what is not done yet:
//! - One account per server, in the slot [`ACCOUNT_SLOT`]. Several accounts come in M1.
//! - The account store is **plain SQLite, not encrypted**: the passphrase will come from
//!   the OS keyring (M1). Until then, [`PresageBackend::link_device`] refuses production
//!   servers, so no real account's keys are written to disk unencrypted.
//! - presage sends its own user agent (`presage-rs-<version>`); Lunfa's own needs a
//!   patch (`SPEC.md`, D2).

use std::path::{Path, PathBuf};

use futures::channel::oneshot;
use lunfa_core::{
    AccountId, AccountSummary, Backend, BackendError, ChatId, ChatSummary, Message, MessageId,
    MessagePage, Server,
};
use presage::Manager;
use presage::libsignal_service::configuration::SignalServers;
use presage::model::identity::OnNewIdentity;
use presage::store::StateStore;
use presage_store_sqlite::SqliteStore;

// Only here for its vendored-OpenSSL feature on Windows (see Cargo.toml).
#[cfg(windows)]
use libsqlite3_sys as _;

/// The one account slot used until Lunfa supports several accounts (M1).
pub const ACCOUNT_SLOT: &str = "acc-1";
/// The account store's file inside an account directory.
pub const STORE_FILE: &str = "presage.sqlite";

/// The presage backend for one Signal server.
#[derive(Debug)]
pub struct PresageBackend {
    server: Server,
    server_dir: PathBuf,
}

impl PresageBackend {
    /// A backend for `server` keeping its data in `server_dir`, which must come from
    /// [`lunfa_core::storage::open_server_dir`] for the same server. Touches nothing until
    /// a command needs it.
    #[must_use]
    pub fn new(server: Server, server_dir: PathBuf) -> Self {
        Self { server, server_dir }
    }

    fn account() -> Result<AccountId, BackendError> {
        AccountId::try_from(ACCOUNT_SLOT).map_err(|_| BackendError::new("bad account slot"))
    }

    fn store_path(&self, account: &AccountId) -> PathBuf {
        lunfa_core::storage::account_dir(&self.server_dir, account).join(STORE_FILE)
    }

    async fn open_store(path: &Path) -> Result<SqliteStore, BackendError> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|err| {
                BackendError::new(format!("could not create the account directory: {err}"))
            })?;
        }
        let url = store_url(path)?;
        SqliteStore::open(&url, OnNewIdentity::Trust)
            .await
            .map_err(|err| BackendError::new(format!("could not open the account store: {err}")))
    }
}

/// The URL presage's store expects for a database file.
fn store_url(path: &Path) -> Result<String, BackendError> {
    let text = path
        .to_str()
        .ok_or_else(|| BackendError::new("the data directory path is not valid UTF-8"))?;
    // sqlx reads `?` as the start of connection options.
    if text.contains('?') {
        return Err(BackendError::new(
            "the data directory path contains '?', which SQLite URLs cannot hold",
        ));
    }
    Ok(format!("sqlite://{text}"))
}

fn signal_servers(server: Server) -> SignalServers {
    match server {
        Server::Staging => SignalServers::Staging,
        Server::Production => SignalServers::Production,
    }
}

impl Backend for PresageBackend {
    fn name(&self) -> &'static str {
        "presage"
    }

    fn server(&self) -> Option<Server> {
        Some(self.server)
    }

    async fn accounts(&self) -> Result<Vec<AccountSummary>, BackendError> {
        let account = Self::account()?;
        let path = self.store_path(&account);
        if !path.exists() {
            return Ok(Vec::new());
        }
        let store = Self::open_store(&path).await?;
        if store.is_registered().await {
            Ok(vec![AccountSummary { id: account }])
        } else {
            Ok(Vec::new())
        }
    }

    async fn link_device(
        &self,
        device_name: &str,
        on_url: &mut dyn FnMut(String),
    ) -> Result<AccountSummary, BackendError> {
        if self.server == Server::Production {
            return Err(BackendError::new(
                "linking to production is not allowed yet: the account store is not \
                 encrypted until the keyring lands (M1). Use --servers staging.",
            ));
        }
        let account = Self::account()?;
        let path = self.store_path(&account);
        let store = Self::open_store(&path).await?;
        // presage's link_secondary_device starts by wiping the store's registration, so
        // relinking would silently drop a working account.
        if store.is_registered().await {
            return Err(BackendError::new(format!(
                "{account} is already linked on {}; Lunfa holds one account per server \
                 until M1",
                self.server
            )));
        }

        let (url_tx, url_rx) = oneshot::channel();
        let link = Manager::link_secondary_device(
            store,
            signal_servers(self.server),
            device_name.to_owned(),
            url_tx,
        );
        let show_url = async {
            // An Err here means linking failed before it had a URL; `link` reports why.
            if let Ok(url) = url_rx.await {
                on_url(url.to_string());
            }
        };
        let (linked, ()) = futures::join!(link, show_url);
        match linked {
            Ok(_manager) => {
                tracing::info!(%account, server = %self.server, "linked");
                Ok(AccountSummary { id: account })
            }
            Err(err) => Err(BackendError::new(format!("linking failed: {err}"))),
        }
    }

    // Chats, messages and sending are the core team's M0 work (`m0-messages`). Until
    // then they say so plainly instead of returning empty lists that look real.
    async fn chats(&self, _account: &AccountId) -> Result<Vec<ChatSummary>, BackendError> {
        Err(not_yet("listing chats"))
    }

    async fn messages(
        &self,
        _account: &AccountId,
        _chat: &ChatId,
        _before: Option<&MessageId>,
        _limit: u32,
    ) -> Result<MessagePage, BackendError> {
        Err(not_yet("loading messages"))
    }

    async fn send_text(
        &self,
        _account: &AccountId,
        _chat: &ChatId,
        _text: &str,
    ) -> Result<Message, BackendError> {
        Err(not_yet("sending"))
    }
}

fn not_yet(what: &str) -> BackendError {
    BackendError::unsupported(format!(
        "{what} on presage is not built yet; try --backend demo"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn backend(server: Server) -> (tempfile::TempDir, PresageBackend) {
        let root = tempfile::tempdir().unwrap();
        let dir = lunfa_core::storage::open_server_dir(root.path(), server).unwrap();
        (root, PresageBackend::new(server, dir))
    }

    fn block_on<F: Future>(future: F) -> F::Output {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        tokio::task::LocalSet::new().block_on(&rt, future)
    }

    #[test]
    fn says_which_server_it_uses() {
        let (_root, b) = backend(Server::Staging);
        assert_eq!(b.server(), Some(Server::Staging));
        assert_eq!(b.name(), "presage");
    }

    #[test]
    fn a_fresh_data_dir_has_no_accounts_and_creates_no_store() {
        let (_root, b) = backend(Server::Staging);
        assert_eq!(block_on(b.accounts()).unwrap(), Vec::new());
        let path = b.store_path(&PresageBackend::account().unwrap());
        assert!(!path.exists(), "listing accounts must not create a store");
    }

    #[test]
    fn an_unregistered_store_opens_and_lists_no_accounts() {
        let (_root, b) = backend(Server::Staging);
        let path = b.store_path(&PresageBackend::account().unwrap());
        block_on(async {
            drop(PresageBackend::open_store(&path).await.unwrap());
            assert!(path.exists());
            assert_eq!(b.accounts().await.unwrap(), Vec::new());
        });
    }

    #[test]
    fn production_linking_is_refused_before_touching_the_network_or_disk() {
        let (_root, b) = backend(Server::Production);
        let mut urls = Vec::new();
        let err = block_on(b.link_device("Lunfa", &mut |url| urls.push(url))).unwrap_err();
        assert!(err.message.contains("not encrypted"), "{err}");
        assert!(urls.is_empty());
        assert!(!b.store_path(&PresageBackend::account().unwrap()).exists());
    }

    #[test]
    fn store_urls() {
        assert_eq!(
            store_url(Path::new("/d/acc-1/presage.sqlite")).unwrap(),
            "sqlite:///d/acc-1/presage.sqlite"
        );
        assert!(store_url(Path::new("/d?x/presage.sqlite")).is_err());
    }

    #[test]
    fn servers_map_one_to_one() {
        assert!(matches!(
            signal_servers(Server::Staging),
            SignalServers::Staging
        ));
        assert!(matches!(
            signal_servers(Server::Production),
            SignalServers::Production
        ));
    }
}
