//! `LoadMessages` windows through the core (#41): `after` scrolls down after a jump,
//! `around` jumps to a message (the one a reply quotes), and each says whether older and
//! newer messages exist beyond it.

#![cfg(test)]

use lunfa_core::{
    AccountId, ChatId, Command, DEMO_ACCOUNT, DEMO_EXAMPLE_CHAT, ErrorCode, Event, FakeBackend,
    Message, MessageId, RequestId, SendAllowList, dispatch,
};

struct Page {
    ids: Vec<MessageId>,
    has_more: bool,
    has_newer: bool,
}

fn load(
    backend: &FakeBackend,
    before: Option<&MessageId>,
    after: Option<&MessageId>,
    around: Option<&MessageId>,
    limit: u32,
) -> Event {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .unwrap();
    let command = Command::LoadMessages {
        request_id: RequestId(1),
        account: AccountId::try_from(DEMO_ACCOUNT).unwrap(),
        chat: ChatId::try_from(DEMO_EXAMPLE_CHAT).unwrap(),
        before: before.cloned(),
        after: after.cloned(),
        around: around.cloned(),
        limit,
    };
    rt.block_on(dispatch(
        backend,
        &SendAllowList::default(),
        command,
        &mut |_| {},
    ))
}

fn page(event: Event) -> Page {
    match event {
        Event::Messages {
            messages,
            has_more,
            has_newer,
            ..
        } => Page {
            ids: messages.into_iter().map(|m: Message| m.id).collect(),
            has_more,
            has_newer,
        },
        other => panic!("expected messages, got {other:?}"),
    }
}

/// Every message of the demo chat, oldest first.
fn all(backend: &FakeBackend) -> Vec<MessageId> {
    let p = page(load(backend, None, None, None, 500));
    assert!(!p.has_more && !p.has_newer);
    assert!(
        p.ids.len() >= 6,
        "the demo chat needs a few messages for these tests"
    );
    p.ids
}

#[test]
fn around_puts_the_message_in_the_middle() {
    let backend = FakeBackend::demo_static();
    let ids = all(&backend);
    let mid = ids.len() / 2;
    let p = page(load(&backend, None, None, Some(&ids[mid]), 4));
    assert_eq!(p.ids, ids[mid - 2..mid + 2]);
    assert!(p.has_more);
    assert!(p.has_newer);
}

#[test]
fn around_the_oldest_and_newest_says_nothing_lies_beyond() {
    let backend = FakeBackend::demo_static();
    let ids = all(&backend);
    let n = ids.len();

    let first = page(load(&backend, None, None, Some(&ids[0]), 4));
    assert_eq!(first.ids, ids[..2]);
    assert!(!first.has_more);
    assert!(first.has_newer);

    let last = page(load(&backend, None, None, Some(&ids[n - 1]), 4));
    assert_eq!(last.ids, ids[n - 3..]);
    assert!(last.has_more);
    assert!(!last.has_newer);
}

#[test]
fn around_with_a_limit_of_one_is_just_the_message() {
    let backend = FakeBackend::demo_static();
    let ids = all(&backend);
    let p = page(load(&backend, None, None, Some(&ids[1]), 1));
    assert_eq!(p.ids, ids[1..2]);
    assert!(p.has_more);
    assert!(p.has_newer);

    let p = page(load(&backend, None, None, Some(&ids[0]), 1));
    assert!(!p.has_more);
}

#[test]
fn after_scrolls_down_without_repeating_the_anchor() {
    let backend = FakeBackend::demo_static();
    let ids = all(&backend);
    let n = ids.len();

    let p = page(load(&backend, None, Some(&ids[0]), None, 2));
    assert_eq!(p.ids, ids[1..3]);
    assert!(p.has_more);
    assert!(p.has_newer);

    let p = page(load(&backend, None, Some(&ids[n - 3]), None, 10));
    assert_eq!(p.ids, ids[n - 2..]);
    assert!(!p.has_newer);

    let p = page(load(&backend, None, Some(&ids[n - 1]), None, 10));
    assert!(p.ids.is_empty());
    assert!(!p.has_newer);
}

#[test]
fn before_says_newer_messages_exist() {
    let backend = FakeBackend::demo_static();
    let ids = all(&backend);
    let n = ids.len();
    let p = page(load(&backend, Some(&ids[n - 1]), None, None, 2));
    assert_eq!(p.ids, ids[n - 3..n - 1]);
    assert!(p.has_newer);
}

#[test]
fn two_anchors_at_once_are_refused() {
    let backend = FakeBackend::demo_static();
    let ids = all(&backend);
    for (before, after, around) in [
        (Some(&ids[1]), Some(&ids[2]), None),
        (Some(&ids[1]), None, Some(&ids[2])),
        (None, Some(&ids[1]), Some(&ids[2])),
    ] {
        match load(&backend, before, after, around, 5) {
            Event::Error { code, .. } => assert_eq!(code, ErrorCode::InvalidCommand),
            other => panic!("expected an error, got {other:?}"),
        }
    }
}

#[test]
fn an_unknown_anchor_is_not_found() {
    let backend = FakeBackend::demo_static();
    let nope = MessageId::try_from("no-such-message").unwrap();
    for (after, around) in [(Some(&nope), None), (None, Some(&nope))] {
        match load(&backend, None, after, around, 5) {
            Event::Error { code, .. } => assert_eq!(code, ErrorCode::NotFound),
            other => panic!("expected an error, got {other:?}"),
        }
    }
}

#[test]
fn has_newer_is_left_out_of_the_json_when_false() {
    let backend = FakeBackend::demo_static();
    let json = serde_json::to_value(load(&backend, None, None, None, 2)).unwrap();
    assert!(json.get("has_newer").is_none());
    let ids = all(&backend);
    let json = serde_json::to_value(load(&backend, None, None, Some(&ids[0]), 2)).unwrap();
    assert_eq!(json["has_newer"], true);
}
