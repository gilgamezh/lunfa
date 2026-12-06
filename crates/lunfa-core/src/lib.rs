//! Lunfa's core. Rust only, no Qt: everything the app does goes through here.
//!
//! - [`Command`] in, [`Event`] out ([`api`]). Every action is a command, so the UI, the
//!   CLI, tests and the MCP server all reach the same behaviour.
//! - [`Core`] runs commands on its own thread against a [`Backend`] ([`engine`]).
//! - [`session`] is the JSON-lines format scripts and agents use.

pub mod api;
pub mod backend;
pub mod engine;
pub mod error;
pub mod fake;
pub mod ids;
pub mod server;
pub mod session;
pub mod storage;

pub use api::{
    API_VERSION, AccountSummary, Command, CommandInfo, CommandKind, DEVICE_NAME_MAX_CHARS,
    ErrorCode, Event, EventKind, LINK_TIMEOUT_DEFAULT_SECS, LINK_TIMEOUT_MAX_SECS, StartupState,
    registry,
};
pub use backend::{Backend, BackendError};
pub use engine::{CommandSender, Core, dispatch};
pub use error::CoreError;
pub use fake::{FAKE_LINK_URL, FakeBackend};
pub use ids::{AccountId, InvalidAccountId, RequestId};
pub use server::{Server, UnknownServer};
pub use storage::StorageError;
