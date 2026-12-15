//! Desktop notifications, the tray message and the notification settings.

use super::*;

/// How long a notification draws attention to the window, as Telegram Desktop does it
/// (`window/notifications_manager.cpp`): until the window is activated, except on macOS,
/// where that would bounce the Dock icon until then; there it bounces once.
const ATTENTION_MSEC: i32 = if cfg!(target_os = "macos") { 1000 } else { 0 };

/// Shows nothing: until the desktop's notifier is set, and where there is none.
#[derive(Debug)]
pub(super) struct NoNotifier;

impl Notifier for NoNotifier {
    fn apply(&self, ops: Vec<NotifyOp>) {
        if !ops.is_empty() {
            tracing::debug!(
                count = ops.len(),
                "no notifier: dropping notification changes"
            );
        }
    }
}

pub(super) fn set_notification_privacy(hub: &mut UiHub, name: String) {
    let Some(privacy) = Privacy::from_name(&name) else {
        tracing::warn!("unknown notification privacy level; keeping the current one");
        return;
    };
    if privacy == hub.notifications.prefs().privacy {
        return;
    }
    let ops = hub.notifications.set_privacy(privacy);
    hub.notifier.apply(ops);
    update!(
        hub.notification_privacy = privacy.as_str().to_owned(),
        notification_privacy_changed
    );
    (hub.save_settings)(Change::Prefs(hub.notifications.prefs()));
}

pub(super) fn set_notifications_enabled(hub: &mut UiHub, enabled: bool) {
    if enabled == hub.notifications.prefs().enabled {
        return;
    }
    let ops = hub.notifications.set_enabled(enabled);
    hub.notifier.apply(ops);
    update!(
        hub.notifications_enabled = enabled,
        notifications_enabled_changed
    );
    (hub.save_settings)(Change::Prefs(hub.notifications.prefs()));
}

pub(super) fn set_draw_attention(hub: &mut UiHub, draw_attention: bool) {
    if draw_attention == hub.notifications.prefs().draw_attention {
        return;
    }
    hub.notifications.set_draw_attention(draw_attention);
    update!(hub.draw_attention = draw_attention, draw_attention_changed);
    (hub.save_settings)(Change::Prefs(hub.notifications.prefs()));
}

pub(super) fn set_notification_sound(hub: &mut UiHub, sound: bool) {
    if sound == hub.notifications.prefs().sound {
        return;
    }
    hub.notifications.set_sound(sound);
    update!(hub.notification_sound = sound, notification_sound_changed);
    (hub.save_settings)(Change::Prefs(hub.notifications.prefs()));
}

pub(super) fn set_badge_count(hub: &mut UiHub, name: String) {
    let Some(badge) = BadgeCount::from_name(&name) else {
        tracing::warn!("unknown badge count; keeping the current one");
        return;
    };
    if badge == hub.notifications.prefs().badge {
        return;
    }
    hub.notifications.set_badge(badge);
    update!(
        hub.badge_count = badge.as_str().to_owned(),
        badge_count_changed
    );
    hub.sync_chat_count();
    (hub.save_settings)(Change::Prefs(hub.notifications.prefs()));
}

pub(super) fn tray_message_clicked(hub: &mut UiHub) {
    if let Some(group) = hub.tray_group.take() {
        hub.notification_activated(&group);
    }
}

impl UiHub {
    /// Notifies about `message` unless it is ours or its chat is on screen. Before the
    /// queue is drained [`Notifications`] says no.
    pub(super) fn maybe_notify(&mut self, account: &AccountId, message: &Message) {
        let shown = self.account.as_ref() == Some(account);
        if message.from_me || (shown && self.viewing && self.timeline.chat() == Some(&message.chat))
        {
            return;
        }
        let fallback = message.sender_name.as_deref().unwrap_or("New chat");
        let label = self.account_label(account);
        let list = if shown {
            Some(&self.chats)
        } else {
            self.others.get(account)
        };
        let info = match list.and_then(|l| l.get(&message.chat)) {
            Some(chat) => ChatInfo {
                title: &chat.title,
                kind: chat.kind,
                account: label.as_deref(),
            },
            None => ChatInfo {
                title: fallback,
                kind: ChatKind::Direct,
                account: label.as_deref(),
            },
        };
        if let Some(alert) = self.notifications.incoming(account, info, message) {
            if let Some(show) = alert.show {
                self.notifier.apply(vec![show]);
            }
            if alert.attention {
                self.attention_requested(ATTENTION_MSEC);
            }
        }
    }

    /// A notification was clicked: close it, open its chat and bring the window up.
    pub(crate) fn notification_activated(&mut self, group: &Group) {
        tracing::info!("a notification was clicked; opening its chat");
        self.notifications.dismissed(group);
        // Some servers (dunst) leave a clicked notification up until it times out.
        self.notifier.apply(vec![NotifyOp::Close(group.clone())]);
        if let Group::Chat(account, chat) = group {
            if self.account.as_ref() != Some(account) && self.account_ids.contains(account) {
                self.use_account(Some(account.clone()));
            }
            if self.chats.get(chat).is_some() {
                self.open_chat(chat.as_str().to_owned());
            }
        }
        self.raise_requested();
    }

    /// The desktop closed a notification (dismissed, or timed out where the server
    /// removes them): its count starts again. Only the D-Bus notifier reports closes.
    #[cfg(target_os = "linux")]
    pub(crate) fn notification_closed(&mut self, group: &Group) {
        self.notifications.dismissed(group);
    }

    /// Shows a notification as the tray icon's message ([`crate::desktop::TrayNotifier`]).
    pub(crate) fn show_tray_message(&mut self, toast: Toast) {
        self.tray_group = Some(toast.group);
        self.tray_message(toast.title, toast.body);
    }
}

impl UiHub {
    /// Sends notifications here from now on (the desktop's, once the hub has a thread
    /// handle to give it).
    pub(crate) fn set_notifier(&mut self, notifier: Box<dyn Notifier>) {
        update!(
            self.sound_available = notifier.controls_sound(),
            sound_available_changed
        );
        self.notifier = notifier;
    }
}
