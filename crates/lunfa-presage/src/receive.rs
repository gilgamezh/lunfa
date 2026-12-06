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
use lunfa_core::{AccountId, Update};
use presage::libsignal_service::prelude::ServiceError;
use presage::libsignal_service::protocol::Aci;
use presage::model::messages::Received;
use tokio::sync::{mpsc, watch};

use crate::Registered;
use crate::convert::{self, Text};
use crate::history;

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
    let store = manager.store();
    let chat = history::chat_row(store, &text.chat, &text).await;
    let message = history::message(store, &mut history::Names::default(), text).await;
    let (Some(message), Some(chat)) = (message, chat) else {
        return true;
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
