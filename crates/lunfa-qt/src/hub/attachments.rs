//! Pictures: thumbnails in the timeline and the picture viewer (#33).

use super::*;

/// What a picture's tile or the viewer says when its bytes could not be loaded.
pub(super) fn attachment_problem_text(code: ErrorCode) -> String {
    match code {
        ErrorCode::TooLarge => "Too large to show here",
        ErrorCode::Unsupported => "Can't show this here yet",
        ErrorCode::NotFound => "No longer available",
        _ => "Couldn't load",
    }
    .to_owned()
}

pub(super) fn attachment_thumbnail(hub: &mut UiHub, message: String, attachment: String) -> String {
    let Some(key) = hub.picture_key(&message, &attachment) else {
        return String::new();
    };
    if let Some(url) = hub.thumbnails.get(&key) {
        return url.to_owned();
    }
    if !hub.attachment_problems.contains_key(&key) {
        hub.request_attachment(key, AttachmentVariant::Thumbnail);
    }
    String::new()
}

pub(super) fn attachment_problem(hub: &mut UiHub, message: String, attachment: String) -> String {
    hub.picture_key(&message, &attachment)
        .and_then(|key| hub.attachment_problems.get(&key).cloned())
        .unwrap_or_default()
}

pub(super) fn retry_attachment(hub: &mut UiHub, message: String, attachment: String) {
    if let Some(key) = hub.picture_key(&message, &attachment) {
        hub.attachment_problems.remove(&key);
        hub.request_attachment(key, AttachmentVariant::Thumbnail);
    }
}

pub(super) fn open_picture(hub: &mut UiHub, message: String, attachment: String) {
    let Some(key) = hub.picture_key(&message, &attachment) else {
        return;
    };
    let summary = hub
        .timeline
        .find(&key.1)
        .and_then(|m| m.attachments.iter().find(|a| a.id == key.2).cloned());
    let (width, height, color) = summary.map_or((0, 0, String::new()), |a| {
        let size = |v: Option<u32>| v.and_then(|v| i32::try_from(v).ok()).unwrap_or(0);
        (
            size(a.width),
            size(a.height),
            a.blurhash
                .as_deref()
                .and_then(crate::attachments::blurhash_color)
                .unwrap_or_default(),
        )
    });
    hub.viewer_open = true;
    hub.viewer_source = String::new();
    hub.viewer_preview = hub
        .thumbnails
        .get(&key)
        .map(str::to_owned)
        .unwrap_or_default();
    hub.viewer_problem = String::new();
    hub.viewer_width = width;
    hub.viewer_height = height;
    hub.viewer_color = color;
    hub.viewer = Some(key.clone());
    hub.viewer_changed();
    hub.request_attachment(key, AttachmentVariant::Full);
}

pub(super) fn close_viewer(hub: &mut UiHub) {
    if hub.viewer.is_none() && !hub.viewer_open {
        return;
    }
    hub.viewer = None;
    hub.viewer_open = false;
    hub.viewer_source = String::new();
    hub.viewer_preview = String::new();
    hub.viewer_problem = String::new();
    hub.viewer_width = 0;
    hub.viewer_height = 0;
    hub.viewer_color = String::new();
    hub.viewer_changed();
}

impl UiHub {
    /// The key of a picture in the open chat, or `None` if `message` is not loaded,
    /// has no such attachment, or it is not a picture the window draws.
    pub(super) fn picture_key(&self, message: &str, attachment: &str) -> Option<ThumbnailKey> {
        let message = MessageId::try_from(message).ok()?;
        let attachment = AttachmentId::try_from(attachment).ok()?;
        let found = self.timeline.find(&message)?;
        let summary = found.attachments.iter().find(|a| a.id == attachment)?;
        crate::attachments::is_picture(summary).then(|| (found.chat.clone(), message, attachment))
    }

    /// Asks the core for an attachment's bytes, unless that request is already out.
    pub(super) fn request_attachment(&mut self, key: ThumbnailKey, variant: AttachmentVariant) {
        let Some(account) = self.account.clone() else {
            return;
        };
        let asked = self.pending.values().any(|p| {
            matches!(p, Pending::Attachment { key: k, variant: v } if k == &key && *v == variant)
        });
        if asked {
            return;
        }
        let request_id = self.request_id();
        let (chat, message, attachment) = key.clone();
        self.pending
            .insert(request_id, Pending::Attachment { key, variant });
        self.submit(Command::LoadAttachment {
            request_id,
            account,
            chat,
            message,
            attachment,
            variant,
        });
    }

    /// An attachment's bytes arrived: `url` is `None` if they are not a picture the
    /// window draws.
    pub(super) fn attachment_arrived(
        &mut self,
        key: ThumbnailKey,
        variant: AttachmentVariant,
        url: Option<String>,
    ) {
        let Some(url) = url else {
            self.attachment_failed(key, variant, String::from("Can't show this picture type"));
            return;
        };
        match variant {
            AttachmentVariant::Thumbnail => {
                self.attachment_problems.remove(&key);
                self.thumbnails.insert(key.clone(), url.clone());
                if self.viewer.as_ref() == Some(&key) && self.viewer_preview.is_empty() {
                    self.viewer_preview = url.clone();
                    self.viewer_changed();
                }
                let (_, message, attachment) = key;
                self.attachment_loaded(
                    message.as_str().to_owned(),
                    attachment.as_str().to_owned(),
                    url,
                    String::new(),
                );
            }
            AttachmentVariant::Full => {
                if self.viewer.as_ref() == Some(&key) {
                    self.viewer_source = url;
                    self.viewer_problem = String::new();
                    self.viewer_changed();
                }
            }
        }
    }

    pub(super) fn attachment_failed(
        &mut self,
        key: ThumbnailKey,
        variant: AttachmentVariant,
        problem: String,
    ) {
        match variant {
            AttachmentVariant::Thumbnail => {
                self.attachment_problems
                    .insert(key.clone(), problem.clone());
                let (_, message, attachment) = key;
                self.attachment_loaded(
                    message.as_str().to_owned(),
                    attachment.as_str().to_owned(),
                    String::new(),
                    problem,
                );
            }
            AttachmentVariant::Full => {
                if self.viewer.as_ref() == Some(&key) {
                    self.viewer_problem = problem;
                    self.viewer_changed();
                }
            }
        }
    }
}
