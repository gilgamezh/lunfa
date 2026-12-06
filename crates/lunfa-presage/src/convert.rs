//! presage's contents → Lunfa's chats and messages. Pure functions, so the mapping is
//! tested with hand-built contents and no network.
//!
//! Followed from faro's `crates/faro-presage/src/convert.rs` (rev 80662a2): which
//! contents carry a message, sync messages only from this account, and public group ids
//! derived from the master key, never the key itself.
//!
//! Chat ids (opaque to the UI, stable, never a phone number):
//!
//! | Chat | Id |
//! |---|---|
//! | Note to Self | `note-to-self` |
//! | A person, by ACI | `aci:<uuid>` |
//! | A person, by PNI | `pni:<uuid>` |
//! | A group | `group:<64 hex digits>`: the public group identifier |

use lunfa_core::{ChatId, ChatKind, MessageId};
use presage::libsignal_service::content::{Content, ContentBody};
use presage::libsignal_service::protocol::{Aci, Pni, ServiceId};
use presage::libsignal_service::zkgroup::GroupMasterKeyBytes;
use presage::libsignal_service::zkgroup::groups::{GroupMasterKey, GroupSecretParams};
use presage::proto::sync_message;
use presage::proto::{DataMessage, GroupContextV2};
use presage::store::Thread;

/// The id of Note to Self in every account.
pub(crate) const NOTE_TO_SELF: &str = "note-to-self";
/// The most characters of a message shown in the chat list.
pub(crate) const PREVIEW_MAX_CHARS: usize = 100;

/// Where a message belongs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Chat {
    /// This account's own Note to Self.
    NoteToSelf,
    /// A one-to-one chat with someone else.
    Direct(ServiceId),
    /// A group, by its master key (a secret: never put it in an id or a log).
    Group(GroupMasterKeyBytes),
}

impl Chat {
    /// The chat's Lunfa id. Every shape is ASCII letters, digits, '-' and ':', at most
    /// 70 characters, so `None` would be a bug; callers skip the message and log it.
    pub(crate) fn id(&self) -> Option<ChatId> {
        let text = match self {
            Self::NoteToSelf => NOTE_TO_SELF.to_owned(),
            Self::Direct(ServiceId::Aci(aci)) => {
                format!("aci:{}", uuid_of(aci.service_id_string()))
            }
            Self::Direct(ServiceId::Pni(pni)) => {
                format!("pni:{}", uuid_of(pni.service_id_string()))
            }
            Self::Group(key) => format!("group:{}", hex(&group_identifier(*key))),
        };
        ChatId::try_from(text).ok()
    }

    /// What kind of chat.
    /// The store thread holding this chat's messages. `me` is this account's ACI.
    pub(crate) fn thread(&self, me: Aci) -> Thread {
        match self {
            Self::NoteToSelf => Thread::Contact(me.into()),
            Self::Direct(person) => Thread::Contact(*person),
            Self::Group(key) => Thread::Group(*key),
        }
    }

    pub(crate) fn kind(&self) -> ChatKind {
        match self {
            Self::NoteToSelf => ChatKind::NoteToSelf,
            Self::Direct(_) => ChatKind::Direct,
            Self::Group(_) => ChatKind::Group,
        }
    }
}

/// `service_id_string` prefixes PNIs with `PNI:`; the id has its own prefix.
fn uuid_of(service_id_string: String) -> String {
    match service_id_string.strip_prefix("PNI:") {
        Some(uuid) => uuid.to_owned(),
        None => service_id_string,
    }
}

/// What a chat id says to send to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    /// Note to Self.
    NoteToSelf,
    /// A person.
    Direct(ServiceId),
    /// A group, by its public identifier; the master key must be looked up.
    Group([u8; 32]),
}

/// Reads a chat id made by [`Chat::id`]. Only the exact form [`Chat::id`] writes is
/// accepted (lower-case UUIDs and hex), so one chat never has two ids: the allow-list
/// compares ids as text.
pub(crate) fn parse_chat(id: &ChatId) -> Option<Target> {
    let text = id.as_str();
    let target = if text == NOTE_TO_SELF {
        Target::NoteToSelf
    } else if let Some(uuid) = text.strip_prefix("aci:") {
        Target::Direct(ServiceId::Aci(Aci::parse_from_service_id_string(uuid)?))
    } else if let Some(uuid) = text.strip_prefix("pni:") {
        Target::Direct(ServiceId::Pni(Pni::parse_from_service_id_string(
            &format!("PNI:{uuid}"),
        )?))
    } else {
        Target::Group(unhex32(text.strip_prefix("group:")?)?)
    };
    let canonical = match target {
        Target::NoteToSelf => NOTE_TO_SELF.to_owned(),
        Target::Direct(service_id) => Chat::Direct(service_id).id()?.to_string(),
        Target::Group(identifier) => format!("group:{}", hex(&identifier)),
    };
    (canonical == text).then_some(target)
}

/// A group's public identifier, derived from its master key as Signal does.
pub(crate) fn group_identifier(master_key: GroupMasterKeyBytes) -> [u8; 32] {
    GroupSecretParams::derive_from_master_key(GroupMasterKey::new(master_key))
        .get_group_identifier()
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

fn unhex32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let mut out = [0_u8; 32];
    let (pairs, _) = text.as_bytes().as_chunks::<2>();
    for (byte, pair) in out.iter_mut().zip(pairs) {
        let pair = std::str::from_utf8(pair).ok()?;
        *byte = u8::from_str_radix(pair, 16).ok()?;
    }
    Some(out)
}

/// A text message found in a content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Text {
    /// Where it belongs.
    pub(crate) chat: Chat,
    /// Who wrote it.
    pub(crate) author: ServiceId,
    /// Whether we wrote it (on any of our devices).
    pub(crate) from_me: bool,
    /// The text.
    pub(crate) body: String,
    /// When the author sent it (ms since the epoch, their clock). This is the envelope's
    /// timestamp, which is also the key presage's store files the message under, so a
    /// message has the same id whether it arrives live or is read back from history.
    pub(crate) sent_at_ms: u64,
}

impl Text {
    /// The message's Lunfa id: Signal names a message by its author and sent time.
    pub(crate) fn id(&self) -> Option<MessageId> {
        message_id(self.sent_at_ms, &self.author)
    }
}

/// A message id from its author and sent time: digits, ':' and a service id string (a
/// UUID, maybe after "PNI:"), so `None` would be a bug.
pub(crate) fn message_id(sent_at_ms: u64, author: &ServiceId) -> Option<MessageId> {
    MessageId::try_from(format!("{sent_at_ms}:{}", author.service_id_string())).ok()
}

/// The sent time in a message id made by [`message_id`].
pub(crate) fn message_time(id: &MessageId) -> Option<u64> {
    let (time, _author) = id.as_str().split_once(':')?;
    if time.is_empty() || !time.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    time.parse().ok()
}

/// The key presage's store files a content under: its envelope timestamp, in ms.
pub(crate) fn store_time(content: &Content) -> Option<u64> {
    u64::try_from(content.metadata.client_timestamp.timestamp_millis()).ok()
}

/// The chat a presage thread is. `me` is this account's ACI: the thread with ourselves
/// is Note to Self.
pub(crate) fn chat_of_thread(thread: &Thread, me: Aci) -> Chat {
    match thread {
        Thread::Contact(person) if *person == ServiceId::Aci(me) => Chat::NoteToSelf,
        Thread::Contact(person) => Chat::Direct(*person),
        Thread::Group(key) => Chat::Group(*key),
    }
}

/// The presage thread for a chat id, or `None` if there is none. A group is found among
/// `group_keys` (the master keys this account knows) by its public identifier.
pub(crate) fn thread_of(
    target: Target,
    me: Aci,
    group_keys: impl IntoIterator<Item = GroupMasterKeyBytes>,
) -> Option<Thread> {
    match target {
        Target::NoteToSelf => Some(Thread::Contact(me.into())),
        Target::Direct(person) => Some(Thread::Contact(person)),
        Target::Group(identifier) => group_keys
            .into_iter()
            .find(|key| group_identifier(*key) == identifier)
            .map(Thread::Group),
    }
}

/// The text message in `content`, if it holds one. `me` is this account's ACI.
///
/// It reads both what arrives and what presage's store keeps. The store keeps a text this
/// device sent as a plain data message from us, addressed to `metadata.destination`.
///
/// Reactions, deletions, edits, receipts, typing, calls, stories and messages with no
/// text (only attachments or a sticker) give `None` for now.
pub(crate) fn text(content: &Content, me: Aci) -> Option<Text> {
    let sender = content.metadata.sender;
    let me = ServiceId::Aci(me);
    let sent_at_ms = store_time(content)?;
    match &content.body {
        ContentBody::DataMessage(data) => {
            let to = content.metadata.destination;
            let direct = match sender == me {
                false => Chat::Direct(sender),
                true if to == me => Chat::NoteToSelf,
                true => Chat::Direct(to),
            };
            from_data(data, direct, sender, sender == me, sent_at_ms)
        }
        // Sync messages come only from this account's own devices; one from anyone else
        // is forged (faro's convert.rs notes GHSA-wjhx-4prr-c426), so it is dropped.
        ContentBody::SynchronizeMessage(sync) if sender == me => {
            let Some(sync_message::Content::Sent(sent)) = &sync.content else {
                return None;
            };
            let data = sent.message.as_ref()?;
            let direct = match sent.parse_destination_service_id() {
                None => Chat::NoteToSelf,
                Some(to) if to == me => Chat::NoteToSelf,
                Some(to) => Chat::Direct(to),
            };
            from_data(data, direct, me, true, sent_at_ms)
        }
        _ => None,
    }
}

fn from_data(
    data: &DataMessage,
    direct: Chat,
    author: ServiceId,
    from_me: bool,
    sent_at_ms: u64,
) -> Option<Text> {
    if data.reaction.is_some() || data.delete.is_some() {
        return None;
    }
    let body = data.body.as_deref().filter(|body| !body.is_empty())?;
    let chat = master_key(data.group_v2.as_ref()).map_or(direct, Chat::Group);
    Some(Text {
        chat,
        author,
        from_me,
        body: body.to_owned(),
        sent_at_ms,
    })
}

fn master_key(group: Option<&GroupContextV2>) -> Option<GroupMasterKeyBytes> {
    group?.master_key.as_deref()?.try_into().ok()
}

/// The text shortened to one line for the chat list.
pub(crate) fn preview(text: &str) -> String {
    let line: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(PREVIEW_MAX_CHARS + 1)
        .collect();
    if line.chars().count() > PREVIEW_MAX_CHARS {
        let mut short: String = line.chars().take(PREVIEW_MAX_CHARS - 1).collect();
        short.push('…');
        short
    } else {
        line
    }
}

/// A contact's name as Lunfa may show it: `None` if it is empty or looks like a phone
/// number (some address books store the number as the name).
pub(crate) fn display_name(name: &str) -> Option<String> {
    let name = name.trim();
    let digits = name.chars().filter(char::is_ascii_digit).count();
    let phone_like = name
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '+' | ' ' | '-' | '(' | ')' | '.'))
        && digits >= 5;
    (!name.is_empty() && !phone_like).then(|| name.to_owned())
}

#[cfg(test)]
pub(crate) mod tests {
    use presage::libsignal_service::content::Metadata;
    use presage::libsignal_service::protocol::DeviceId;
    use presage::proto::SyncMessage;
    use presage::proto::data_message::Reaction;

    use super::*;

    pub(crate) const ME: &str = "1b3c5f2e-0a6d-4c55-9f0e-7d2a1c9b8e44";
    pub(crate) const THEM: &str = "6f0c4b2e-8d1a-4c3b-9e5f-0a1b2c3d4e5f";

    pub(crate) fn aci(uuid: &str) -> Aci {
        Aci::parse_from_service_id_string(uuid).unwrap()
    }

    /// A content as the envelope brings it: its timestamp is the message's (as Signal's
    /// clients send them).
    pub(crate) fn content(sender: Aci, body: ContentBody) -> Content {
        content_to(sender, aci(ME), body)
    }

    pub(crate) fn content_to(sender: Aci, to: Aci, body: ContentBody) -> Content {
        let ms = match &body {
            ContentBody::DataMessage(d) => d.timestamp,
            ContentBody::SynchronizeMessage(SyncMessage {
                content: Some(sync_message::Content::Sent(sent)),
                ..
            }) => sent.timestamp,
            _ => None,
        }
        .unwrap_or(0);
        // From SystemTime, so the tests need no direct chrono dependency (unmaintained,
        // RUSTSEC-2026-0543).
        let at = (std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms)).into();
        Content {
            metadata: Metadata {
                sender: sender.into(),
                destination: to.into(),
                sender_device: DeviceId::new(1).unwrap(),
                pni_verified: None,
                client_timestamp: at,
                server_timestamp: at,
                needs_receipt: false,
                unidentified_sender: false,
                was_plaintext: false,
                server_guid: None,
            },
            body,
        }
    }

    pub(crate) fn data(body: &str, timestamp: u64) -> DataMessage {
        DataMessage {
            body: Some(body.to_owned()),
            timestamp: Some(timestamp),
            ..Default::default()
        }
    }

    pub(crate) fn sent_sync(to: Option<Aci>, message: DataMessage) -> ContentBody {
        ContentBody::SynchronizeMessage(SyncMessage {
            content: Some(sync_message::Content::Sent(sync_message::Sent {
                destination_service_id: to.map(|a| a.service_id_string()),
                timestamp: message.timestamp,
                message: Some(message),
                ..Default::default()
            })),
            ..Default::default()
        })
    }

    #[test]
    fn an_incoming_text_belongs_to_the_senders_chat() {
        let c = content(aci(THEM), ContentBody::DataMessage(data("hola", 5)));
        let text = text(&c, aci(ME)).unwrap();
        assert_eq!(text.chat, Chat::Direct(aci(THEM).into()));
        assert!(!text.from_me);
        assert_eq!(text.body, "hola");
        assert_eq!(text.sent_at_ms, 5);
        assert_eq!(text.chat.id().unwrap().as_str(), format!("aci:{THEM}"));
        assert_eq!(text.id().unwrap().as_str(), format!("5:{THEM}"));
    }

    #[test]
    fn a_note_to_self_from_another_of_our_devices_arrives_as_a_sent_sync() {
        for to in [Some(aci(ME)), None] {
            let c = content(aci(ME), sent_sync(to, data("nota", 7)));
            let text = text(&c, aci(ME)).unwrap();
            assert_eq!(text.chat, Chat::NoteToSelf);
            assert_eq!(text.chat.id().unwrap().as_str(), NOTE_TO_SELF);
            assert!(text.from_me);
            assert_eq!(text.sent_at_ms, 7);
        }
    }

    #[test]
    fn a_text_we_sent_to_someone_from_the_phone_lands_in_their_chat() {
        let c = content(aci(ME), sent_sync(Some(aci(THEM)), data("hi", 9)));
        let text = text(&c, aci(ME)).unwrap();
        assert_eq!(text.chat, Chat::Direct(aci(THEM).into()));
        assert!(text.from_me);
    }

    #[test]
    fn a_sync_from_someone_else_is_forged_and_dropped() {
        let c = content(aci(THEM), sent_sync(Some(aci(ME)), data("x", 1)));
        assert_eq!(text(&c, aci(ME)), None);
    }

    #[test]
    fn group_texts_belong_to_the_group_and_its_id_hides_the_key() {
        let key = [7_u8; 32];
        let mut message = data("grupo", 3);
        message.group_v2 = Some(GroupContextV2 {
            master_key: Some(key.to_vec()),
            revision: Some(1),
            ..Default::default()
        });
        let c = content(aci(THEM), ContentBody::DataMessage(message));
        let text = text(&c, aci(ME)).unwrap();
        assert_eq!(text.chat, Chat::Group(key));
        let id = text.chat.id().unwrap();
        assert!(id.as_str().starts_with("group:"));
        assert!(
            !id.as_str().contains(&hex(&key)),
            "the id must not hold the key"
        );
        assert_eq!(parse_chat(&id), Some(Target::Group(group_identifier(key))));
    }

    #[test]
    fn non_text_contents_carry_no_message() {
        let mut reaction = data("", 1);
        reaction.body = None;
        reaction.reaction = Some(Reaction::default());
        let empty = data("", 1);
        for body in [
            ContentBody::DataMessage(reaction),
            ContentBody::DataMessage(empty),
            ContentBody::SynchronizeMessage(SyncMessage::default()),
        ] {
            assert_eq!(text(&content(aci(THEM), body), aci(ME)), None);
        }
    }

    #[test]
    fn chat_ids_round_trip_and_only_the_canonical_form_parses() {
        let them = Chat::Direct(aci(THEM).into());
        assert_eq!(
            parse_chat(&them.id().unwrap()),
            Some(Target::Direct(aci(THEM).into()))
        );
        let pni = Pni::parse_from_service_id_string(&format!("PNI:{THEM}")).unwrap();
        let by_pni = Chat::Direct(pni.into());
        assert_eq!(by_pni.id().unwrap().as_str(), format!("pni:{THEM}"));
        assert_eq!(
            parse_chat(&by_pni.id().unwrap()),
            Some(Target::Direct(pni.into()))
        );
        assert_eq!(
            parse_chat(&ChatId::try_from(NOTE_TO_SELF).unwrap()),
            Some(Target::NoteToSelf)
        );
        let upper = ChatId::try_from(format!("aci:{}", THEM.to_uppercase())).unwrap();
        for bad in [upper.as_str(), "aci:nope", "group:00", "chat-1", "self"] {
            assert_eq!(parse_chat(&ChatId::try_from(bad).unwrap()), None, "{bad}");
        }
    }

    #[test]
    fn a_text_this_device_sent_is_stored_from_us_to_the_recipient() {
        let to_them = content_to(aci(ME), aci(THEM), ContentBody::DataMessage(data("yo", 4)));
        let text = text(&to_them, aci(ME)).unwrap();
        assert_eq!(text.chat, Chat::Direct(aci(THEM).into()));
        assert!(text.from_me);
        let to_me = content_to(aci(ME), aci(ME), ContentBody::DataMessage(data("nota", 6)));
        assert_eq!(text_chat(&to_me), Chat::NoteToSelf);
    }

    fn text_chat(c: &Content) -> Chat {
        text(c, aci(ME)).unwrap().chat
    }

    #[test]
    fn the_id_uses_the_envelope_time_the_store_keys_on() {
        let mut c = content(aci(THEM), ContentBody::DataMessage(data("x", 5)));
        c.metadata.client_timestamp =
            (std::time::UNIX_EPOCH + std::time::Duration::from_millis(9)).into();
        let id = text(&c, aci(ME)).unwrap().id().unwrap();
        assert_eq!(message_time(&id), Some(9));
        assert_eq!(store_time(&c), Some(9));
    }

    #[test]
    fn message_times_parse_only_from_our_ids() {
        let id = |s: &str| MessageId::try_from(s).unwrap();
        assert_eq!(message_time(&id(&format!("12:{THEM}"))), Some(12));
        assert_eq!(message_time(&id("m1")), None);
        assert_eq!(message_time(&id(":x")), None);
        assert_eq!(message_time(&id("-1:x")), None);
        assert_eq!(message_time(&id("99999999999999999999999:x")), None);
    }

    #[test]
    fn threads_and_chats_map_both_ways() {
        let key = [3_u8; 32];
        let me = aci(ME);
        assert_eq!(
            chat_of_thread(&Thread::Contact(me.into()), me),
            Chat::NoteToSelf
        );
        assert_eq!(
            chat_of_thread(&Thread::Contact(aci(THEM).into()), me),
            Chat::Direct(aci(THEM).into())
        );
        assert_eq!(chat_of_thread(&Thread::Group(key), me), Chat::Group(key));
        assert_eq!(
            thread_of(Target::NoteToSelf, me, []),
            Some(Thread::Contact(me.into()))
        );
        let group = Target::Group(group_identifier(key));
        assert_eq!(
            thread_of(group, me, [[1; 32], key]),
            Some(Thread::Group(key))
        );
        assert_eq!(thread_of(group, me, [[1; 32]]), None);
    }

    #[test]
    fn previews_are_one_short_line() {
        assert_eq!(preview("a\n  b\tc"), "a b c");
        let long = "x".repeat(PREVIEW_MAX_CHARS + 10);
        let short = preview(&long);
        assert_eq!(short.chars().count(), PREVIEW_MAX_CHARS);
        assert!(short.ends_with('…'));
        assert_eq!(
            preview(&"y".repeat(PREVIEW_MAX_CHARS)).chars().count(),
            PREVIEW_MAX_CHARS
        );
    }

    #[test]
    fn names_that_look_like_phone_numbers_are_not_shown() {
        assert_eq!(display_name("Ana"), Some("Ana".into()));
        assert_eq!(display_name("  "), None);
        assert_eq!(display_name("+31 6 1234 5678"), None);
        assert_eq!(display_name("(020) 123-4567"), None);
        assert_eq!(display_name("R2-D2"), Some("R2-D2".into()));
    }
}
