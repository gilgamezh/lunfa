//! Chats and messages, as the UI sees them.
//!
//! These types are the contract between the core team and the UI team (`AGENTS.md`,
//! "Teams"). They say what the UI can show, not how Signal or presage store it: ids are
//! opaque strings made by the backend, and times are milliseconds since the Unix epoch.

use std::fmt;

use serde::{Deserialize, Serialize};

/// The longest chat or message id accepted.
pub const OPAQUE_ID_MAX_LEN: usize = 128;

/// Why a string is not a valid chat or message id.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "id must be 1 to {OPAQUE_ID_MAX_LEN} characters of A-Z, a-z, 0-9, '-', '_', '.', ':' and '='"
)]
pub struct InvalidId;

fn check_opaque(value: &str) -> Result<(), InvalidId> {
    let valid_char =
        |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '=');
    if value.is_empty() || value.len() > OPAQUE_ID_MAX_LEN || !value.chars().all(valid_char) {
        return Err(InvalidId);
    }
    Ok(())
}

macro_rules! opaque_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            /// The id as text.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }

            /// For ids written in Lunfa's own source (demo data, examples). A test
            /// checks every such constant; a bad one trips the debug assertion.
            pub(crate) fn new_unchecked(value: &str) -> Self {
                debug_assert!(check_opaque(value).is_ok(), "bad built-in id {value:?}");
                Self(value.to_owned())
            }
        }

        impl TryFrom<&str> for $name {
            type Error = InvalidId;

            fn try_from(value: &str) -> Result<Self, Self::Error> {
                check_opaque(value)?;
                Ok(Self(value.to_owned()))
            }
        }

        impl TryFrom<String> for $name {
            type Error = InvalidId;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                check_opaque(&value)?;
                Ok(Self(value))
            }
        }

        impl From<$name> for String {
            fn from(id: $name) -> Self {
                id.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

opaque_id!(
    /// One chat (a person, a group, or Note to Self) within one account. Opaque: made by
    /// the backend, never a phone number (`+` is not allowed), stable across restarts.
    ChatId
);
opaque_id!(
    /// One message within one chat. Opaque and stable; the UI only compares and echoes it.
    MessageId
);

/// What kind of chat it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatKind {
    /// A one-to-one chat with another person.
    Direct,
    /// A group chat.
    Group,
    /// The account's own Note to Self.
    NoteToSelf,
}

/// One row of the chat list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatSummary {
    /// The chat.
    pub id: ChatId,
    /// What kind of chat.
    pub kind: ChatKind,
    /// The name to show: the contact's or group's name, or "Note to Self".
    pub title: String,
    /// The last message, shortened for the list; `None` for an empty chat.
    pub last_message_preview: Option<String>,
    /// When something last happened in the chat (ms since the epoch); sorts the list.
    pub last_activity_ms: u64,
    /// Messages not read yet.
    pub unread_count: u32,
}

/// Where one of our own messages is on its way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageStatus {
    /// Not yet accepted by Signal's server.
    Sending,
    /// Accepted by the server.
    Sent,
    /// Delivered to at least one of the recipient's devices.
    Delivered,
    /// Read by the recipient.
    Read,
    /// Could not be sent.
    Failed,
}

/// One message, as the timeline shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    /// The message.
    pub id: MessageId,
    /// The chat it belongs to.
    pub chat: ChatId,
    /// True if we sent it (from this device or another of ours).
    pub from_me: bool,
    /// The sender's name, for messages from others; `None` for ours.
    pub sender_name: Option<String>,
    /// The text. Plain text only for now.
    pub text: String,
    /// When it was sent (ms since the epoch, the sender's clock).
    pub sent_at_ms: u64,
    /// For our own messages: how far it got. `None` for messages from others.
    pub status: Option<MessageStatus>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_accept_backend_shapes() {
        for ok in [
            "chat-1",
            "aci:1b3c5f2e-0a6d-4c55-9f0e-7d2a1c9b8e44",
            "group:dGVzdA==",
            "1700000000000",
        ] {
            assert!(ChatId::try_from(ok).is_ok(), "{ok:?}");
            assert!(MessageId::try_from(ok).is_ok(), "{ok:?}");
        }
    }

    #[test]
    fn ids_reject_phone_numbers_and_junk() {
        let long = "a".repeat(OPAQUE_ID_MAX_LEN + 1);
        for bad in ["", "+31612345678", "a b", "chat/1", "ñ", long.as_str()] {
            assert_eq!(ChatId::try_from(bad), Err(InvalidId), "{bad:?}");
        }
        assert!(serde_json::from_str::<ChatId>(r#""+316""#).is_err());
    }

    #[test]
    fn message_json_shape() {
        let msg = Message {
            id: MessageId::try_from("m1").unwrap(),
            chat: ChatId::try_from("chat-1").unwrap(),
            from_me: true,
            sender_name: None,
            text: "hola".into(),
            sent_at_ms: 1,
            status: Some(MessageStatus::Delivered),
        };
        let json = serde_json::to_value(&msg).unwrap();
        assert_eq!(json["status"], "delivered");
        assert_eq!(serde_json::from_value::<Message>(json).unwrap(), msg);
    }
}
