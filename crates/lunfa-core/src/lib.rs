//! Lunfa's core. Rust only, no Qt: everything the app does goes through here.
//!
//! - [`Command`] in, [`Event`] out ([`api`]). Every action is a command, so the UI, the
//!   CLI, tests and the MCP server all reach the same behaviour.
//! - [`Core`] runs commands on its own thread against a [`Backend`] ([`engine`]).
//! - [`session`] is the JSON-lines format scripts and agents use.

pub mod api;
pub mod backend;
mod base64;
pub mod chat;
pub mod db;
pub mod diagnose;
pub mod engine;
pub mod error;
pub mod fake;
pub mod guard;
pub mod ids;
pub mod logging;
pub mod passphrase;
pub mod secrets;
pub mod server;
pub mod session;
pub mod startup;
pub mod storage;

pub use api::{
    API_VERSION, AccountSummary, Command, CommandInfo, CommandKind, ConnectionState,
    DEVICE_NAME_MAX_CHARS, EDIT_WINDOW_MS, ErrorCode, Event, EventKind, HistoryImport,
    HistoryImportFailure, LINK_TIMEOUT_DEFAULT_SECS, LINK_TIMEOUT_MAX_SECS, LOAD_MESSAGES_DEFAULT,
    LOAD_MESSAGES_MAX, LOG_LINES_DEFAULT, LOG_LINES_MAX, StartupFailure, StartupState,
    TEXT_MAX_CHARS, registry,
};
pub use backend::{
    AttachmentBytes, Backend, BackendError, BackendErrorKind, CatchUp, MessagePage, NewerPage,
    Update,
};
pub use chat::{
    ATTACHMENT_DATA_MAX_BYTES, AttachmentId, AttachmentState, AttachmentSummary, AttachmentVariant,
    ChatId, ChatKind, ChatSummary, InvalidId, Mention, Message, MessageExtras, MessageId,
    MessageKind, MessageStatus, Quote, Reaction, THUMBNAIL_MAX_PX,
};
pub use engine::{CommandSender, Core, SubmitError, dispatch};
pub use error::CoreError;
pub use fake::{
    DEMO_ACCOUNT, DEMO_ACCOUNT_NAME, DEMO_ATTACHMENT, DEMO_ATTACHMENT_CHAT,
    DEMO_ATTACHMENT_MESSAGE, DEMO_EDITABLE_MESSAGE, DEMO_EXAMPLE_CHAT, DEMO_EXAMPLE_MESSAGE,
    DEMO_SECOND_ACCOUNT, DEMO_SECOND_ACCOUNT_NAME, DEMO_STATIC_NOW_MS, FAKE_LINK_URL, FakeBackend,
};
pub use guard::{SEND_ALLOW_LIST_ENV, SendAllowList};
pub use ids::{AccountId, InvalidAccountId, RequestId};
pub use server::{Server, UnknownServer};
pub use storage::StorageError;
