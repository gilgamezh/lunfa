//! The receive loop: keeps a connection to Signal open, turns what arrives into
//! [`Update`]s, and reconnects with backoff when the connection drops.
//!
//! Followed from faro's `receive` (`crates/faro-presage/src/backend.rs`, rev 80662a2,
//! its D63 "Reconnects"): presage's stream ends when the connection does, so the loop
//! opens a new one after 1 s, doubling to 60 s while it keeps failing. An authorisation
//! failure means this device was unlinked: the loop stops.
//!
//! Logs carry counts and ids only, never text or phone numbers.

use std::time::Duration;

use futures::StreamExt as _;
use lunfa_core::{AccountId, ChatSummary, Message, MessageStatus, Update};
use presage::libsignal_service::prelude::ServiceError;
use presage::libsignal_service::protocol::{Aci, ServiceId};
use presage::model::messages::Received;
use presage::store::ContentsStore as _;
use tokio::sync::{mpsc, watch};

use crate::Registered;
use crate::convert::{self, Chat, Text};

/// Backoff between reconnection attempts: doubles from the first to the last.
pub(crate) const BACKOFF: (Duration, Duration) = (Duration::from_secs(1), Duration::from_secs(60));

/// Receives until `updates` closes or the device is unlinked.
///
/// `drained` is `true` while connected and caught up with the messages queued while
/// Lunfa was away: presage advises sending only then, so sessions and keys are current.
pub(crate) async fn run(
    manager: Registered,
    account: AccountId,
    me: Aci,
    updates: mpsc::Sender<Update>,
    drained: watch::Sender<bool>,
) {
    let mut backoff = BACKOFF.0;
    loop {
        drained.send_replace(false);
        let mut connection = manager.clone();
        match Box::pin(connection.receive_messages()).await {
            Ok(stream) => {
                tracing::info!(%account, "connected to Signal");
                backoff = BACKOFF.0;
                let mut stream = Box::pin(stream);
                let mut texts = 0_u64;
                while let Some(received) = stream.next().await {
                    match received {
                        Received::QueueEmpty => {
                            tracing::info!(%account, texts, "caught up with queued messages");
                            drained.send_replace(true);
                        }
                        Received::DecryptionError(_) => {
                            tracing::warn!(%account, "a message could not be decrypted");
                        }
                        Received::Content(content) => {
                            let Some(text) = convert::text(&content, me) else {
                                continue;
                            };
                            texts += 1;
                            if !push_text(&manager, &account, &updates, text).await {
                                return;
                            }
                        }
                    }
                }
                tracing::info!(%account, "disconnected from Signal; reconnecting");
            }
            Err(presage::Error::ServiceError(ServiceError::Unauthorized)) => {
                tracing::error!(
                    %account,
                    "Signal refused this device: it was unlinked. Link again to receive."
                );
                return;
            }
            Err(error) => {
                tracing::warn!(%account, %error, retry_in_s = backoff.as_secs(), "connecting to Signal failed");
            }
        }
        if updates.is_closed() {
            return;
        }
        tokio::time::sleep(backoff).await;
        backoff = next_backoff(backoff);
    }
}

pub(crate) fn next_backoff(current: Duration) -> Duration {
    current.saturating_mul(2).min(BACKOFF.1)
}

/// Pushes the message and its chat row. `false` once nobody listens.
async fn push_text(
    manager: &Registered,
    account: &AccountId,
    updates: &mpsc::Sender<Update>,
    text: Text,
) -> bool {
    let (Some(id), Some(chat_id)) = (text.id(), text.chat.id()) else {
        tracing::warn!(%account, "skipped a message whose id could not be built (a bug)");
        return true;
    };
    let sender_name = if text.from_me {
        None
    } else {
        Some(
            person_name(manager, &text.author)
                .await
                .unwrap_or_else(|| "Unknown".to_owned()),
        )
    };
    let title = chat_title(manager, &text.chat).await;
    let message = Message {
        id,
        chat: chat_id.clone(),
        from_me: text.from_me,
        sender_name,
        text: text.body,
        sent_at_ms: text.sent_at_ms,
        status: text.from_me.then_some(MessageStatus::Sent),
    };
    let chat = ChatSummary {
        id: chat_id,
        kind: text.chat.kind(),
        title,
        last_message_preview: Some(convert::preview(&message.text)),
        last_activity_ms: message.sent_at_ms,
        // Lunfa keeps no read state yet (C2, and R1 mark_read).
        unread_count: 0,
    };
    tracing::debug!(%account, chat = %chat.id, id = %message.id, "message received");
    let account = account.clone();
    updates
        .send(Update::MessageAdded {
            account: account.clone(),
            message,
        })
        .await
        .is_ok()
        && updates
            .send(Update::ChatUpdated { account, chat })
            .await
            .is_ok()
}

/// The name to show for a chat.
pub(crate) async fn chat_title(manager: &Registered, chat: &Chat) -> String {
    match chat {
        Chat::NoteToSelf => "Note to Self".to_owned(),
        Chat::Direct(person) => person_name(manager, person)
            .await
            .unwrap_or_else(|| "Unknown".to_owned()),
        Chat::Group(key) => match manager.store().group(*key).await {
            Ok(Some(group)) => {
                convert::display_name(&group.title).unwrap_or_else(|| "Unnamed group".to_owned())
            }
            Ok(None) => "Unknown group".to_owned(),
            Err(error) => {
                tracing::warn!(%error, "could not read a group from the store");
                "Unknown group".to_owned()
            }
        },
    }
}

/// A contact's name from presage's store (synced from the phone), if it has a usable one.
async fn person_name(manager: &Registered, person: &ServiceId) -> Option<String> {
    match manager.store().contact_by_id(person).await {
        Ok(contact) => contact.and_then(|c| convert::display_name(&c.name)),
        Err(error) => {
            tracing::warn!(%error, "could not read a contact from the store");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_up_to_a_minute() {
        let mut wait = BACKOFF.0;
        let mut seen = vec![wait.as_secs()];
        for _ in 0..8 {
            wait = next_backoff(wait);
            seen.push(wait.as_secs());
        }
        assert_eq!(seen, [1, 2, 4, 8, 16, 32, 60, 60, 60]);
    }
}
