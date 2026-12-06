//! The seam between Lunfa and Signal.
//!
//! `lunfa-presage` implements [`Backend`] on presage; [`FakeBackend`](crate::FakeBackend)
//! implements it with no network, for tests. Only `lunfa-presage` knows presage, so the
//! core builds and tests without libsignal.

use crate::api::AccountSummary;
use crate::server::Server;

/// A failure inside the Signal backend.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct BackendError {
    /// For people. Never contains secrets, phone numbers or message content.
    pub message: String,
}

impl BackendError {
    /// An error with this message.
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

/// Everything the core needs from a Signal implementation.
///
/// Implementations may be `!Send`: presage's store is. The core owns its backend on one
/// thread, inside a tokio `LocalSet`, and never moves it.
#[expect(
    async_fn_in_trait,
    reason = "backends are !Send on purpose (presage); the core drives them on one LocalSet thread"
)]
pub trait Backend {
    /// A short name for people, shown in the UI and in `lunfa-cli info`.
    fn name(&self) -> &'static str;

    /// The Signal servers this backend talks to, or `None` if it talks to none.
    fn server(&self) -> Option<Server>;

    /// Every linked account, in a stable order.
    ///
    /// # Errors
    ///
    /// Returns [`BackendError`] if the accounts cannot be read.
    async fn accounts(&self) -> Result<Vec<AccountSummary>, BackendError>;

    /// Links a new account as a secondary device. Calls `on_url` once with the
    /// `sgnl://linkdevice` URL to show as a QR code, then waits for the phone. The core
    /// applies the timeout; implementations just wait.
    ///
    /// # Errors
    ///
    /// Returns [`BackendError`] if linking is refused or fails.
    async fn link_device(
        &self,
        device_name: &str,
        on_url: &mut dyn FnMut(String),
    ) -> Result<AccountSummary, BackendError>;
}
