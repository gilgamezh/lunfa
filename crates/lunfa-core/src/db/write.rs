//! Writing to the app database (#30, write half): what the Link & Sync importer (#31),
//! received messages and our own sends call to keep chats and messages on disk.
//!
//! Rules every method keeps, so callers don't have to:
//!
//! - **Merge, never duplicate** (`SPEC.md`). A message is (author, sent time). Saving one
//!   that is already there only fills its gaps: a missing body, a missing or older status,
//!   attachments if it had none. It never overwrites what is there, so an import can't
//!   undo what this device saw live, and running an import twice changes nothing.
//! - **Marks only move forward.** A chat's read mark, its last activity, a message's
//!   delivery status and a person's reaction (removals included) never go back to an
//!   older value, so events that arrive out of order (a read sync before the message,
//!   say) can't lose state.
//! - **One step, one transaction.** A message and its attachments land together or not at
//!   all.
//! - **Nothing is logged.** Bodies, names, attachment pointers and recipient ids stay out
//!   of logs and `Debug` output.
//!
//! Reading back (the chat list and timeline) is in `read.rs`.

use std::fmt;

use sqlx::{Sqlite, Transaction};

use super::{AppDb, DbError};
use crate::chat::{
    AttachmentState, ChatId, ChatKind, InvalidId, MessageId, MessageStatus, check_opaque,
};

/// A person or group as the app database names them: `aci:<uuid>`, `pni:<uuid>` or
/// `group:<id>`, as the backend makes them. Never a phone number.
///
/// Not part of the UI contract: the UI sees names, not recipient ids.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct RecipientId(String);

impl RecipientId {
    /// The id as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<&str> for RecipientId {
    type Error = InvalidId;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        check_opaque(value)?;
        Ok(Self(value.to_owned()))
    }
}

impl fmt::Debug for RecipientId {
    // A recipient id is a Signal ACI: it identifies a person, so it is not printed.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RecipientId(..)")
    }
}

/// A chat to save: created if new, its title updated if not.
#[derive(Clone, PartialEq, Eq)]
pub struct NewChat {
    /// The chat.
    pub id: ChatId,
    /// What kind of chat. Kept from the first save: a chat id never changes kind.
    pub kind: ChatKind,
    /// The name to show.
    pub title: String,
}

impl fmt::Debug for NewChat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NewChat")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

/// A message to save, with what the timeline needs and the author's id, which
/// [`Message`](crate::Message) leaves out.
#[derive(Clone, PartialEq, Eq)]
pub struct NewMessage {
    /// The message.
    pub id: MessageId,
    /// Its chat, which must be saved first ([`AppDb::save_chat`]).
    pub chat: ChatId,
    /// Who sent it, ourselves included.
    pub author: RecipientId,
    /// True if we sent it (from this device or another of ours).
    pub from_me: bool,
    /// When it was sent (the sender's clock, ms since the epoch).
    pub sent_at_ms: u64,
    /// When this device got it, or imported it (ms since the epoch).
    pub received_at_ms: u64,
    /// The text, or the caption of its attachments; `None` if it has none.
    pub body: Option<String>,
    /// For our own messages: how far it got, if known. Must be `None` for others'.
    pub status: Option<MessageStatus>,
    /// Its attachments, in the sender's order.
    pub attachments: Vec<NewAttachment>,
}

impl fmt::Debug for NewMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NewMessage")
            .field("id", &self.id)
            .field("chat", &self.chat)
            .field("from_me", &self.from_me)
            .field("sent_at_ms", &self.sent_at_ms)
            .field("status", &self.status)
            .field("attachments", &self.attachments.len())
            .finish_non_exhaustive()
    }
}

/// One attachment of a [`NewMessage`].
#[derive(Clone, PartialEq, Eq)]
pub struct NewAttachment {
    /// Its MIME type as the sender gave it.
    pub content_type: String,
    /// The size of the whole file, in bytes.
    pub size_bytes: u64,
    /// For images and videos: the size in pixels, if given.
    pub width: Option<u32>,
    /// For images and videos: the size in pixels, if given.
    pub height: Option<u32>,
    /// A blurhash to draw while it loads, if given.
    pub blurhash: Option<String>,
    /// The file name, for files only (never for images or voice notes, #61).
    pub file_name: Option<String>,
    /// True for a voice note.
    pub voice_note: bool,
    /// Whether the bytes are here yet.
    pub state: AttachmentState,
    /// Signal's `AttachmentPointer` (protobuf), to download it later. Holds its key.
    pub pointer: Option<Vec<u8>>,
}

impl fmt::Debug for NewAttachment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NewAttachment")
            .field("content_type", &self.content_type)
            .field("size_bytes", &self.size_bytes)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

/// What [`AppDb::save_message`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Saved {
    /// The message was new.
    Inserted,
    /// The message was already there (same author and sent time); only its gaps were
    /// filled, if it had any.
    Merged,
}

impl AppDb {
    /// Saves a chat: creates it, or updates the title of one already there.
    ///
    /// # Errors
    ///
    /// [`DbError::Sql`] if the database cannot be written.
    pub async fn save_chat(&self, chat: &NewChat) -> Result<(), DbError> {
        sqlx::query(
            "INSERT INTO chats (id, kind, title) VALUES (?, ?, ?) \
             ON CONFLICT (id) DO UPDATE SET title = excluded.title",
        )
        .bind(chat.id.as_str())
        .bind(kind_str(chat.kind))
        .bind(&chat.title)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Saves the name to show for a person or group, replacing any older one.
    ///
    /// # Errors
    ///
    /// [`DbError::Sql`] if the database cannot be written.
    pub async fn save_recipient(&self, id: &RecipientId, name: &str) -> Result<(), DbError> {
        sqlx::query(
            "INSERT INTO recipients (id, name) VALUES (?, ?) \
             ON CONFLICT (id) DO UPDATE SET name = excluded.name",
        )
        .bind(id.as_str())
        .bind(name)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Saves a message and its attachments, or fills the gaps of the same message already
    /// there (see the module docs), and moves its chat's last activity up to it.
    ///
    /// # Errors
    ///
    /// - [`DbError::Invalid`] if a time or size does not fit the database, a message
    ///   from someone else has a status, or the same message is saved in another chat.
    /// - [`DbError::Sql`] if the chat is not saved yet, another message already has this
    ///   id, or the database cannot be written. Nothing is saved then.
    pub async fn save_message(&self, message: &NewMessage) -> Result<Saved, DbError> {
        if !message.from_me && message.status.is_some() {
            return Err(DbError::Invalid(
                "a message from someone else has no status",
            ));
        }
        let sent_at = to_i64(message.sent_at_ms, "sent_at_ms")?;
        let received_at = to_i64(message.received_at_ms, "received_at_ms")?;

        let mut tx = self.pool.begin().await?;
        let existing: Option<(i64, String, Option<String>)> = sqlx::query_as(
            "SELECT seq, chat, status FROM messages WHERE author = ? AND sent_at_ms = ?",
        )
        .bind(message.author.as_str())
        .bind(sent_at)
        .fetch_optional(&mut *tx)
        .await?;

        let saved = match existing {
            None => {
                let seq: i64 = sqlx::query_scalar(
                    "INSERT INTO messages \
                         (id, chat, author, from_me, sent_at_ms, received_at_ms, body, status) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?) RETURNING seq",
                )
                .bind(message.id.as_str())
                .bind(message.chat.as_str())
                .bind(message.author.as_str())
                .bind(message.from_me)
                .bind(sent_at)
                .bind(received_at)
                .bind(message.body.as_deref())
                .bind(message.status.map(status_str))
                .fetch_one(&mut *tx)
                .await?;
                insert_attachments(&mut tx, seq, &message.attachments).await?;
                Saved::Inserted
            }
            Some((_, chat, _)) if chat != message.chat.as_str() => {
                // The same (author, sent time) can't be two messages; refuse rather than
                // move it or touch the other chat.
                return Err(DbError::Invalid("this message is saved in another chat"));
            }
            Some((seq, _, old_status)) => {
                let old_status = old_status.as_deref().and_then(status_from_str);
                let status = match message.status {
                    Some(new) if message.from_me && status_advances(old_status, new) => Some(new),
                    _ => old_status,
                };
                sqlx::query(
                    "UPDATE messages SET body = coalesce(body, ?), status = ?, \
                         received_at_ms = min(received_at_ms, ?) \
                     WHERE seq = ?",
                )
                .bind(message.body.as_deref())
                .bind(status.map(status_str))
                .bind(received_at)
                .bind(seq)
                .execute(&mut *tx)
                .await?;
                let has_attachments: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM attachments WHERE message = ?)",
                )
                .bind(seq)
                .fetch_one(&mut *tx)
                .await?;
                if !has_attachments {
                    insert_attachments(&mut tx, seq, &message.attachments).await?;
                }
                Saved::Merged
            }
        };

        sqlx::query("UPDATE chats SET last_activity_ms = max(last_activity_ms, ?) WHERE id = ?")
            .bind(sent_at)
            .bind(message.chat.as_str())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(saved)
    }

    /// Moves one of our messages' delivery status forward: sending, sent, delivered, read.
    /// `Failed` replaces only `Sending`; a failed message can be sent again (`Sending`) or
    /// turn out to have arrived. Returns whether the status changed.
    ///
    /// # Errors
    ///
    /// [`DbError::Sql`] if the database cannot be read or written.
    pub async fn set_status(
        &self,
        message: &MessageId,
        status: MessageStatus,
    ) -> Result<bool, DbError> {
        let mut tx = self.pool.begin().await?;
        let row: Option<(bool, Option<String>)> =
            sqlx::query_as("SELECT from_me, status FROM messages WHERE id = ?")
                .bind(message.as_str())
                .fetch_optional(&mut *tx)
                .await?;
        let Some((true, old)) = row else {
            // Unknown, or someone else's: nothing to move.
            return Ok(false);
        };
        if !status_advances(old.as_deref().and_then(status_from_str), status) {
            return Ok(false);
        }
        sqlx::query("UPDATE messages SET status = ? WHERE id = ?")
            .bind(status_str(status))
            .bind(message.as_str())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Sets whether an attachment's bytes are here. Returns false if there is no such
    /// attachment.
    ///
    /// # Errors
    ///
    /// [`DbError::Sql`] if the database cannot be written.
    pub async fn set_attachment_state(
        &self,
        message: &MessageId,
        position: u32,
        state: AttachmentState,
    ) -> Result<bool, DbError> {
        let done = sqlx::query(
            "UPDATE attachments SET state = ? \
             WHERE message = (SELECT seq FROM messages WHERE id = ?) AND position = ?",
        )
        .bind(attachment_state_str(state))
        .bind(message.as_str())
        .bind(i64::from(position))
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Marks a chat read up to `up_to_ms` (a message's sent time). Never moves back.
    /// Returns whether the mark moved.
    ///
    /// # Errors
    ///
    /// [`DbError::Invalid`] if the time does not fit; [`DbError::Sql`] if the database
    /// cannot be written.
    pub async fn mark_read(&self, chat: &ChatId, up_to_ms: u64) -> Result<bool, DbError> {
        let up_to = to_i64(up_to_ms, "up_to_ms")?;
        let done =
            sqlx::query("UPDATE chats SET read_up_to_ms = ? WHERE id = ? AND read_up_to_ms < ?")
                .bind(up_to)
                .bind(chat.as_str())
                .bind(up_to)
                .execute(&self.pool)
                .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Saves `author`'s reaction to a message, replacing theirs if this one is newer (one
    /// reaction per person, as in Signal). Returns whether it was saved: false if the
    /// message is unknown, or a newer reaction or removal is already there.
    ///
    /// # Errors
    ///
    /// [`DbError::Invalid`] if the emoji is empty or the time does not fit;
    /// [`DbError::Sql`] if the database cannot be written.
    pub async fn save_reaction(
        &self,
        message: &MessageId,
        author: &RecipientId,
        emoji: &str,
        sent_at_ms: u64,
    ) -> Result<bool, DbError> {
        if emoji == REMOVED_REACTION {
            return Err(DbError::Invalid("emoji"));
        }
        let sent_at = to_i64(sent_at_ms, "sent_at_ms")?;
        let mut tx = self.pool.begin().await?;
        let saved = upsert_reaction(&mut tx, message, author, emoji, sent_at).await?;
        tx.commit().await?;
        Ok(saved)
    }

    /// Removes `author`'s reaction to a message, unless theirs is newer than the removal
    /// (sent at `sent_at_ms`). The removal is kept (as a row with an empty emoji), so the
    /// same or an older reaction arriving later, from an import say, doesn't come back.
    /// Returns whether a reaction was removed.
    ///
    /// # Errors
    ///
    /// [`DbError::Invalid`] if the time does not fit; [`DbError::Sql`] if the database
    /// cannot be written.
    pub async fn remove_reaction(
        &self,
        message: &MessageId,
        author: &RecipientId,
        sent_at_ms: u64,
    ) -> Result<bool, DbError> {
        let sent_at = to_i64(sent_at_ms, "sent_at_ms")?;
        let mut tx = self.pool.begin().await?;
        let shown: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM reactions \
                 WHERE message = (SELECT seq FROM messages WHERE id = ?) \
                     AND author = ? AND emoji != ?)",
        )
        .bind(message.as_str())
        .bind(author.as_str())
        .bind(REMOVED_REACTION)
        .fetch_one(&mut *tx)
        .await?;
        let applied = upsert_reaction(&mut tx, message, author, REMOVED_REACTION, sent_at).await?;
        tx.commit().await?;
        Ok(shown && applied)
    }
}

/// The emoji stored for a reaction that was removed. Schema 1 has no column for it, and
/// Signal never sends an empty emoji. Readers skip these rows.
pub(crate) const REMOVED_REACTION: &str = "";

/// Saves `emoji` (or a removal) as `author`'s reaction if it is newer than the one there.
/// Returns false if the message is unknown or the one there is as new or newer.
async fn upsert_reaction(
    tx: &mut Transaction<'_, Sqlite>,
    message: &MessageId,
    author: &RecipientId,
    emoji: &str,
    sent_at: i64,
) -> Result<bool, DbError> {
    let done = sqlx::query(
        "INSERT INTO reactions (message, author, emoji, sent_at_ms) \
             SELECT seq, ?, ?, ? FROM messages WHERE id = ? \
         ON CONFLICT (message, author) DO UPDATE \
             SET emoji = excluded.emoji, sent_at_ms = excluded.sent_at_ms \
             WHERE excluded.sent_at_ms > reactions.sent_at_ms",
    )
    .bind(author.as_str())
    .bind(emoji)
    .bind(sent_at)
    .bind(message.as_str())
    .execute(&mut **tx)
    .await?;
    Ok(done.rows_affected() > 0)
}

async fn insert_attachments(
    tx: &mut Transaction<'_, Sqlite>,
    seq: i64,
    attachments: &[NewAttachment],
) -> Result<(), DbError> {
    for (position, attachment) in (0_i64..).zip(attachments) {
        sqlx::query(
            "INSERT INTO attachments (message, position, content_type, size_bytes, width, \
                 height, blurhash, file_name, voice_note, state, pointer) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(seq)
        .bind(position)
        .bind(&attachment.content_type)
        .bind(to_i64(attachment.size_bytes, "size_bytes")?)
        .bind(attachment.width.map(i64::from))
        .bind(attachment.height.map(i64::from))
        .bind(attachment.blurhash.as_deref())
        .bind(attachment.file_name.as_deref())
        .bind(attachment.voice_note)
        .bind(attachment_state_str(attachment.state))
        .bind(attachment.pointer.as_deref())
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

fn to_i64(value: u64, what: &'static str) -> Result<i64, DbError> {
    i64::try_from(value).map_err(|_| DbError::Invalid(what))
}

/// Whether `new` may replace `old` (see [`AppDb::set_status`]).
fn status_advances(old: Option<MessageStatus>, new: MessageStatus) -> bool {
    use MessageStatus::{Delivered, Failed, Read, Sending, Sent};
    let rank = |status| match status {
        Sending => 0,
        Sent => 1,
        Delivered => 2,
        Read => 3,
        // Handled below; never compared by rank.
        Failed => -1,
    };
    match (old, new) {
        (None, _) => true,
        (Some(Failed), Failed) => false,
        (Some(Failed), _) => true,
        (Some(old), Failed) => old == Sending,
        (Some(old), new) => rank(new) > rank(old),
    }
}

pub(super) fn kind_str(kind: ChatKind) -> &'static str {
    match kind {
        ChatKind::Direct => "direct",
        ChatKind::Group => "group",
        ChatKind::NoteToSelf => "note_to_self",
    }
}

fn status_str(status: MessageStatus) -> &'static str {
    match status {
        MessageStatus::Sending => "sending",
        MessageStatus::Sent => "sent",
        MessageStatus::Delivered => "delivered",
        MessageStatus::Read => "read",
        MessageStatus::Failed => "failed",
    }
}

pub(super) fn status_from_str(value: &str) -> Option<MessageStatus> {
    [
        MessageStatus::Sending,
        MessageStatus::Sent,
        MessageStatus::Delivered,
        MessageStatus::Read,
        MessageStatus::Failed,
    ]
    .into_iter()
    .find(|status| status_str(*status) == value)
}

pub(super) fn attachment_state_str(state: AttachmentState) -> &'static str {
    match state {
        AttachmentState::NotDownloaded => "not_downloaded",
        AttachmentState::Downloading => "downloading",
        AttachmentState::Ready => "ready",
        AttachmentState::Failed => "failed",
    }
}

#[cfg(test)]
mod tests;
