//! The seam between Lunfa and Signal.
//!
//! presage will implement [`Backend`] in M0. Until then the only implementation is
//! [`FakeBackend`](crate::FakeBackend), and the app says so.

use crate::api::AccountSummary;

/// A failure inside the Signal backend.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct BackendError {
    /// For people. Never contains secrets, phone numbers or message content.
    pub message: String,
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

    /// Every linked account, in a stable order.
    ///
    /// # Errors
    ///
    /// Returns [`BackendError`] if the accounts cannot be read.
    async fn accounts(&self) -> Result<Vec<AccountSummary>, BackendError>;
}
