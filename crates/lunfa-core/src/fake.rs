//! A backend with no network, for tests and for running the app without Signal.

use std::cell::RefCell;

use crate::api::AccountSummary;
use crate::backend::{Backend, BackendError};
use crate::ids::AccountId;
use crate::server::Server;

/// The URL the fake hands out. It is not a real link: nothing can scan it.
pub const FAKE_LINK_URL: &str = "sgnl://linkdevice?uuid=fake&pub_key=fake";

/// How a [`FakeBackend`] answers [`Backend::link_device`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum LinkBehaviour {
    /// Hand out [`FAKE_LINK_URL`], then "link" a new account at once.
    #[default]
    Succeed,
    /// Hand out [`FAKE_LINK_URL`], then wait forever, like a phone that never scans.
    Hang,
}

/// An in-memory [`Backend`]. It never talks to Signal, and its [`name`](Backend::name)
/// says so, so the UI never presents it as a real connection.
#[derive(Debug, Clone, Default)]
pub struct FakeBackend {
    accounts: RefCell<Vec<AccountSummary>>,
    fail_with: Option<String>,
    link: LinkBehaviour,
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
            accounts: RefCell::new(accounts),
            ..Self::default()
        }
    }

    /// A fake whose every backend call fails with this message.
    #[must_use]
    pub fn failing(message: impl Into<String>) -> Self {
        Self {
            fail_with: Some(message.into()),
            ..Self::default()
        }
    }

    /// A fake whose links never complete: the phone never scans.
    #[must_use]
    pub fn hanging_link() -> Self {
        Self {
            link: LinkBehaviour::Hang,
            ..Self::default()
        }
    }

    fn check(&self) -> Result<(), BackendError> {
        match &self.fail_with {
            Some(message) => Err(BackendError::new(message.clone())),
            None => Ok(()),
        }
    }
}

impl Backend for FakeBackend {
    fn name(&self) -> &'static str {
        "fake (no Signal connection)"
    }

    fn server(&self) -> Option<Server> {
        None
    }

    async fn accounts(&self) -> Result<Vec<AccountSummary>, BackendError> {
        self.check()?;
        Ok(self.accounts.borrow().clone())
    }

    async fn link_device(
        &self,
        _device_name: &str,
        on_url: &mut dyn FnMut(String),
    ) -> Result<AccountSummary, BackendError> {
        self.check()?;
        on_url(FAKE_LINK_URL.to_owned());
        if self.link == LinkBehaviour::Hang {
            std::future::pending::<()>().await;
        }
        let mut accounts = self.accounts.borrow_mut();
        let slot = format!("fake-{}", accounts.len().saturating_add(1));
        let id = AccountId::try_from(slot)
            .map_err(|_| BackendError::new("the fake ran out of account slots"))?;
        let account = AccountSummary { id };
        accounts.push(account.clone());
        Ok(account)
    }
}
