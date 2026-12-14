use super::*;
use crate::db::{APP_DB_FILE, DbKey, NewAttachment, NewChat, NewMessage, RecipientId};

async fn open(dir: &tempfile::TempDir) -> AppDb {
    AppDb::open(&dir.path().join(APP_DB_FILE), &DbKey::from_bytes([9; 32]))
        .await
        .unwrap()
}

fn chat_id(s: &str) -> ChatId {
    ChatId::try_from(s).unwrap()
}

fn msg_id(s: &str) -> MessageId {
    MessageId::try_from(s).unwrap()
}

async fn chat(db: &AppDb, id: &str, kind: ChatKind, title: &str) {
    db.save_chat(&NewChat {
        id: chat_id(id),
        kind,
        title: title.into(),
    })
    .await
    .unwrap();
}

fn text(chat: &str, author: &str, sent_at_ms: u64, body: &str) -> NewMessage {
    NewMessage {
        id: msg_id(&format!("{sent_at_ms}:{author}")),
        chat: chat_id(chat),
        author: RecipientId::try_from(author).unwrap(),
        from_me: author == "aci:me",
        sent_at_ms,
        received_at_ms: sent_at_ms,
        body: (!body.is_empty()).then(|| body.to_owned()),
        status: (author == "aci:me").then_some(MessageStatus::Sent),
        attachments: Vec::new(),
    }
}

fn attachment(content_type: &str, voice_note: bool) -> NewAttachment {
    NewAttachment {
        content_type: content_type.into(),
        size_bytes: 2048,
        width: Some(640),
        height: Some(480),
        blurhash: Some("LEHV6nWB2yk8pyo0adR*.7kCMdnj".into()),
        file_name: None,
        voice_note,
        state: AttachmentState::NotDownloaded,
        pointer: Some(vec![1, 2, 3]),
    }
}

#[tokio::test]
async fn an_empty_database_has_no_chats() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(&dir).await;
    assert!(db.chats().await.unwrap().is_empty());
    db.close().await;
}

#[tokio::test]
async fn the_chat_list_is_newest_first_with_previews_and_unread_counts() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(&dir).await;
    chat(&db, "aci:ana", ChatKind::Direct, "Ana").await;
    chat(&db, "group:asado", ChatKind::Group, "Asado").await;
    chat(&db, "aci:me", ChatKind::NoteToSelf, "Note to Self").await;

    db.save_message(&text("aci:ana", "aci:ana", 10, "hola"))
        .await
        .unwrap();
    db.save_message(&text("aci:ana", "aci:ana", 20, "¿venís\n  el   sábado?"))
        .await
        .unwrap();
    db.save_message(&text("group:asado", "aci:me", 30, "llevo el vino"))
        .await
        .unwrap();
    let mut photo = text("group:asado", "aci:beto", 40, "");
    photo.attachments = vec![attachment("image/jpeg", false)];
    db.save_message(&photo).await.unwrap();
    db.mark_read(&chat_id("aci:ana"), 10).await.unwrap();

    let chats = db.chats().await.unwrap();
    let rows: Vec<_> = chats
        .iter()
        .map(|c| {
            (
                c.id.as_str(),
                c.kind,
                c.last_message_preview.as_deref(),
                c.last_activity_ms,
                c.unread_count,
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("group:asado", ChatKind::Group, Some("Photo"), 40, 1),
            (
                "aci:ana",
                ChatKind::Direct,
                Some("¿venís el sábado?"),
                20,
                1
            ),
            ("aci:me", ChatKind::NoteToSelf, None, 0, 0),
        ]
    );
    assert_eq!(chats.first().unwrap().title, "Asado");
    db.close().await;
}

#[tokio::test]
async fn previews_name_voice_notes_and_files_and_cut_long_text() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(&dir).await;
    chat(&db, "aci:a", ChatKind::Direct, "A").await;
    chat(&db, "aci:b", ChatKind::Direct, "B").await;
    chat(&db, "aci:c", ChatKind::Direct, "C").await;
    let mut voice = text("aci:a", "aci:a", 1, "");
    voice.attachments = vec![attachment("audio/aac", true)];
    db.save_message(&voice).await.unwrap();
    let mut file = text("aci:b", "aci:b", 2, " ");
    file.attachments = vec![attachment("application/pdf", false)];
    db.save_message(&file).await.unwrap();
    db.save_message(&text("aci:c", "aci:c", 3, &"y".repeat(500)))
        .await
        .unwrap();

    let chats = db.chats().await.unwrap();
    let preview_of = |id: &str| {
        chats
            .iter()
            .find(|c| c.id.as_str() == id)
            .and_then(|c| c.last_message_preview.clone())
            .unwrap()
    };
    assert_eq!(preview_of("aci:a"), "Voice message");
    assert_eq!(preview_of("aci:b"), "File");
    let long = preview_of("aci:c");
    assert_eq!(long.chars().count(), PREVIEW_MAX_CHARS);
    assert!(long.ends_with('…'));
    db.close().await;
}

#[tokio::test]
async fn timeline_pages_walk_back_oldest_first() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(&dir).await;
    chat(&db, "aci:ana", ChatKind::Direct, "Ana").await;
    db.save_recipient(&RecipientId::try_from("aci:ana").unwrap(), "Ana")
        .await
        .unwrap();
    for t in 1..=5 {
        let author = if t % 2 == 0 { "aci:me" } else { "aci:ana" };
        db.save_message(&text("aci:ana", author, t * 10, &format!("m{t}")))
            .await
            .unwrap();
    }
    let ana = chat_id("aci:ana");
    let texts = |page: &MessagePage| -> Vec<String> {
        page.messages.iter().map(|m| m.text.clone()).collect()
    };

    let newest = db.messages(&ana, None, 2).await.unwrap();
    assert_eq!(texts(&newest), ["m4", "m5"]);
    assert!(newest.has_more);
    let first = newest.messages.first().unwrap().id.clone();

    let older = db.messages(&ana, Some(&first), 2).await.unwrap();
    assert_eq!(texts(&older), ["m2", "m3"]);
    assert!(older.has_more);
    let first = older.messages.first().unwrap().id.clone();

    let oldest = db.messages(&ana, Some(&first), 2).await.unwrap();
    assert_eq!(texts(&oldest), ["m1"]);
    assert!(!oldest.has_more);

    // Exactly the rest: no more after it.
    let all = db.messages(&ana, None, 5).await.unwrap();
    assert_eq!(all.messages.len(), 5);
    assert!(!all.has_more);

    // Names for others' messages; status only for ours.
    let m1 = oldest.messages.first().unwrap();
    assert_eq!(
        (m1.from_me, m1.sender_name.as_deref(), m1.status),
        (false, Some("Ana"), None)
    );
    let m2 = older.messages.first().unwrap();
    assert_eq!(
        (m2.from_me, m2.sender_name.as_deref(), m2.status),
        (true, None, Some(MessageStatus::Sent))
    );
    assert_eq!(m2.chat, ana);
    db.close().await;
}

#[tokio::test]
async fn messages_with_the_same_time_keep_their_arrival_order_across_pages() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(&dir).await;
    chat(&db, "group:g", ChatKind::Group, "G").await;
    for author in ["aci:a", "aci:b", "aci:c"] {
        db.save_message(&text("group:g", author, 100, author))
            .await
            .unwrap();
    }
    let g = chat_id("group:g");
    let newest = db.messages(&g, None, 1).await.unwrap();
    assert_eq!(newest.messages.first().unwrap().text, "aci:c");
    let rest = db
        .messages(&g, Some(&newest.messages.first().unwrap().id), 10)
        .await
        .unwrap();
    let texts: Vec<_> = rest.messages.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(texts, ["aci:a", "aci:b"]);
    db.close().await;
}

#[tokio::test]
async fn attachments_come_back_in_order_on_their_own_message() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(&dir).await;
    chat(&db, "aci:ana", ChatKind::Direct, "Ana").await;
    let mut album = text("aci:ana", "aci:ana", 10, "fotos");
    album.attachments = vec![
        attachment("image/jpeg", false),
        attachment("image/png", false),
    ];
    db.save_message(&album).await.unwrap();
    db.save_message(&text("aci:ana", "aci:ana", 20, "lindas, no?"))
        .await
        .unwrap();
    db.set_attachment_state(&msg_id("10:aci:ana"), 1, AttachmentState::Ready)
        .await
        .unwrap();

    let page = db.messages(&chat_id("aci:ana"), None, 10).await.unwrap();
    let [first, second] = page.messages.as_slice() else {
        panic!("expected two messages, got {}", page.messages.len());
    };
    assert!(second.attachments.is_empty());
    let got: Vec<_> = first
        .attachments
        .iter()
        .map(|a| (a.id.as_str(), a.content_type.as_str(), a.state))
        .collect();
    assert_eq!(
        got,
        [
            ("0", "image/jpeg", AttachmentState::NotDownloaded),
            ("1", "image/png", AttachmentState::Ready),
        ]
    );
    let a = first.attachments.first().unwrap();
    assert_eq!(
        (a.size_bytes, a.width, a.height, a.voice_note),
        (2048, Some(640), Some(480), false)
    );
    db.close().await;
}

#[tokio::test]
async fn an_unknown_chat_or_anchor_is_not_found() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(&dir).await;
    chat(&db, "aci:ana", ChatKind::Direct, "Ana").await;
    chat(&db, "aci:beto", ChatKind::Direct, "Beto").await;
    db.save_message(&text("aci:beto", "aci:beto", 10, "hola"))
        .await
        .unwrap();

    let err = db
        .messages(&chat_id("aci:nadie"), None, 10)
        .await
        .unwrap_err();
    assert!(matches!(err, DbError::NotFound("chat")), "{err:?}");
    // A message from another chat is not an anchor in this one.
    let err = db
        .messages(&chat_id("aci:ana"), Some(&msg_id("10:aci:beto")), 10)
        .await
        .unwrap_err();
    assert!(matches!(err, DbError::NotFound("message")), "{err:?}");
    // A known chat with no messages is an empty page, not an error.
    let page = db.messages(&chat_id("aci:ana"), None, 10).await.unwrap();
    assert!(page.messages.is_empty() && !page.has_more);
    db.close().await;
}

#[tokio::test]
async fn what_was_written_survives_a_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(&dir).await;
    chat(&db, "aci:ana", ChatKind::Direct, "Ana").await;
    db.save_message(&text("aci:ana", "aci:ana", 10, "hola"))
        .await
        .unwrap();
    let before = (
        db.chats().await.unwrap(),
        db.messages(&chat_id("aci:ana"), None, 10).await.unwrap(),
    );
    db.close().await;

    let db = open(&dir).await;
    let after = (
        db.chats().await.unwrap(),
        db.messages(&chat_id("aci:ana"), None, 10).await.unwrap(),
    );
    assert_eq!(before, after);
    db.close().await;
}
