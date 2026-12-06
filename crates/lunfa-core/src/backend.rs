//! The seam between Lunfa and Signal.
//!
//! `lunfa-presage` implements [`Backend`] on presage; [`FakeBackend`](crate::FakeBackend)
//! implements it with no network, for tests and for building the UI on demo data. Only
//! `lunfa-presage` knows presage, so the core builds and tests without libsignal.

use crate::api::AccountSummary;
use crate::chat::{ChatId, ChatSummary, Message, MessageId};
use crate::ids::AccountId;
use crate::server::Server;

/// What kind of failure a [`BackendError`] is, so the core can pick the right
/// [`ErrorCode`](crate::ErrorCode).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendErrorKind {
    /// Something went wrong.
    Failed,
    /// The account, chat or message does not exist.
    NotFound,
    /// This backend cannot do that yet.
    Unsupported,
}

/// A failure inside the Signal backend.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct BackendError {
    /// What kind of failure.
    pub kind: BackendErrorKind,
    /// For people. Never contains secrets, phone numbers or message content.
    pub message: String,
}

impl BackendError {
    /// A plain failure with this message.
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            kind: BackendErrorKind::Failed,
            message: message.into(),
        }
    }

    /// Something that does not exist.
    #[must_use]
    pub fn not_found(message: impl Into<String>) -> Self {
        Self {
            kind: BackendErrorKind::NotFound,
            message: message.into(),
        }
    }

    /// Something this backend cannot do yet. Say what, so nobody mistakes it for a bug.
    #[must_use]
    pub fn unsupported(message: impl Into<String>) -> Self {
        Self {
            kind: BackendErrorKind::Unsupported,
            message: message.into(),
        }
    }
}

/// One page of a chat's messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessagePage {
    /// Oldest first.
    pub messages: Vec<Message>,
    /// Whether older messages exist before the first one here.
    pub has_more: bool,
}

/// Something that happened without a command asking: the core pushes it as an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Update {
    /// A message arrived or was sent from another of our devices.
    MessageAdded {
        /// Whose.
        account: AccountId,
        /// The message.
        message: Message,
    },
    /// A message changed, for example its delivery status.
    MessageUpdated {
        /// Whose.
        account: AccountId,
        /// The message as it is now.
        message: Message,
    },
    /// A chat-list row changed.
    ChatUpdated {
        /// Whose.
        account: AccountId,
        /// The row as it is now.
        chat: ChatSummary,
    },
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

    /// An account's chats, most recent activity first.
    ///
    /// # Errors
    ///
    /// [`BackendErrorKind::NotFound`] for an unknown account; others on failure.
    async fn chats(&self, account: &AccountId) -> Result<Vec<ChatSummary>, BackendError>;

    /// Up to `limit` messages of a chat, oldest first: the newest ones, or those just
    /// before `before`. The core has already checked `limit` (1 to
    /// [`LOAD_MESSAGES_MAX`](crate::LOAD_MESSAGES_MAX)).
    ///
    /// # Errors
    ///
    /// [`BackendErrorKind::NotFound`] for an unknown account, chat or `before` message.
    async fn messages(
        &self,
        account: &AccountId,
        chat: &ChatId,
        before: Option<&MessageId>,
        limit: u32,
    ) -> Result<MessagePage, BackendError>;

    /// Sends a text message and returns it as stored. Later progress (delivered, read,
    /// failed) comes through [`Backend::next_update`]. The core has already checked the
    /// text.
    ///
    /// # Errors
    ///
    /// [`BackendErrorKind::NotFound`] for an unknown account or chat; others on failure.
    async fn send_text(
        &self,
        account: &AccountId,
        chat: &ChatId,
        text: &str,
    ) -> Result<Message, BackendError>;

    /// Marks a chat's messages as read up to and including `up_to`, then pushes the
    /// chat's new row (its unread count) through [`Backend::next_update`]. A Signal
    /// backend also tells our other devices, and sends read receipts if the account's
    /// Signal setting allows them.
    ///
    /// # Errors
    ///
    /// [`BackendErrorKind::NotFound`] for an unknown account, chat or message.
    async fn mark_read(
        &self,
        account: &AccountId,
        chat: &ChatId,
        up_to: &MessageId,
    ) -> Result<(), BackendError>;

    /// Waits for the next thing that happened on its own (a message arrived, a status
    /// changed). The core pushes each one to the UI as an event.
    ///
    /// **Must be cancellation safe:** the core drops this future whenever a command
    /// arrives and calls it again afterwards, so no update may be lost by dropping it.
    /// The default never returns: a backend with nothing to push.
    async fn next_update(&self) -> Update {
        std::future::pending().await
    }
}
