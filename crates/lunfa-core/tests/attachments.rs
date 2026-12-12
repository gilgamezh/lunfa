//! `load_attachment` through the core (#61): the bytes come back as base64, anything over
//! the cap is refused, and a backend without attachment support says so.

#![cfg(test)]

use lunfa_core::{
    ATTACHMENT_DATA_MAX_BYTES, AccountId, AccountSummary, AttachmentBytes, AttachmentId,
    AttachmentVariant, Backend, BackendError, ChatId, ChatSummary, Command, DEMO_ACCOUNT,
    DEMO_ATTACHMENT, DEMO_ATTACHMENT_CHAT, DEMO_ATTACHMENT_MESSAGE, ErrorCode, Event, FakeBackend,
    Message, MessageId, MessagePage, RequestId, SendAllowList, Server, dispatch,
};

/// Answers every load with `len` bytes of `x`, or answers nothing else.
#[derive(Debug)]
struct Sized(usize);

impl Backend for Sized {
    fn name(&self) -> &'static str {
        "sized"
    }
    fn server(&self) -> Option<Server> {
        None
    }
    async fn accounts(&self) -> Result<Vec<AccountSummary>, BackendError> {
        Ok(Vec::new())
    }
    async fn link_device(
        &self,
        _: &str,
        _: &mut dyn FnMut(String),
    ) -> Result<AccountSummary, BackendError> {
        Err(BackendError::unsupported("not here"))
    }
    async fn chats(&self, _: &AccountId) -> Result<Vec<ChatSummary>, BackendError> {
        Ok(Vec::new())
    }
    async fn messages(
        &self,
        _: &AccountId,
        _: &ChatId,
        _: Option<&MessageId>,
        _: u32,
    ) -> Result<MessagePage, BackendError> {
        Err(BackendError::unsupported("not here"))
    }
    async fn send_text(&self, _: &AccountId, _: &ChatId, _: &str) -> Result<Message, BackendError> {
        Err(BackendError::unsupported("not here"))
    }
    async fn mark_read(
        &self,
        _: &AccountId,
        _: &ChatId,
        _: &MessageId,
    ) -> Result<(), BackendError> {
        Err(BackendError::unsupported("not here"))
    }
    async fn load_attachment(
        &self,
        _: &AccountId,
        _: &ChatId,
        _: &MessageId,
        _: &AttachmentId,
        _: AttachmentVariant,
    ) -> Result<AttachmentBytes, BackendError> {
        Ok(AttachmentBytes {
            content_type: "application/octet-stream".into(),
            data: vec![b'x'; self.0],
        })
    }
}

/// A backend that keeps the trait's default `load_attachment`.
#[derive(Debug)]
struct Plain(Sized);

impl Backend for Plain {
    fn name(&self) -> &'static str {
        "plain"
    }
    fn server(&self) -> Option<Server> {
        None
    }
    async fn accounts(&self) -> Result<Vec<AccountSummary>, BackendError> {
        self.0.accounts().await
    }
    async fn link_device(
        &self,
        name: &str,
        on_url: &mut dyn FnMut(String),
    ) -> Result<AccountSummary, BackendError> {
        self.0.link_device(name, on_url).await
    }
    async fn chats(&self, account: &AccountId) -> Result<Vec<ChatSummary>, BackendError> {
        self.0.chats(account).await
    }
    async fn messages(
        &self,
        a: &AccountId,
        c: &ChatId,
        b: Option<&MessageId>,
        l: u32,
    ) -> Result<MessagePage, BackendError> {
        self.0.messages(a, c, b, l).await
    }
    async fn send_text(&self, a: &AccountId, c: &ChatId, t: &str) -> Result<Message, BackendError> {
        self.0.send_text(a, c, t).await
    }
    async fn mark_read(
        &self,
        a: &AccountId,
        c: &ChatId,
        m: &MessageId,
    ) -> Result<(), BackendError> {
        self.0.mark_read(a, c, m).await
    }
}

fn load(variant: AttachmentVariant) -> Command {
    Command::LoadAttachment {
        request_id: RequestId(9),
        account: AccountId::try_from(DEMO_ACCOUNT).unwrap(),
        chat: ChatId::try_from(DEMO_ATTACHMENT_CHAT).unwrap(),
        message: MessageId::try_from(DEMO_ATTACHMENT_MESSAGE).unwrap(),
        attachment: AttachmentId::try_from(DEMO_ATTACHMENT).unwrap(),
        variant,
    }
}

fn run(backend: &impl Backend, command: Command) -> Event {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .unwrap();
    rt.block_on(dispatch(
        backend,
        &SendAllowList::default(),
        command,
        &mut |_| {},
    ))
}

fn code(event: &Event) -> ErrorCode {
    match event {
        Event::Error { code, .. } => *code,
        other => panic!("expected an error, got {:?}", other.kind()),
    }
}

#[test]
fn bytes_come_back_as_base64_with_the_command_s_ids() {
    let event = run(&Sized(4), load(AttachmentVariant::Full));
    let Event::AttachmentData {
        request_id,
        attachment,
        variant,
        content_type,
        data,
        ..
    } = event
    else {
        panic!("{:?}", event.kind());
    };
    assert_eq!(request_id, RequestId(9));
    assert_eq!(attachment.as_str(), DEMO_ATTACHMENT);
    assert_eq!(variant, AttachmentVariant::Full);
    assert_eq!(content_type, "application/octet-stream");
    assert_eq!(data, "eHh4eA==");
}

#[test]
fn bytes_over_the_cap_are_refused_as_too_large() {
    let cap = usize::try_from(ATTACHMENT_DATA_MAX_BYTES).unwrap();
    assert!(matches!(
        run(&Sized(cap), load(AttachmentVariant::Full)),
        Event::AttachmentData { .. }
    ));
    let event = run(&Sized(cap + 1), load(AttachmentVariant::Full));
    assert_eq!(code(&event), ErrorCode::TooLarge);
}

#[test]
fn a_backend_without_attachments_answers_unsupported() {
    let event = run(&Plain(Sized(1)), load(AttachmentVariant::Thumbnail));
    assert_eq!(code(&event), ErrorCode::Unsupported);
}

#[test]
fn the_demo_answers_a_png_thumbnail() {
    let event = run(
        &FakeBackend::demo_static(),
        load(AttachmentVariant::Thumbnail),
    );
    let Event::AttachmentData {
        content_type, data, ..
    } = event
    else {
        panic!("{:?}", event.kind());
    };
    assert_eq!(content_type, "image/png");
    // "\x89PNG\r\n\x1a\n" in base64.
    assert!(data.starts_with("iVBORw0KGgo"), "not a PNG");
}
