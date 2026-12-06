//! A backend with no network, for tests and for running the app before presage lands.

use crate::api::AccountSummary;
use crate::backend::{Backend, BackendError};

/// An in-memory [`Backend`]. It never talks to Signal, and its [`name`](Backend::name)
/// says so, so the UI never presents it as a real connection.
#[derive(Debug, Clone, Default)]
pub struct FakeBackend {
    accounts: Vec<AccountSummary>,
    fail_with: Option<String>,
}

impl FakeBackend {
    /// A fake with no accounts.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A fake that lists these accounts.
    #[must_use]
    pub fn with_accounts(accounts: Vec<AccountSummary>) -> Self {
        Self {
            accounts,
            fail_with: None,
        }
    }

    /// A fake whose every backend call fails with this message.
    #[must_use]
    pub fn failing(message: impl Into<String>) -> Self {
        Self {
            accounts: Vec::new(),
            fail_with: Some(message.into()),
        }
    }

    fn check(&self) -> Result<(), BackendError> {
        match &self.fail_with {
            Some(message) => Err(BackendError {
                message: message.clone(),
            }),
            None => Ok(()),
        }
    }
}

impl Backend for FakeBackend {
    fn name(&self) -> &'static str {
        "fake (no Signal connection)"
    }

    async fn accounts(&self) -> Result<Vec<AccountSummary>, BackendError> {
        self.check()?;
        Ok(self.accounts.clone())
    }
}
