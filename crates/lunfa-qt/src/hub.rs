//! `UiHub`: the one object QML talks to.
//!
//! - QML calls slots; each slot builds a core [`Command`] and queues it with `try_submit`.
//!   It never blocks and never does I/O (research/qt-bridges-best-practices.md §5).
//! - Core [`Event`]s arrive in batches on the Qt thread through [`UiHub::apply_events`],
//!   which updates properties and emits their notify signals.
//! - The chat list and the open chat's messages are list models. The hub decides what
//!   changes ([`ChatList`], [`Timeline`]) and hands the changes to a [`ModelSink`], which
//!   applies them after the hub's borrow ends (see `models.rs`).
//! - Desktop notifications: [`Notifications`] decides, a [`Notifier`] shows them. The hub
//!   says which messages count: not our own, and not the open chat while it is on screen.
//! - Nothing here may panic: a panic in a slot aborts the app (§6, §7). Failures become
//!   the `lastError` property and the `errorOccurred` signal.

use std::collections::HashMap;
use std::time::Instant;

use lunfa_core::{
    AccountId, AttachmentId, AttachmentVariant, ChatId, ChatKind, Command, CommandSender,
    ConnectionState, ErrorCode, Event, HistoryImport, LOAD_MESSAGES_DEFAULT, Message, MessageId,
    MessageStatus, RequestId, SEND_ALLOW_LIST_ENV, StartupState, TEXT_MAX_CHARS,
};
use qtbridge::qobject;

use crate::attachments::{self, ThumbnailCache, ThumbnailKey};
use crate::chats::{ChatList, kind_name};
use crate::format::{self, Clock};
use crate::history::HistoryView;
use crate::models::ModelOp;
use crate::models::ModelSink;
use crate::notify::{
    BadgeCount, ChatInfo, Group, Notifications, Notifier, NotifyOp, Prefs, Privacy, Toast,
};
use crate::settings::Change;
use crate::shortcuts::{Pressed, Recent, Shortcuts};
use crate::startup::StartupView;
use crate::timeline::{LOCAL_ID_PREFIX, Timeline};

/// What a request we sent was for, so its answer lands in the right place.
#[derive(Debug)]
enum Pending {
    Ping(Instant),
    ListChats,
    /// The shown account's connection state.
    ConnectionState,
    /// Show log.
    Log,
    /// The newest messages of a chat.
    LoadLatest(ChatId),
    /// A page above the oldest loaded message.
    LoadOlder(ChatId),
    /// A page below the newest loaded message, after a jump.
    LoadNewer(ChatId),
    /// A window around `target`, to jump to it (a reply's quote).
    LoadAround {
        chat: ChatId,
        target: MessageId,
    },
    /// An edit of one of our messages.
    Edit,
    /// A send, shown at once as the local echo `local`.
    Send {
        local: MessageId,
    },
    /// Marking `chat` read up to `up_to`.
    MarkRead {
        chat: ChatId,
        up_to: MessageId,
    },
    /// An attachment's thumbnail (for the timeline) or whole file (for the viewer).
    Attachment {
        key: ThumbnailKey,
        variant: AttachmentVariant,
    },
}

/// What a picture's tile or the viewer says when its bytes could not be loaded.
fn attachment_problem_text(code: ErrorCode) -> String {
    match code {
        ErrorCode::TooLarge => "Too large to show here",
        ErrorCode::Unsupported => "Can't show this here yet",
        ErrorCode::NotFound => "No longer available",
        _ => "Couldn't load",
    }
    .to_owned()
}

/// What the window says when a send fails. A send the allow-list refused never left the
/// computer, and the core's own text names `lunfa-cli`'s flag, so the window says it in
/// its own words.
fn send_failure_text(code: ErrorCode, message: String) -> String {
    match code {
        ErrorCode::NotAllowed => {
            format!("Not sent: this chat isn't on the send allow-list ({SEND_ALLOW_LIST_ENV}).")
        }
        _ => message,
    }
}

/// How many log lines Show log asks for.
const LOG_LINES_SHOWN: u32 = 200;

/// How long a notification draws attention to the window, as Telegram Desktop does it
/// (`window/notifications_manager.cpp`): until the window is activated, except on macOS,
/// where that would bounce the Dock icon until then; there it bounces once.
const ATTENTION_MSEC: i32 = if cfg!(target_os = "macos") { 1000 } else { 0 };

/// Sets a member and emits its notify signal, only if the value changed.
macro_rules! update {
    ($self:ident . $field:ident = $value:expr, $signal:ident) => {{
        let value = $value;
        if $self.$field != value {
            $self.$field = value;
            $self.$signal();
        }
    }};
}

/// UI state for the main window. Created in Rust and handed to QML as `hub`.
pub(crate) struct UiHub {
    commands: CommandSender,
    sink: Box<dyn ModelSink>,
    clock: Box<dyn Clock>,
    next_request: u64,
    next_local: u64,
    pending: HashMap<RequestId, Pending>,
    /// The account whose chats are shown.
    account: Option<AccountId>,
    /// Every linked account, in the core's order.
    account_ids: Vec<AccountId>,
    /// The accounts' profile names, for those the core knows (#109).
    account_names: HashMap<AccountId, String>,
    /// The shown account's chats.
    chats: ChatList,
    /// The other accounts' chats, kept current for their unread counts and notifications.
    others: HashMap<AccountId, ChatList>,
    timeline: Timeline,
    /// A chat to open as soon as the list arrives (`lunfa --open-chat`).
    open_on_start: Option<ChatId>,
    /// QML says the open chat's newest messages are on screen: the window is active
    /// and the view is at the bottom.
    viewing: bool,
    /// The message each chat was last marked read up to (sent, not necessarily
    /// answered), so the same mark is never sent twice.
    marked: HashMap<ChatId, MessageId>,
    /// A message from someone else reached the open chat since it was last marked
    /// read. Its unread count may not have arrived yet (`chat_updated` follows).
    unseen: bool,
    /// The backend answered `unsupported` to a mark_read: stop asking.
    mark_read_unsupported: bool,
    notifications: Notifications,
    notifier: Box<dyn Notifier>,
    /// The group of the last notification shown as a tray message, for when it's clicked.
    tray_group: Option<Group>,
    /// Called with the new notification settings when the person changes them, to save
    /// them.
    save_settings: Box<dyn FnMut(Change)>,
    /// The shortcuts in use, the person's changes included.
    shortcuts: Shortcuts,
    /// Thumbnails loaded so far, as `data:` URLs (memory only).
    thumbnails: ThumbnailCache,
    /// Thumbnails that could not be loaded, and why. A retry clears the entry.
    attachment_problems: HashMap<ThumbnailKey, String>,
    /// The picture the viewer shows, while it is open.
    viewer: Option<ThumbnailKey>,

    /// Chats in the order they were opened, for Ctrl+Tab.
    recent: Recent,
    /// A Ctrl+Tab walk is opening a chat: don't count it as opened.
    walking: bool,
    /// Each chat's unsent text and cursor (#41).
    drafts: HashMap<ChatId, (String, i32)>,
    /// Where each chat was scrolled to, when not at the bottom (#41): the message at the
    /// view's bottom edge, and how far its bottom was below that edge, in pixels.
    scroll_anchors: HashMap<ChatId, (MessageId, f64)>,
    /// The open chat's saved place, to go back to once its messages load.
    restore_scroll: Option<(MessageId, f64)>,
    /// A page of newer messages is on its way (after a jump).
    loading_newer: bool,
    /// The message the composer is editing (Up in an empty composer), in the open chat.
    editing: Option<MessageId>,
    /// The replies we jumped from to their quotes, newest last: the ↓ button walks back
    /// through them before going to the bottom (Telegram's "reply return").
    jump_returns: Vec<MessageId>,
    chat_filter: String,

    version: String,
    backend: String,
    shortcut_ids: Vec<String>,
    shortcut_labels: Vec<String>,
    shortcut_keys: Vec<String>,
    shortcut_defaults: Vec<String>,
    shortcut_note: String,
    server: String,
    startup_state: String,
    startup: StartupView,
    /// The shown account's connection, once the core has said (#63).
    account_connection: Option<ConnectionState>,
    /// The history import of the account on screen (#31).
    history: HistoryView,
    history_kind: String,
    history_text: String,
    history_progress: f64,
    startup_step: i32,
    startup_step_ms: Vec<i64>,
    startup_errors: Vec<String>,
    startup_blocking: bool,
    startup_failed: bool,
    startup_error_step: i32,
    startup_log: String,
    connection: String,
    accounts: String,
    last_ping: String,
    last_error: String,
    chat_count: i32,
    current_chat_id: String,
    current_chat_title: String,
    current_chat_kind: String,
    current_chat_initials: String,
    current_chat_tint: i32,
    has_older: bool,
    loading_older: bool,
    at_latest: bool,
    editing_text: String,
    can_jump_back: bool,
    unread_total: i32,
    tray_icon: String,
    /// The accounts for the switcher, as JSON (see [`UiHub::sync_accounts`]).
    account_list: String,
    current_account: String,
    notifications_enabled: bool,
    notification_privacy: String,
    draw_attention: bool,
    notification_sound: bool,
    /// The notifier can ask for a sound (or for silence): only then is the switch shown.
    sound_available: bool,
    /// "messages" or "chats".
    badge_count: String,
    viewer_open: bool,
    /// The whole picture as a `data:` URL, once loaded.
    viewer_source: String,
    /// Its thumbnail, shown while the whole picture loads.
    viewer_preview: String,
    /// Why the picture could not be shown, or empty.
    viewer_problem: String,
    /// The picture's size if the sender gave it, else 0: QML shapes the frame with it
    /// before anything has loaded.
    viewer_width: i32,
    viewer_height: i32,
    /// The blurhash's colour, for the frame before anything has loaded.
    viewer_color: String,
}

impl std::fmt::Debug for UiHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UiHub")
            .field("next_request", &self.next_request)
            .field("startup_state", &self.startup_state)
            .field("current_chat_id", &self.current_chat_id)
            .finish_non_exhaustive()
    }
}

impl UiHub {
    /// A hub that sends its commands to this core and its list changes to `sink`.
    #[must_use]
    pub(crate) fn new(
        commands: CommandSender,
        sink: Box<dyn ModelSink>,
        clock: Box<dyn Clock>,
        open_on_start: Option<ChatId>,
        prefs: Prefs,
    ) -> Self {
        let waiting = String::from("…");
        Self {
            commands,
            sink,
            clock,
            next_request: 1,
            next_local: 1,
            pending: HashMap::new(),
            account: None,
            account_ids: Vec::new(),
            account_names: HashMap::new(),
            chats: ChatList::default(),
            others: HashMap::new(),
            timeline: Timeline::default(),
            open_on_start,
            viewing: false,
            marked: HashMap::new(),
            unseen: false,
            mark_read_unsupported: false,
            notifications: Notifications::new(prefs),
            notifier: Box::new(NoNotifier),
            tray_group: None,
            save_settings: Box::new(|_| {}),
            shortcuts: Shortcuts::default(),
            thumbnails: ThumbnailCache::default(),
            attachment_problems: HashMap::new(),
            viewer: None,
            recent: Recent::default(),
            walking: false,
            drafts: HashMap::new(),
            scroll_anchors: HashMap::new(),
            restore_scroll: None,
            loading_newer: false,
            editing: None,
            jump_returns: Vec::new(),
            chat_filter: String::new(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            shortcut_ids: Shortcuts::default().ids(),
            shortcut_labels: Shortcuts::default().labels(),
            shortcut_keys: Shortcuts::default().keys(),
            shortcut_defaults: Shortcuts::default_keys(),
            shortcut_note: String::new(),
            backend: waiting.clone(),
            server: String::new(),
            startup_state: waiting.clone(),
            startup: StartupView::default(),
            account_connection: None,
            history: HistoryView::default(),
            history_kind: String::new(),
            history_text: String::new(),
            history_progress: -1.0,
            startup_step: -1,
            startup_step_ms: StartupView::default().step_ms().to_vec(),
            startup_errors: Vec::new(),
            startup_blocking: true,
            startup_failed: false,
            startup_error_step: -1,
            startup_log: String::new(),
            connection: String::new(),
            accounts: waiting,
            last_ping: String::from("never"),
            last_error: String::new(),
            chat_count: 0,
            current_chat_id: String::new(),
            current_chat_title: String::new(),
            current_chat_kind: String::new(),
            current_chat_initials: String::new(),
            current_chat_tint: 0,
            has_older: false,
            loading_older: false,
            at_latest: true,
            editing_text: String::new(),
            can_jump_back: false,
            unread_total: 0,
            tray_icon: crate::tray::icon_file(0),
            account_list: String::from("[]"),
            current_account: String::new(),
            notifications_enabled: prefs.enabled,
            notification_privacy: prefs.privacy.as_str().to_owned(),
            draw_attention: prefs.draw_attention,
            notification_sound: prefs.sound,
            sound_available: false,
            badge_count: prefs.badge.as_str().to_owned(),
            viewer_open: false,
            viewer_source: String::new(),
            viewer_preview: String::new(),
            viewer_problem: String::new(),
            viewer_width: 0,
            viewer_height: 0,
            viewer_color: String::new(),
        }
    }

    /// Sends notifications here from now on (the desktop's, once the hub has a thread
    /// handle to give it).
    pub(crate) fn set_notifier(&mut self, notifier: Box<dyn Notifier>) {
        update!(
            self.sound_available = notifier.controls_sound(),
            sound_available_changed
        );
        self.notifier = notifier;
    }

    /// Uses these shortcuts (the defaults with the person's overrides), before QML loads.
    pub(crate) fn set_shortcuts(&mut self, shortcuts: &Shortcuts) {
        self.shortcut_ids = shortcuts.ids();
        self.shortcut_labels = shortcuts.labels();
        self.shortcut_keys = shortcuts.keys();
        self.shortcuts = shortcuts.clone();
    }

    /// Calls `save` whenever the person changes a setting.
    pub(crate) fn on_settings_changed(&mut self, save: Box<dyn FnMut(Change)>) {
        self.save_settings = save;
    }

    /// The shortcuts changed: tells QML, which rebinds them, and saves them.
    fn shortcuts_edited(&mut self, note: String) {
        self.shortcut_keys = self.shortcuts.keys();
        self.shortcut_note = note;
        self.shortcuts_changed();
        (self.save_settings)(Change::Shortcuts(self.shortcuts.overrides()));
    }

    /// What the settings screen says after a change took keys from other actions.
    fn moved_note(keys: &str, moved: &[&str]) -> String {
        match moved {
            [] => String::new(),
            [one] => format!("{keys} was also “{one}”; it's no longer."),
            _ => format!(
                "{keys} was also used by {} other actions; it's no longer.",
                moved.len()
            ),
        }
    }
}

/// Shows nothing: until the desktop's notifier is set, and where there is none.
#[derive(Debug)]
pub(crate) struct NoNotifier;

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

#[qobject(NoQmlElement, ConvertToCamelCase)]
impl UiHub {
    qproperty!("version", Member = version, Constant);
    // The shortcut registry (shortcuts.rs): ids, labels and keys, in the same order. Each
    // keys entry joins an action's key sequences with ", "; "" when turned off.
    qproperty!("shortcutIds", Member = shortcut_ids, Constant);
    qproperty!("shortcutLabels", Member = shortcut_labels, Constant);
    qproperty!(
        "shortcutKeys",
        Member = shortcut_keys,
        Notify = shortcuts_changed
    );
    // Each action's default keys, joined the same way: the settings screen offers Reset
    // where they differ.
    qproperty!("shortcutDefaults", Member = shortcut_defaults, Constant);
    // What the last change in the settings screen did besides the obvious, or why it was
    // refused; "" for nothing to say.
    qproperty!(
        "shortcutNote",
        Member = shortcut_note,
        Notify = shortcuts_changed
    );
    qproperty!("backend", Member = backend, Notify = backend_changed);
    // "staging", "production", or "" when the backend talks to no servers.
    qproperty!("server", Member = server, Notify = server_changed);
    qproperty!(
        "startupState",
        Member = startup_state,
        Notify = startup_state_changed
    );
    // Startup, for the startup screen (startup.rs): the step under way, -1 before the
    // first and 5 once ready; each step's time in ms (-1: not started); what failed.
    qproperty!(
        "startupStep",
        Member = startup_step,
        Notify = startup_changed
    );
    qproperty!(
        "startupStepMs",
        Member = startup_step_ms,
        Notify = startup_changed
    );
    qproperty!(
        "startupErrors",
        Member = startup_errors,
        Notify = startup_changed
    );
    // The startup screen covers the window.
    qproperty!(
        "startupBlocking",
        Member = startup_blocking,
        Notify = startup_changed
    );
    // A step failed and startup waits for Retry.
    qproperty!(
        "startupFailed",
        Member = startup_failed,
        Notify = startup_changed
    );
    // The step under way when an account failed to open, or -1: marked failed.
    qproperty!(
        "startupErrorStep",
        Member = startup_error_step,
        Notify = startup_changed
    );
    // This run's newest log lines, once Show log asked for them; "" before.
    qproperty!(
        "startupLog",
        Member = startup_log,
        Notify = startup_log_changed
    );
    // "", "offline", "connecting", "catching_up" or "failed": the line in the chat list's header.
    qproperty!(
        "connection",
        Member = connection,
        Notify = connection_changed
    );
    // The history import banner (history.rs): "" hidden, "working", "done" or "failed".
    qproperty!(
        "historyKind",
        Member = history_kind,
        Notify = history_changed
    );
    qproperty!(
        "historyText",
        Member = history_text,
        Notify = history_changed
    );
    // 0 to 1 when the share done is known; -1 for a bar that only moves.
    qproperty!(
        "historyProgress",
        Member = history_progress,
        Notify = history_changed
    );
    qproperty!("accounts", Member = accounts, Notify = accounts_changed);
    // The accounts, for the switcher: a JSON array of {id, label, initials, unread,
    // current}, in the core's order.
    qproperty!(
        "accountList",
        Member = account_list,
        Notify = account_list_changed
    );
    // The id of the account whose chats are shown, or empty.
    qproperty!(
        "currentAccount",
        Member = current_account,
        Notify = account_list_changed
    );
    qproperty!("lastPing", Member = last_ping, Notify = last_ping_changed);
    qproperty!(
        "lastError",
        Member = last_error,
        Notify = last_error_changed
    );
    // The chat list's search text (type-to-search).
    qproperty!(
        "chatFilter",
        Member = chat_filter,
        Notify = chat_filter_changed
    );
    qproperty!(
        "chatCount",
        Member = chat_count,
        Notify = chat_count_changed
    );
    // The open chat; all empty when none is open.
    qproperty!(
        "currentChatId",
        Member = current_chat_id,
        Notify = current_chat_changed
    );
    qproperty!(
        "currentChatTitle",
        Member = current_chat_title,
        Notify = current_chat_changed
    );
    // "direct", "group" or "note_to_self".
    qproperty!(
        "currentChatKind",
        Member = current_chat_kind,
        Notify = current_chat_changed
    );
    qproperty!(
        "currentChatInitials",
        Member = current_chat_initials,
        Notify = current_chat_changed
    );
    qproperty!(
        "currentChatTint",
        Member = current_chat_tint,
        Notify = current_chat_changed
    );
    // Older messages exist above the loaded ones.
    qproperty!("hasOlder", Member = has_older, Notify = has_older_changed);
    qproperty!(
        "loadingOlder",
        Member = loading_older,
        Notify = loading_older_changed
    );
    // False after scrolling far up dropped the newest rows, or after a jump to an older
    // message; scrolling down loads the newer ones.
    qproperty!("atLatest", Member = at_latest, Notify = at_latest_changed);
    // The text of the message being edited, as it was; "" when not editing.
    qproperty!(
        "editingText",
        Member = editing_text,
        Notify = editing_changed
    );
    // A reply we jumped from is there to go back to: the ↓ button goes there first.
    qproperty!(
        "canJumpBack",
        Member = can_jump_back,
        Notify = can_jump_back_changed
    );
    // Unread messages in every chat, for the tray.
    qproperty!(
        "unreadTotal",
        Member = unread_total,
        Notify = unread_total_changed
    );
    // The tray icon for the unread count, relative to Main.qml (see tray.rs).
    qproperty!("trayIcon", Member = tray_icon, Notify = tray_icon_changed);
    qproperty!(
        "notificationsEnabled",
        Member = notifications_enabled,
        Notify = notifications_enabled_changed
    );
    // "name_and_message", "name_only" or "nothing".
    qproperty!(
        "notificationPrivacy",
        Member = notification_privacy,
        Notify = notification_privacy_changed
    );
    qproperty!(
        "drawAttention",
        Member = draw_attention,
        Notify = draw_attention_changed
    );
    qproperty!(
        "notificationSound",
        Member = notification_sound,
        Notify = notification_sound_changed
    );
    // Whether the desktop's notifications can play a sound Lunfa asks for (Linux, through
    // the notification service). Elsewhere the switch isn't offered.
    qproperty!(
        "soundAvailable",
        Member = sound_available,
        Notify = sound_available_changed
    );
    // What the tray badge counts: "messages" or "chats". `unreadTotal` follows it.
    qproperty!(
        "badgeCount",
        Member = badge_count,
        Notify = badge_count_changed
    );
    // The picture viewer (#33): open over the window, showing one picture of the open chat.
    qproperty!("viewerOpen", Member = viewer_open, Notify = viewer_changed);
    qproperty!(
        "viewerSource",
        Member = viewer_source,
        Notify = viewer_changed
    );
    qproperty!(
        "viewerPreview",
        Member = viewer_preview,
        Notify = viewer_changed
    );
    qproperty!(
        "viewerProblem",
        Member = viewer_problem,
        Notify = viewer_changed
    );
    qproperty!(
        "viewerWidth",
        Member = viewer_width,
        Notify = viewer_changed
    );
    qproperty!(
        "viewerHeight",
        Member = viewer_height,
        Notify = viewer_changed
    );
    qproperty!(
        "viewerColor",
        Member = viewer_color,
        Notify = viewer_changed
    );

    #[qsignal]
    fn backend_changed(&mut self);
    #[qsignal]
    fn server_changed(&mut self);
    #[qsignal]
    fn startup_state_changed(&mut self);
    #[qsignal]
    fn startup_changed(&mut self);
    #[qsignal]
    fn startup_log_changed(&mut self);
    #[qsignal]
    fn connection_changed(&mut self);
    #[qsignal]
    fn history_changed(&mut self);
    #[qsignal]
    fn accounts_changed(&mut self);
    #[qsignal]
    fn account_list_changed(&mut self);
    #[qsignal]
    fn last_ping_changed(&mut self);
    #[qsignal]
    fn last_error_changed(&mut self);
    #[qsignal]
    fn chat_count_changed(&mut self);
    #[qsignal]
    fn chat_filter_changed(&mut self);
    #[qsignal]
    fn shortcuts_changed(&mut self);

    /// Scroll the open chat back to where it was: row `index` (newest is 0) with its bottom
    /// `offset` pixels below the view's bottom edge.
    #[qsignal]
    fn scroll_restore(&mut self, index: i32, offset: f64);
    #[qsignal]
    fn current_chat_changed(&mut self);
    #[qsignal]
    fn has_older_changed(&mut self);
    #[qsignal]
    fn loading_older_changed(&mut self);
    #[qsignal]
    fn at_latest_changed(&mut self);
    #[qsignal]
    fn editing_changed(&mut self);
    #[qsignal]
    fn can_jump_back_changed(&mut self);
    /// Show row `index` (newest is 0) in the middle of the view and flash it: the message
    /// a quote pointed to.
    #[qsignal]
    fn message_jump(&mut self, index: i32);
    #[qsignal]
    fn unread_total_changed(&mut self);
    #[qsignal]
    fn tray_icon_changed(&mut self);
    #[qsignal]
    fn notifications_enabled_changed(&mut self);
    #[qsignal]
    fn notification_privacy_changed(&mut self);
    #[qsignal]
    fn draw_attention_changed(&mut self);
    #[qsignal]
    fn notification_sound_changed(&mut self);
    #[qsignal]
    fn sound_available_changed(&mut self);
    #[qsignal]
    fn badge_count_changed(&mut self);
    #[qsignal]
    fn viewer_changed(&mut self);

    /// A thumbnail arrived (`url`, a `data:` URL) or could not be loaded (`problem`). QML
    /// handlers must not call back into the hub: it is still busy.
    #[qsignal]
    fn attachment_loaded(
        &mut self,
        message: String,
        attachment: String,
        url: String,
        problem: String,
    );

    /// Draw attention to the window for `msec` milliseconds, 0 meaning until it's
    /// activated (`QWindow::alert`). Only while it isn't active: that's QML's to know.
    #[qsignal]
    fn attention_requested(&mut self, msec: i32);

    /// Bring the window to the front: a notification was clicked.
    #[qsignal]
    fn raise_requested(&mut self);

    /// Show this as the tray icon's message: the fallback where the desktop has no
    /// notification service Lunfa can use.
    #[qsignal]
    fn tray_message(&mut self, title: String, body: String);

    /// The open chat changed: show its saved draft, with the cursor at `cursor`.
    #[qsignal]
    fn draft_restored(&mut self, text: String, cursor: i32);

    /// A command failed. `request_id` matches the id the slot used.
    #[qsignal]
    fn error_occurred(&mut self, request_id: i64, message: String);

    /// Asks the core for everything the window shows.
    #[qslot]
    fn refresh(&mut self) {
        let info = self.request_id();
        self.submit(Command::GetInfo { request_id: info });
        let startup = self.request_id();
        self.submit(Command::GetStartupState {
            request_id: startup,
        });
        let accounts = self.request_id();
        self.submit(Command::ListAccounts {
            request_id: accounts,
        });
    }

    /// Refreshes the time of the startup step under way; QML calls it while the startup
    /// screen shows.
    #[qslot]
    fn tick_startup(&mut self) {
        if self.startup.tick(Instant::now()) {
            self.sync_startup();
        }
    }

    /// Runs the startup step that failed again.
    #[qslot]
    fn retry_startup(&mut self) {
        if !self.startup.failed() {
            return;
        }
        let request_id = self.request_id();
        self.submit(Command::RetryStartup { request_id });
    }

    /// Asks for this run's newest log lines; they arrive as `startupLog`.
    #[qslot]
    fn show_log(&mut self) {
        let request_id = self.request_id();
        self.pending.insert(request_id, Pending::Log);
        self.submit(Command::GetLog {
            request_id,
            limit: LOG_LINES_SHOWN,
        });
    }

    /// The person carries on without the accounts that failed to open.
    #[qslot]
    fn continue_startup(&mut self) {
        if self.startup.dismiss() {
            self.sync_startup();
        }
    }

    /// Times a round trip to the core.
    #[qslot]
    fn ping(&mut self) {
        let request_id = self.request_id();
        self.pending
            .insert(request_id, Pending::Ping(Instant::now()));
        self.submit(Command::Ping { request_id });
    }

    /// Opens a chat: shows its header at once and loads its newest messages.
    #[qslot]
    fn open_chat(&mut self, chat_id: String) {
        let Ok(chat) = ChatId::try_from(chat_id) else {
            self.report_error(None, String::from("That chat id is not valid."));
            return;
        };
        if self.timeline.chat() == Some(&chat) {
            return;
        }
        if !self.walking {
            self.recent.opened(&chat);
        }
        let (draft, cursor) = self.drafts.get(&chat).cloned().unwrap_or_default();
        self.restore_scroll = self.scroll_anchors.get(&chat).cloned();
        let group = self
            .chats
            .get(&chat)
            .is_some_and(|c| c.kind == ChatKind::Group);
        self.close_viewer();
        let ops = self.timeline.open(Some(chat.clone()), group);
        self.jump_returns.clear();
        self.sync_jump_back();
        self.sink.messages(ops);
        self.unseen = false;
        self.sync_header();
        self.sync_window();
        self.load_latest_of(chat);
        self.draft_restored(draft, cursor);
    }

    /// Opens the chat `step` places down the list (up when negative), stopping at the ends;
    /// the first chat when none is open (Alt+Up/Down).
    #[qslot]
    fn open_adjacent_chat(&mut self, step: i32) {
        let order = self.chats.ids();
        if let Some(chat) = crate::shortcuts::adjacent(&order, self.timeline.chat(), step) {
            self.open_chat(chat.as_str().to_owned());
        }
    }

    /// Ctrl+Tab: back to the chat opened before; presses in quick succession walk further
    /// back. `forward` walks the other way (Ctrl+Shift+Tab).
    #[qslot]
    fn walk_recent_chats(&mut self, forward: bool) {
        let ids = self.chats.all_ids();
        self.recent.forget(|c| ids.contains(c));
        if let Some(chat) = self.recent.walk(forward, Instant::now()) {
            self.walking = true;
            self.open_chat(chat.as_str().to_owned());
            self.walking = false;
        }
    }

    /// Closes the open chat (Esc, once nothing else is open over it).
    #[qslot]
    fn close_chat(&mut self) {
        if self.timeline.chat().is_none() {
            return;
        }
        let ops = self.timeline.open(None, false);
        self.jump_returns.clear();
        self.sync_jump_back();
        self.sink.messages(ops);
        self.unseen = false;
        self.sync_header();
        self.sync_window();
        self.draft_restored(String::new(), 0);
    }

    /// Shows only the chats whose name contains `text` (type-to-search); "" shows all.
    #[qslot]
    fn set_chat_filter(&mut self, text: String) {
        let ops = self.chats.set_filter(&text);
        self.sink.chats(ops);
        update!(self.chat_filter = text, chat_filter_changed);
    }

    /// Opens the first chat the search shows (Enter in the search field). Returns whether
    /// there was one.
    #[qslot]
    fn open_first_match(&mut self) -> bool {
        let Some(chat) = self.chats.ids().into_iter().next() else {
            return false;
        };
        self.open_chat(chat.as_str().to_owned());
        true
    }

    /// QML reports where the open chat is scrolled to: the message at the view's bottom
    /// edge and how far below it its bottom is; an empty key when at the bottom.
    #[qslot]
    fn set_scroll_anchor(&mut self, key: String, offset: f64) {
        let Some(chat) = self.timeline.chat().cloned() else {
            return;
        };
        match MessageId::try_from(key) {
            Ok(id) if offset.is_finite() => {
                self.scroll_anchors.insert(chat, (id, offset));
            }
            _ => {
                self.scroll_anchors.remove(&chat);
            }
        }
    }

    /// The composer's text and cursor changed: kept as the open chat's draft.
    #[qslot]
    fn set_draft(&mut self, text: String, cursor: i32) {
        let Some(chat) = self.timeline.chat().cloned() else {
            return;
        };
        if text.is_empty() {
            self.drafts.remove(&chat);
        } else {
            self.drafts.insert(chat, (text, cursor));
        }
    }

    /// Shows another linked account's chats. Its list is already here (kept current in
    /// the background), and is asked for again to be sure.
    #[qslot]
    fn switch_account(&mut self, account_id: String) {
        let Ok(account) = AccountId::try_from(account_id) else {
            return;
        };
        if self.account_ids.contains(&account) {
            self.use_account(Some(account));
        }
    }

    /// QML reports whether the open chat's newest messages are on screen: the window is
    /// active and the view is at the bottom. While they are, the hub marks what arrives
    /// read; it decides when, QML only reports.
    #[qslot]
    fn set_viewing(&mut self, viewing: bool) {
        self.viewing = viewing;
        self.maybe_mark_read();
    }

    /// Loads the page above the oldest loaded message. Does nothing while a page is
    /// loading or when there is nothing older.
    #[qslot]
    fn load_older(&mut self) {
        if self.loading_older || !self.timeline.has_older() {
            return;
        }
        let (Some(account), Some(chat), Some(before)) = (
            self.account.clone(),
            self.timeline.chat().cloned(),
            self.timeline.oldest().cloned(),
        ) else {
            return;
        };
        update!(self.loading_older = true, loading_older_changed);
        let request_id = self.request_id();
        self.pending
            .insert(request_id, Pending::LoadOlder(chat.clone()));
        self.submit(Command::LoadMessages {
            request_id,
            account,
            chat,
            before: Some(before),
            after: None,
            around: None,
            limit: LOAD_MESSAGES_DEFAULT,
        });
    }

    /// Reloads the newest messages, after scrolling far up dropped them.
    #[qslot]
    fn load_latest(&mut self) {
        if self.timeline.at_latest() {
            return;
        }
        if let Some(chat) = self.timeline.chat().cloned() {
            self.load_latest_of(chat);
        }
    }

    /// Loads the page below the newest loaded message, after a jump. Does nothing while a
    /// page is loading or when the newest are already here.
    #[qslot]
    fn load_newer(&mut self) {
        if self.loading_newer || self.timeline.at_latest() {
            return;
        }
        let (Some(account), Some(chat), Some(after)) = (
            self.account.clone(),
            self.timeline.chat().cloned(),
            self.timeline.newest().cloned(),
        ) else {
            return;
        };
        self.loading_newer = true;
        let request_id = self.request_id();
        self.pending
            .insert(request_id, Pending::LoadNewer(chat.clone()));
        self.submit(Command::LoadMessages {
            request_id,
            account,
            chat,
            before: None,
            after: Some(after),
            around: None,
            limit: LOAD_MESSAGES_DEFAULT,
        });
    }

    /// A click on the quote of reply `from`: shows the quoted message `key`, and keeps
    /// `from` for the ↓ button to come back to.
    #[qslot]
    fn jump_to_quote(&mut self, key: String, from: String) {
        if let Ok(from) = MessageId::try_from(from)
            && self.timeline.find(&from).is_some()
        {
            self.jump_returns.push(from);
            self.sync_jump_back();
        }
        self.jump_to_message(key);
    }

    /// The ↓ button: back to the last reply we jumped from. Returns whether there was one
    /// (else the button goes to the bottom).
    #[qslot]
    fn jump_back(&mut self) -> bool {
        let Some(from) = self.jump_returns.pop() else {
            return false;
        };
        self.sync_jump_back();
        self.jump_to_message(from.as_str().to_owned());
        true
    }

    fn sync_jump_back(&mut self) {
        update!(
            self.can_jump_back = !self.jump_returns.is_empty(),
            can_jump_back_changed
        );
    }

    /// Shows message `key` of the open chat: at once if it is loaded, else after loading
    /// the messages around it.
    #[qslot]
    fn jump_to_message(&mut self, key: String) {
        let Ok(target) = MessageId::try_from(key) else {
            return;
        };
        if let Some(row) = self.timeline.position(&target) {
            self.message_jump(i32::try_from(row).unwrap_or(i32::MAX));
            return;
        }
        let (Some(account), Some(chat)) = (self.account.clone(), self.timeline.chat().cloned())
        else {
            return;
        };
        let request_id = self.request_id();
        self.pending.insert(
            request_id,
            Pending::LoadAround {
                chat: chat.clone(),
                target: target.clone(),
            },
        );
        self.submit(Command::LoadMessages {
            request_id,
            account,
            chat,
            before: None,
            after: None,
            around: Some(target),
            limit: LOAD_MESSAGES_DEFAULT,
        });
    }

    /// Up in an empty composer: starts editing our newest message, if Signal still lets
    /// us. Returns its text for the composer, or "" when there is none to edit.
    #[qslot]
    fn edit_last(&mut self) -> String {
        let Some(message) = self.timeline.last_editable(self.clock.now_ms()) else {
            return String::new();
        };
        let (id, text) = (message.id.clone(), message.text.clone());
        self.editing = Some(id);
        update!(self.editing_text = text.clone(), editing_changed);
        text
    }

    /// Stops editing without changing the message (Esc, or the edit bar's ✕).
    #[qslot]
    fn cancel_edit(&mut self) {
        self.editing = None;
        update!(self.editing_text = String::new(), editing_changed);
    }

    /// Sends `text` to the open chat. Returns whether it was taken (the composer then
    /// clears): the message shows at once as "sending". While editing, `text` replaces
    /// the edited message's instead.
    #[qslot]
    fn send_text(&mut self, text: String) -> bool {
        let text = text.trim();
        if text.is_empty() {
            return false;
        }
        if let Some(message) = self.editing.clone() {
            return self.save_edit(message, text);
        }
        let chars = text.chars().count();
        if chars > TEXT_MAX_CHARS {
            self.report_error(
                None,
                format!(
                    "The message is too long: {chars} characters, the most is {TEXT_MAX_CHARS}."
                ),
            );
            return false;
        }
        let (Some(account), Some(chat)) = (self.account.clone(), self.timeline.chat().cloned())
        else {
            return false;
        };
        let Some(local) = self.local_id() else {
            return false;
        };
        let echo = Message {
            id: local.clone(),
            chat: chat.clone(),
            from_me: true,
            sender_name: None,
            text: text.to_owned(),
            sent_at_ms: self.clock.now_ms(),
            status: Some(MessageStatus::Sending),
            attachments: Vec::new(),
            extras: lunfa_core::MessageExtras::default(),
        };
        if !self.timeline.at_latest() {
            // The echo goes at the bottom; show the bottom first.
            self.load_latest_of(chat.clone());
        }
        let ops = self.timeline.add_newest(&*self.clock, echo);
        self.sink.messages(ops);
        let request_id = self.request_id();
        self.pending.insert(request_id, Pending::Send { local });
        self.submit(Command::SendText {
            request_id,
            account,
            chat,
            text: text.to_owned(),
        });
        true
    }

    /// Picks what notifications say: `name_and_message`, `name_only` or `nothing`. Saved
    /// for the next start.
    #[qslot]
    fn set_notification_privacy(&mut self, name: String) {
        let Some(privacy) = Privacy::from_name(&name) else {
            tracing::warn!("unknown notification privacy level; keeping the current one");
            return;
        };
        if privacy == self.notifications.prefs().privacy {
            return;
        }
        let ops = self.notifications.set_privacy(privacy);
        self.notifier.apply(ops);
        update!(
            self.notification_privacy = privacy.as_str().to_owned(),
            notification_privacy_changed
        );
        (self.save_settings)(Change::Prefs(self.notifications.prefs()));
    }

    /// Turns desktop notifications on or off. Saved for the next start.
    #[qslot]
    fn set_notifications_enabled(&mut self, enabled: bool) {
        if enabled == self.notifications.prefs().enabled {
            return;
        }
        let ops = self.notifications.set_enabled(enabled);
        self.notifier.apply(ops);
        update!(
            self.notifications_enabled = enabled,
            notifications_enabled_changed
        );
        (self.save_settings)(Change::Prefs(self.notifications.prefs()));
    }

    /// Whether a notification also draws attention to the window. Saved for the next start.
    #[qslot]
    fn set_draw_attention(&mut self, draw_attention: bool) {
        if draw_attention == self.notifications.prefs().draw_attention {
            return;
        }
        self.notifications.set_draw_attention(draw_attention);
        update!(self.draw_attention = draw_attention, draw_attention_changed);
        (self.save_settings)(Change::Prefs(self.notifications.prefs()));
    }

    /// Whether notifications ask for the desktop's message sound. Saved for the next start.
    #[qslot]
    fn set_notification_sound(&mut self, sound: bool) {
        if sound == self.notifications.prefs().sound {
            return;
        }
        self.notifications.set_sound(sound);
        update!(self.notification_sound = sound, notification_sound_changed);
        (self.save_settings)(Change::Prefs(self.notifications.prefs()));
    }

    /// What the tray badge counts: `messages` or `chats`. Saved for the next start.
    #[qslot]
    fn set_badge_count(&mut self, name: String) {
        let Some(badge) = BadgeCount::from_name(&name) else {
            tracing::warn!("unknown badge count; keeping the current one");
            return;
        };
        if badge == self.notifications.prefs().badge {
            return;
        }
        self.notifications.set_badge(badge);
        update!(
            self.badge_count = badge.as_str().to_owned(),
            badge_count_changed
        );
        self.sync_chat_count();
        (self.save_settings)(Change::Prefs(self.notifications.prefs()));
    }

    /// A key press in the settings screen, while it waits for action `id`'s new keys
    /// (`event.key` and `event.modifiers`). Returns whether it's done waiting: false while
    /// only modifiers are held.
    #[qslot]
    fn press_shortcut_keys(&mut self, id: String, key: i32, modifiers: i32) -> bool {
        match crate::shortcuts::key_text(key, modifiers) {
            Pressed::Modifier => false,
            Pressed::Refused(why) => {
                update!(self.shortcut_note = why.to_owned(), shortcuts_changed);
                true
            }
            Pressed::Keys(keys) => {
                match self.shortcuts.assign(&id, &keys) {
                    Some(moved) => {
                        let note = Self::moved_note(&keys, &moved);
                        self.shortcuts_edited(note);
                    }
                    None => tracing::warn!(id, "no such shortcut action"),
                }
                true
            }
        }
    }

    /// Turns action `id`'s shortcut off.
    #[qslot]
    fn turn_off_shortcut(&mut self, id: String) {
        if self.shortcuts.turn_off(&id) {
            self.shortcuts_edited(String::new());
        }
    }

    /// Puts action `id`'s default keys back.
    #[qslot]
    fn reset_shortcut(&mut self, id: String) {
        let Some(moved) = self.shortcuts.reset(&id) else {
            tracing::warn!(id, "no such shortcut action");
            return;
        };
        let keys = crate::shortcuts::ACTIONS
            .iter()
            .find(|a| a.id == id)
            .map(|a| a.keys.join(crate::shortcuts::KEYS_SEPARATOR))
            .unwrap_or_default();
        let note = Self::moved_note(&keys, &moved);
        self.shortcuts_edited(note);
    }

    /// Puts every default back.
    #[qslot]
    fn reset_all_shortcuts(&mut self) {
        self.shortcuts = Shortcuts::default();
        self.shortcuts_edited(String::new());
    }

    /// Clears the settings screen's note (it closed, or a new change began).
    #[qslot]
    fn clear_shortcut_note(&mut self) {
        update!(self.shortcut_note = String::new(), shortcuts_changed);
    }

    /// The tray's message (the fallback notification) was clicked.
    #[qslot]
    fn tray_message_clicked(&mut self) {
        if let Some(group) = self.tray_group.take() {
            self.notification_activated(&group);
        }
    }

    /// A picture's thumbnail in the open chat, as a `data:` URL, or empty while it loads.
    /// Starts loading it unless it is loading already or failed (see
    /// [`UiHub::retry_attachment`]); `attachmentLoaded` says when it arrives.
    #[qslot]
    fn attachment_thumbnail(&mut self, message: String, attachment: String) -> String {
        let Some(key) = self.picture_key(&message, &attachment) else {
            return String::new();
        };
        if let Some(url) = self.thumbnails.get(&key) {
            return url.to_owned();
        }
        if !self.attachment_problems.contains_key(&key) {
            self.request_attachment(key, AttachmentVariant::Thumbnail);
        }
        String::new()
    }

    /// Why a picture's thumbnail could not be loaded, or empty.
    #[qslot]
    fn attachment_problem(&mut self, message: String, attachment: String) -> String {
        self.picture_key(&message, &attachment)
            .and_then(|key| self.attachment_problems.get(&key).cloned())
            .unwrap_or_default()
    }

    /// Tries a picture's thumbnail again (the person clicked a failed tile).
    #[qslot]
    fn retry_attachment(&mut self, message: String, attachment: String) {
        if let Some(key) = self.picture_key(&message, &attachment) {
            self.attachment_problems.remove(&key);
            self.request_attachment(key, AttachmentVariant::Thumbnail);
        }
    }

    /// Opens the viewer on a picture of the open chat and loads the whole picture.
    #[qslot]
    fn open_picture(&mut self, message: String, attachment: String) {
        let Some(key) = self.picture_key(&message, &attachment) else {
            return;
        };
        let summary = self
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
                    .and_then(attachments::blurhash_color)
                    .unwrap_or_default(),
            )
        });
        self.viewer_open = true;
        self.viewer_source = String::new();
        self.viewer_preview = self
            .thumbnails
            .get(&key)
            .map(str::to_owned)
            .unwrap_or_default();
        self.viewer_problem = String::new();
        self.viewer_width = width;
        self.viewer_height = height;
        self.viewer_color = color;
        self.viewer = Some(key.clone());
        self.viewer_changed();
        self.request_attachment(key, AttachmentVariant::Full);
    }

    /// Closes the viewer and lets go of the whole picture.
    #[qslot]
    fn close_viewer(&mut self) {
        if self.viewer.is_none() && !self.viewer_open {
            return;
        }
        self.viewer = None;
        self.viewer_open = false;
        self.viewer_source = String::new();
        self.viewer_preview = String::new();
        self.viewer_problem = String::new();
        self.viewer_width = 0;
        self.viewer_height = 0;
        self.viewer_color = String::new();
        self.viewer_changed();
    }

    /// Re-labels times and day headers; QML calls it every minute.
    #[qslot]
    fn refresh_times(&mut self) {
        let ops = self.chats.relabel(&*self.clock);
        self.sink.chats(ops);
        let ops = self.timeline.relabel(&*self.clock);
        self.sink.messages(ops);
    }

    /// Applies a batch of core events. Runs on the Qt thread.
    pub(crate) fn apply_events(&mut self, events: Vec<Event>) {
        for event in events {
            self.apply(event);
        }
    }

    fn apply(&mut self, event: Event) {
        match event {
            Event::Pong { request_id } => {
                if let Some(Pending::Ping(sent)) = self.pending.remove(&request_id) {
                    let micros = sent.elapsed().as_micros();
                    self.last_ping = format!("answered in {micros} µs");
                    self.last_ping_changed();
                }
            }
            Event::Info {
                backend, server, ..
            } => {
                update!(self.backend = backend, backend_changed);
                let server = server.map(|s| s.as_str().to_owned()).unwrap_or_default();
                update!(self.server = server, server_changed);
            }
            // The window cannot link yet (M1); lunfa-cli can.
            Event::LinkUrl { .. } | Event::Linked { .. } => {}
            Event::AttachmentData {
                request_id,
                account,
                variant,
                content_type,
                data,
                ..
            } => {
                let Some(Pending::Attachment { key, .. }) = self.pending.remove(&request_id) else {
                    return;
                };
                if self.account.as_ref() != Some(&account) {
                    return;
                }
                let url = attachments::picture_url(&content_type, &data);
                self.attachment_arrived(key, variant, url);
            }
            Event::ConnectionState {
                request_id,
                account,
                state,
            } => {
                if let Some(id) = request_id {
                    self.pending.remove(&id);
                }
                if self.account.as_ref() == Some(&account) {
                    self.account_connection = Some(state);
                    self.notifications.connection_changed(state);
                    self.sync_startup();
                }
            }
            // Show log, on the startup screen.
            Event::Log { request_id, lines } => {
                if matches!(self.pending.remove(&request_id), Some(Pending::Log)) {
                    let text = if lines.is_empty() {
                        String::from("This run has logged nothing yet.")
                    } else {
                        lines.join("\n")
                    };
                    update!(self.startup_log = text, startup_log_changed);
                }
            }
            // The history banner, for the account on screen.
            Event::HistoryImport { account, progress } => {
                if self.account.as_ref() != Some(&account) {
                    return;
                }
                if self.history.update(progress) {
                    // The imported chats aren't pushed one by one: read the list again.
                    self.list_chats(account);
                }
                self.sync_history();
            }
            // Only the account count shows yet; the account rail (#112) draws names.
            Event::AccountUpdated { .. } => {}
            // Drafts and scroll anchors are saved as they change; nothing to do (#41).
            Event::ChatStateSaved { .. } => {}
            // The new unread count arrives as chat_updated: the badge changes only then.
            Event::MarkedRead { request_id, .. } => {
                if let Some(Pending::MarkRead { .. }) = self.pending.get(&request_id) {
                    self.pending.remove(&request_id);
                }
            }
            Event::StartupState {
                state,
                elapsed_ms,
                failure,
                ..
            } => {
                if state == StartupState::Ready {
                    self.notifications.queue_drained();
                }
                update!(
                    self.startup_state = state.as_str().to_owned(),
                    startup_state_changed
                );
                let failure = failure.map(|f| match f.account {
                    Some(account) => format!("Account {account}: {}", f.reason),
                    None => f.reason,
                });
                if self
                    .startup
                    .enter(state, elapsed_ms, failure, Instant::now())
                {
                    self.sync_startup();
                }
            }
            Event::Accounts { accounts, .. } => {
                let text = match accounts.len() {
                    0 => String::from("none linked"),
                    n => n.to_string(),
                };
                update!(self.accounts = text, accounts_changed);
                self.account_names = accounts
                    .iter()
                    .filter_map(|a| Some((a.id.clone(), a.name.clone()?)))
                    .filter(|(_, name)| !name.trim().is_empty())
                    .collect();
                self.accounts_listed(accounts.into_iter().map(|a| a.id).collect());
            }
            Event::Chats {
                request_id,
                account,
                chats,
            } => {
                let asked = matches!(self.pending.remove(&request_id), Some(Pending::ListChats));
                if !asked {
                    return;
                }
                if self.account.as_ref() != Some(&account) {
                    if let Some(list) = self.others.get_mut(&account) {
                        // Not shown: only its counts matter.
                        let _ = list.replace(&*self.clock, chats);
                        let wanted = self
                            .open_on_start
                            .as_ref()
                            .is_some_and(|c| list.get(c).is_some());
                        self.sync_chat_count();
                        if wanted {
                            // `--open-chat` names a chat of this account: show it. The
                            // chat opens when this account's list arrives again.
                            self.use_account(Some(account));
                        }
                    }
                    return;
                }
                let ops = self.chats.replace(&*self.clock, chats);
                self.sink.chats(ops);
                self.sync_chat_count();
                self.sync_header();
                if let Some(chat) = self.open_on_start.clone() {
                    if self.chats.get(&chat).is_some() {
                        self.open_on_start = None;
                        self.open_chat(chat.as_str().to_owned());
                    } else if self.account_ids.len() < 2 {
                        // With more accounts, another one may have it.
                        self.open_on_start = None;
                        tracing::warn!("--open-chat: no such chat");
                    }
                }
            }
            Event::Messages {
                request_id,
                messages,
                has_more,
                has_newer,
                ..
            } => match self.pending.remove(&request_id) {
                Some(Pending::LoadLatest(chat)) if self.timeline.chat() == Some(&chat) => {
                    let ops = self.timeline.show_latest(&*self.clock, messages, has_more);
                    self.sink.messages(ops);
                    self.sync_window();
                    // Back to where the person left this chat, if it's in the page. Not
                    // marked read here: QML reports what's on screen once it has scrolled.
                    let place = self.restore_scroll.take().and_then(|(id, offset)| {
                        let row = self.timeline.position(&id)?;
                        Some((i32::try_from(row).ok()?, offset))
                    });
                    match place {
                        Some((row, offset)) => self.scroll_restore(row, offset),
                        None => self.maybe_mark_read(),
                    }
                }
                Some(Pending::LoadOlder(chat)) => {
                    update!(self.loading_older = false, loading_older_changed);
                    if self.timeline.chat() == Some(&chat) {
                        let ops = self.timeline.add_older(&*self.clock, messages, has_more);
                        self.sink.messages(ops);
                        self.sync_window();
                    }
                }
                Some(Pending::LoadNewer(chat)) => {
                    self.loading_newer = false;
                    if self.timeline.chat() == Some(&chat) {
                        let ops = self.timeline.add_newer(&*self.clock, messages, has_newer);
                        self.sink.messages(ops);
                        self.sync_window();
                        self.maybe_mark_read();
                    }
                }
                Some(Pending::LoadAround { chat, target })
                    if self.timeline.chat() == Some(&chat) =>
                {
                    self.loading_newer = false;
                    let ops =
                        self.timeline
                            .show_around(&*self.clock, messages, has_more, has_newer);
                    self.sink.messages(ops);
                    self.sync_window();
                    match self.timeline.position(&target) {
                        Some(row) => self.message_jump(i32::try_from(row).unwrap_or(i32::MAX)),
                        None => self.report_error(
                            Some(request_id),
                            String::from("That message is no longer in this chat."),
                        ),
                    }
                }
                // An answer for a chat that is no longer open.
                _ => {}
            },
            Event::MessageSent {
                request_id,
                account,
                message,
            } => {
                if let Some(Pending::Send { local }) = self.pending.remove(&request_id)
                    && self.account.as_ref() == Some(&account)
                {
                    let ops = self.timeline.replace(&*self.clock, &local, message);
                    self.sink.messages(ops);
                }
            }
            Event::MessageAdded { account, message } => {
                if self.account.as_ref() != Some(&account) {
                    // Another account: a notification, if it's someone else's message.
                    if self.others.contains_key(&account) {
                        self.maybe_notify(&account, &message);
                    }
                } else {
                    let incoming = !message.from_me && self.timeline.chat() == Some(&message.chat);
                    self.maybe_notify(&account, &message);
                    let ops = self.timeline.add_newest(&*self.clock, message);
                    self.sink.messages(ops);
                    if incoming {
                        self.unseen = true;
                        self.maybe_mark_read();
                    }
                }
            }
            // The UI doesn't send edits yet (#41); the pushed MessageUpdated redraws it.
            Event::MessageEdited {
                request_id,
                account,
                message,
            } => {
                self.pending.remove(&request_id);
                if self.account.as_ref() == Some(&account) {
                    let ops = self.timeline.update(&*self.clock, message);
                    self.sink.messages(ops);
                }
            }
            Event::MessageUpdated { account, message } => {
                if self.account.as_ref() == Some(&account) {
                    let ops = self.timeline.update(&*self.clock, message);
                    self.sink.messages(ops);
                }
            }
            Event::ChatUpdated { account, chat } => {
                if self.account.as_ref() != Some(&account) {
                    if self.others.contains_key(&account) {
                        if let Some(op) =
                            self.notifications
                                .unread_changed(&account, &chat.id, chat.unread_count)
                        {
                            self.notifier.apply(vec![op]);
                        }
                        if let Some(list) = self.others.get_mut(&account) {
                            let _ = list.upsert(&*self.clock, chat);
                        }
                        self.sync_chat_count();
                    }
                } else {
                    let open = self.timeline.chat() == Some(&chat.id);
                    if let Some(op) =
                        self.notifications
                            .unread_changed(&account, &chat.id, chat.unread_count)
                    {
                        self.notifier.apply(vec![op]);
                    }
                    let ops = self.chats.upsert(&*self.clock, chat);
                    self.sink.chats(ops);
                    self.sync_chat_count();
                    self.sync_header();
                    if open {
                        self.maybe_mark_read();
                    }
                }
            }
            Event::Error {
                request_id,
                code,
                message,
            } => {
                // Pushed with no request id while starting: an account that didn't open.
                if request_id.is_none() && self.startup.in_progress() {
                    tracing::warn!("startup failed for an account");
                    self.startup.fail(message);
                    self.sync_startup();
                    return;
                }
                let message = match request_id.and_then(|id| self.pending.remove(&id)) {
                    Some(Pending::LoadOlder(_)) => {
                        update!(self.loading_older = false, loading_older_changed);
                        message
                    }
                    Some(Pending::LoadNewer(_)) => {
                        self.loading_newer = false;
                        message
                    }
                    Some(Pending::LoadAround { .. }) if code == ErrorCode::NotFound => {
                        String::from("That message is no longer in this chat.")
                    }
                    Some(Pending::Edit) if code == ErrorCode::NotAllowed => {
                        format!("Couldn't edit the message: {message}")
                    }
                    Some(Pending::Send { local }) => {
                        let ops = self.timeline.fail(&*self.clock, &local);
                        self.sink.messages(ops);
                        send_failure_text(code, message)
                    }
                    // A backend with no connection to report (a test one): startup's
                    // steps go on telling.
                    Some(Pending::ConnectionState) if code == ErrorCode::Unsupported => return,
                    Some(Pending::MarkRead { chat, up_to }) => {
                        if self.mark_read_failed(code, chat, &up_to) {
                            return;
                        }
                        message
                    }
                    // The tile or the viewer says so, where it happened: no error bar.
                    Some(Pending::Attachment { key, variant }) => {
                        tracing::debug!(?code, ?variant, "an attachment could not be loaded");
                        self.attachment_failed(key, variant, attachment_problem_text(code));
                        return;
                    }
                    _ => message,
                };
                self.report_error(request_id, message);
            }
        }
    }

    /// The core listed the linked accounts: keep the shown one if it's still there (else
    /// show the first), and load every other one's chats for its counts.
    fn accounts_listed(&mut self, ids: Vec<AccountId>) {
        if ids != self.account_ids {
            // An account that went away takes its notifications with it.
            if self.account_ids.iter().any(|a| !ids.contains(a)) {
                let ops = self.notifications.clear();
                self.notifier.apply(ops);
            }
            self.others.retain(|a, _| ids.contains(a));
            self.account_ids = ids;
        }
        let keep = self
            .account
            .clone()
            .filter(|a| self.account_ids.contains(a));
        let shown = keep.or_else(|| self.account_ids.first().cloned());
        let missing: Vec<AccountId> = self
            .account_ids
            .iter()
            .filter(|a| Some(*a) != shown.as_ref() && !self.others.contains_key(*a))
            .cloned()
            .collect();
        for account in missing {
            self.others.insert(account.clone(), ChatList::default());
            self.list_chats(account);
        }
        if shown == self.account {
            self.sync_chat_count();
        } else {
            self.use_account(shown);
        }
    }

    /// Shows this account's chats (or none), closing whatever chat was open. The other
    /// accounts keep running: their lists stay, and so do their notifications.
    fn use_account(&mut self, account: Option<AccountId>) {
        if self.account == account {
            return;
        }
        let previous = self.account.take();
        let list = std::mem::take(&mut self.chats);
        if let Some(previous) = previous
            && self.account_ids.contains(&previous)
        {
            self.others.insert(previous, list);
        }
        self.account = account.clone();
        self.close_viewer();
        self.account_connection = None;
        self.notifications
            .connection_changed(ConnectionState::Connected);
        self.chats = account
            .as_ref()
            .and_then(|a| self.others.remove(a))
            .unwrap_or_default();
        self.sink.chats(vec![ModelOp::Reset(self.chats.rows())]);
        let ops = self.timeline.open(None, false);
        self.jump_returns.clear();
        self.sync_jump_back();
        self.sink.messages(ops);
        self.unseen = false;
        self.sync_chat_count();
        self.sync_header();
        self.sync_window();
        self.sync_startup();
        self.history.clear();
        self.sync_history();
        if let Some(account) = account {
            let request_id = self.request_id();
            self.pending.insert(request_id, Pending::ConnectionState);
            self.submit(Command::GetConnectionState {
                request_id,
                account: account.clone(),
            });
            self.list_chats(account);
        }
    }

    /// Asks for `account`'s chats; the answer replaces the list.
    fn list_chats(&mut self, account: AccountId) {
        let request_id = self.request_id();
        self.pending.insert(request_id, Pending::ListChats);
        self.submit(Command::ListChats {
            request_id,
            account,
        });
    }

    /// Copies the history banner into the properties QML reads.
    fn sync_history(&mut self) {
        let banner = self.history.banner();
        let changed = self.history_kind != banner.kind
            || self.history_text != banner.text
            || self.history_progress.to_bits() != banner.progress.to_bits();
        if changed {
            self.history_kind = banner.kind.to_owned();
            self.history_text = banner.text;
            self.history_progress = banner.progress;
            self.history_changed();
        }
    }

    /// Shows a fixed history import state (`lunfa --preview-history`, for screenshots).
    pub(crate) fn preview_history(&mut self, state: HistoryImport) {
        self.history.freeze_at(state);
        self.sync_history();
    }

    /// The account's profile name ("Club"), when more than one is linked; "Account 2"
    /// (its place in the list) while the core doesn't know the name.
    fn account_label(&self, account: &AccountId) -> Option<String> {
        if self.account_ids.len() < 2 {
            return None;
        }
        let at = self.account_ids.iter().position(|a| a == account)?;
        Some(self.account_name_or_place(account, at))
    }

    /// The account's profile name, or "Account N" for the one at `at` in the list.
    fn account_name_or_place(&self, account: &AccountId, at: usize) -> String {
        self.account_names
            .get(account)
            .cloned()
            .unwrap_or_else(|| format!("Account {}", at.saturating_add(1)))
    }

    /// Notifies about `message` unless it is ours or its chat is on screen. Before the
    /// queue is drained [`Notifications`] says no.
    fn maybe_notify(&mut self, account: &AccountId, message: &Message) {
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

    /// Marks the open chat read up to its newest stored message, when that is on screen
    /// (see [`UiHub::set_viewing`]), something in it is unread, and that message was not
    /// marked already. The badge changes only when the core's `chat_updated` says so.
    fn maybe_mark_read(&mut self) {
        if !self.viewing || self.mark_read_unsupported {
            return;
        }
        let (Some(account), Some(chat)) = (self.account.clone(), self.timeline.chat().cloned())
        else {
            return;
        };
        let unread = self.chats.get(&chat).is_some_and(|c| c.unread_count > 0);
        if !unread && !self.unseen {
            return;
        }
        let Some(up_to) = self.timeline.newest_stored().map(|m| m.id.clone()) else {
            return;
        };
        if self.marked.get(&chat) == Some(&up_to) {
            return;
        }
        self.unseen = false;
        self.marked.insert(chat.clone(), up_to.clone());
        let request_id = self.request_id();
        self.pending.insert(
            request_id,
            Pending::MarkRead {
                chat: chat.clone(),
                up_to: up_to.clone(),
            },
        );
        self.submit(Command::MarkRead {
            request_id,
            account,
            chat,
            up_to,
        });
    }

    /// A mark_read failed. Returns whether to stay quiet about it: `unsupported` (this
    /// backend cannot mark chats read yet) and `not_found` (the chat or message went
    /// away) are nothing the person can act on. Other failures are shown, and the mark is
    /// forgotten so the next chance tries again.
    fn mark_read_failed(&mut self, code: ErrorCode, chat: ChatId, up_to: &MessageId) -> bool {
        match code {
            ErrorCode::Unsupported => {
                tracing::debug!("this backend cannot mark chats read; not asking again");
                self.mark_read_unsupported = true;
                true
            }
            ErrorCode::NotFound => {
                tracing::debug!("mark_read: the chat or message is gone");
                true
            }
            _ => {
                if self.marked.get(&chat) == Some(up_to) {
                    self.marked.remove(&chat);
                }
                false
            }
        }
    }

    /// The key of a picture in the open chat, or `None` if `message` is not loaded,
    /// has no such attachment, or it is not a picture the window draws.
    fn picture_key(&self, message: &str, attachment: &str) -> Option<ThumbnailKey> {
        let message = MessageId::try_from(message).ok()?;
        let attachment = AttachmentId::try_from(attachment).ok()?;
        let found = self.timeline.find(&message)?;
        let summary = found.attachments.iter().find(|a| a.id == attachment)?;
        attachments::is_picture(summary).then(|| (found.chat.clone(), message, attachment))
    }

    /// Asks the core for an attachment's bytes, unless that request is already out.
    fn request_attachment(&mut self, key: ThumbnailKey, variant: AttachmentVariant) {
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
    fn attachment_arrived(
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

    fn attachment_failed(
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

    /// Sends the edit of `message`; the row shows the new text once the core answers.
    fn save_edit(&mut self, message: MessageId, text: &str) -> bool {
        let chars = text.chars().count();
        if chars > TEXT_MAX_CHARS {
            self.report_error(
                None,
                format!(
                    "The message is too long: {chars} characters, the most is {TEXT_MAX_CHARS}."
                ),
            );
            return false;
        }
        let unchanged = self.timeline.find(&message).is_some_and(|m| m.text == text);
        self.cancel_edit();
        if unchanged {
            return true;
        }
        let (Some(account), Some(chat)) = (self.account.clone(), self.timeline.chat().cloned())
        else {
            return false;
        };
        let request_id = self.request_id();
        self.pending.insert(request_id, Pending::Edit);
        self.submit(Command::EditText {
            request_id,
            account,
            chat,
            message,
            text: text.to_owned(),
        });
        true
    }

    fn load_latest_of(&mut self, chat: ChatId) {
        let Some(account) = self.account.clone() else {
            return;
        };
        let request_id = self.request_id();
        self.pending
            .insert(request_id, Pending::LoadLatest(chat.clone()));
        self.submit(Command::LoadMessages {
            request_id,
            account,
            chat,
            before: None,
            after: None,
            around: None,
            limit: LOAD_MESSAGES_DEFAULT,
        });
    }

    /// Copies the open chat's list row into the header properties.
    fn sync_header(&mut self) {
        let (id, title, kind, initials, tint) = match self.timeline.chat() {
            None => (
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                0,
            ),
            Some(chat) => match self.chats.get(chat) {
                Some(summary) => (
                    summary.id.as_str().to_owned(),
                    summary.title.clone(),
                    kind_name(summary.kind).to_owned(),
                    format::initials(&summary.title),
                    format::tint(summary.id.as_str()),
                ),
                None => (
                    chat.as_str().to_owned(),
                    String::new(),
                    String::new(),
                    String::from("?"),
                    format::tint(chat.as_str()),
                ),
            },
        };
        let changed = self.current_chat_id != id
            || self.current_chat_title != title
            || self.current_chat_kind != kind
            || self.current_chat_initials != initials
            || self.current_chat_tint != tint;
        if changed {
            self.current_chat_id = id;
            self.current_chat_title = title;
            self.current_chat_kind = kind;
            self.current_chat_initials = initials;
            self.current_chat_tint = tint;
            self.current_chat_changed();
        }
    }

    fn sync_window(&mut self) {
        // An edit belongs to its chat: switching chats ends it.
        if self
            .editing
            .as_ref()
            .is_some_and(|id| self.timeline.find(id).is_none())
        {
            self.cancel_edit();
        }
        update!(
            self.has_older = self.timeline.has_older(),
            has_older_changed
        );
        update!(
            self.at_latest = self.timeline.at_latest(),
            at_latest_changed
        );
    }

    fn sync_chat_count(&mut self) {
        let count = i32::try_from(self.chats.len()).unwrap_or(i32::MAX);
        update!(self.chat_count = count, chat_count_changed);
        let badge = self.notifications.prefs().badge;
        let count = |list: &ChatList| match badge {
            BadgeCount::Messages => list.unread_total(),
            BadgeCount::Chats => list.unread_chats(),
        };
        let total = self
            .others
            .values()
            .fold(count(&self.chats), |sum, l| sum.saturating_add(count(l)));
        self.sync_accounts();
        let unread = i32::try_from(total).unwrap_or(i32::MAX);
        if self.unread_total != unread {
            self.unread_total = unread;
            self.unread_total_changed();
            self.tray_icon = crate::tray::icon_file(total);
            self.tray_icon_changed();
        }
    }

    /// The switcher's list: every account with its label, initials and unread count.
    fn sync_accounts(&mut self) {
        let many = self.account_ids.len() > 1;
        let list: Vec<serde_json::Value> = self
            .account_ids
            .iter()
            .enumerate()
            .map(|(i, id)| {
                let current = self.account.as_ref() == Some(id);
                let unread = if current {
                    self.chats.unread_total()
                } else {
                    self.others.get(id).map_or(0, ChatList::unread_total)
                };
                let label = if many {
                    self.account_name_or_place(id, i)
                } else {
                    self.account_names
                        .get(id)
                        .cloned()
                        .unwrap_or_else(|| String::from("Account"))
                };
                // The name's initials, or the account's place in the list.
                let initials = match self.account_names.get(id) {
                    Some(name) => format::initials(name),
                    None => i.saturating_add(1).to_string(),
                };
                serde_json::json!({
                    "id": id.as_str(),
                    "label": label,
                    "initials": initials,
                    "unread": unread,
                    "current": current,
                })
            })
            .collect();
        let json = serde_json::Value::Array(list).to_string();
        let current = self
            .account
            .as_ref()
            .map(|a| a.as_str().to_owned())
            .unwrap_or_default();
        if json != self.account_list || current != self.current_account {
            self.account_list = json;
            self.current_account = current;
            self.account_list_changed();
        }
    }

    fn request_id(&mut self) -> RequestId {
        let id = RequestId(self.next_request);
        self.next_request = self.next_request.saturating_add(1);
        id
    }

    /// An id for a message shown before the core has stored it.
    fn local_id(&mut self) -> Option<MessageId> {
        let n = self.next_local;
        self.next_local = self.next_local.saturating_add(1);
        // Only letters, digits and '-': always valid.
        MessageId::try_from(format!("{LOCAL_ID_PREFIX}{n}")).ok()
    }

    fn submit(&mut self, command: Command) {
        if let Err(err) = self.commands.try_submit(command) {
            self.apply(err.into_event());
        }
    }

    /// The person closed the history banner (only an ended import can be closed).
    #[qslot]
    fn dismiss_history(&mut self) {
        if self.history.dismiss() {
            self.sync_history();
        }
    }

    /// Shows a fixed startup state, ignoring the core's (`lunfa --preview-startup`, for
    /// screenshots of the startup screen).
    /// `error` comes during the step it names, as an account's error would.
    pub(crate) fn preview_startup(
        &mut self,
        state: StartupState,
        elapsed_ms: u64,
        error: Option<(StartupState, String)>,
    ) {
        let now = Instant::now();
        match error {
            // An account that didn't open during an earlier step: marked there, and
            // startup went on.
            Some((during, error)) if during != state => {
                self.startup.freeze_at(during, 0, None, now);
                self.startup.fail(error);
                self.startup.freeze_at(state, elapsed_ms, None, now);
            }
            // The step under way failed: startup stopped there, waiting for Retry.
            Some((_, error)) => self.startup.freeze_at(state, elapsed_ms, Some(error), now),
            None => self.startup.freeze_at(state, elapsed_ms, None, now),
        }
        self.sync_startup();
    }

    /// Copies the startup view into the properties QML reads.
    fn sync_startup(&mut self) {
        let mut changed = false;
        if self.startup_step != self.startup.step() {
            self.startup_step = self.startup.step();
            changed = true;
        }
        if self.startup_step_ms != self.startup.step_ms() {
            self.startup_step_ms = self.startup.step_ms().to_vec();
            changed = true;
        }
        if self.startup_errors != self.startup.errors() {
            self.startup_errors = self.startup.errors().to_vec();
            changed = true;
        }
        if self.startup_blocking != self.startup.blocking() {
            self.startup_blocking = self.startup.blocking();
            changed = true;
        }
        if self.startup_failed != self.startup.failed() {
            self.startup_failed = self.startup.failed();
            changed = true;
        }
        if self.startup_error_step != self.startup.error_step() {
            self.startup_error_step = self.startup.error_step();
            changed = true;
        }
        if changed {
            self.startup_changed();
        }
        use crate::startup::connection;
        let shown = match self.account_connection {
            // Startup stopped on a failed step: Retry, whatever the socket says.
            _ if self.startup.connection() == connection::FAILED => connection::FAILED,
            Some(ConnectionState::Offline) => connection::OFFLINE,
            Some(ConnectionState::Connecting) => connection::CONNECTING,
            Some(ConnectionState::CatchingUp) => connection::CATCHING_UP,
            Some(ConnectionState::Connected) => connection::NONE,
            // Until the core says, startup's steps tell.
            None => self.startup.connection(),
        };
        update!(self.connection = shown.to_owned(), connection_changed);
    }

    fn report_error(&mut self, request_id: Option<RequestId>, message: String) {
        tracing::warn!(request_id = ?request_id, "command failed");
        // QML has no u64; ids start at 1 and count up, so -1 means "no id".
        let qml_id = request_id
            .and_then(|id| i64::try_from(id.0).ok())
            .unwrap_or(-1);
        self.last_error.clone_from(&message);
        self.last_error_changed();
        self.error_occurred(qml_id, message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;

    use lunfa_core::{
        AccountSummary, Backend, BackendError, ChatSummary, Core, DEMO_ACCOUNT, DEMO_ATTACHMENT,
        DEMO_ATTACHMENT_CHAT, DEMO_ATTACHMENT_MESSAGE, DEMO_EXAMPLE_CHAT, DEMO_SECOND_ACCOUNT,
        FakeBackend, MessagePage, SendAllowList, Server, StartupState, Update,
    };
    use tokio::sync::mpsc::Receiver;
    use tokio::sync::mpsc::error::TryRecvError;

    use crate::chats::ChatRow;
    use crate::chats::tests::play;
    use crate::format::tests::CLOCK;
    use crate::models::ModelOp;
    use crate::timeline::MessageRow;

    /// A sink that plays every op onto plain vectors, as the Qt models would.
    #[derive(Debug, Clone, Default)]
    struct Models {
        chats: Rc<RefCell<Vec<ChatRow>>>,
        messages: Rc<RefCell<Vec<MessageRow>>>,
    }

    impl ModelSink for Models {
        fn chats(&self, ops: Vec<ModelOp<ChatRow>>) {
            play(&mut self.chats.borrow_mut(), ops);
        }

        fn messages(&self, ops: Vec<ModelOp<MessageRow>>) {
            play(&mut self.messages.borrow_mut(), ops);
        }
    }

    impl Models {
        fn chat_titles(&self) -> Vec<String> {
            self.chats
                .borrow()
                .iter()
                .map(|r| r.title.clone())
                .collect()
        }

        fn message_count(&self) -> usize {
            self.messages.borrow().len()
        }

        fn newest(&self) -> MessageRow {
            self.messages.borrow().first().cloned().unwrap_or_default()
        }
    }

    struct Rig {
        hub: UiHub,
        models: Models,
        core: Core,
        events: Receiver<Event>,
        /// Every notification change the hub asked for, in order.
        notes: Rc<RefCell<Vec<NotifyOp>>>,
    }

    /// Records notification changes instead of showing them.
    #[derive(Debug)]
    struct Recorder(Rc<RefCell<Vec<NotifyOp>>>);

    impl Notifier for Recorder {
        fn apply(&self, ops: Vec<NotifyOp>) {
            self.0.borrow_mut().extend(ops);
        }
    }

    /// A hub wired to a real core on `backend`. No Qt app runs: qtbridge makes signal
    /// emits no-ops until the object is exposed to QML.
    fn rig(backend: fn() -> FakeBackend, open_on_start: Option<&str>) -> Rig {
        let (core, events) = Core::spawn(backend).unwrap();
        wire(core, events, open_on_start)
    }

    /// The demo data, but claiming to talk to Signal's staging servers, so the core
    /// guards its sends with the allow-list exactly as it guards presage's.
    #[derive(Debug)]
    struct OnStaging(FakeBackend);

    impl Backend for OnStaging {
        fn name(&self) -> &'static str {
            self.0.name()
        }

        fn server(&self) -> Option<Server> {
            Some(Server::Staging)
        }

        async fn accounts(&self) -> Result<Vec<AccountSummary>, BackendError> {
            self.0.accounts().await
        }

        async fn link_device(
            &self,
            device_name: &str,
            on_url: &mut dyn FnMut(String),
        ) -> Result<AccountSummary, BackendError> {
            self.0.link_device(device_name, on_url).await
        }

        async fn chats(&self, account: &AccountId) -> Result<Vec<ChatSummary>, BackendError> {
            self.0.chats(account).await
        }

        async fn messages(
            &self,
            account: &AccountId,
            chat: &ChatId,
            before: Option<&MessageId>,
            limit: u32,
        ) -> Result<MessagePage, BackendError> {
            self.0.messages(account, chat, before, limit).await
        }

        async fn send_text(
            &self,
            account: &AccountId,
            chat: &ChatId,
            text: &str,
        ) -> Result<Message, BackendError> {
            self.0.send_text(account, chat, text).await
        }

        async fn mark_read(
            &self,
            account: &AccountId,
            chat: &ChatId,
            up_to: &MessageId,
        ) -> Result<(), BackendError> {
            self.0.mark_read(account, chat, up_to).await
        }

        async fn next_update(&self) -> Update {
            self.0.next_update().await
        }
    }

    fn wire(core: Core, events: Receiver<Event>, open_on_start: Option<&str>) -> Rig {
        let models = Models::default();
        let mut hub = UiHub::new(
            core.sender(),
            Box::new(models.clone()),
            Box::new(CLOCK),
            open_on_start.map(|id| ChatId::try_from(id).unwrap()),
            Prefs::default(),
        );
        let notes = Rc::new(RefCell::new(Vec::new()));
        hub.set_notifier(Box::new(Recorder(Rc::clone(&notes))));
        Rig {
            hub,
            models,
            core,
            events,
            notes,
        }
    }

    impl Rig {
        /// Feeds events to the hub until the core has been quiet for a while (answers can
        /// lead to new commands, as accounts lead to the chat list).
        fn settle(&mut self) {
            let mut quiet = Duration::ZERO;
            let step = Duration::from_millis(5);
            while quiet < Duration::from_millis(150) {
                match self.events.try_recv() {
                    Ok(event) => {
                        self.hub.apply_events(vec![event]);
                        quiet = Duration::ZERO;
                    }
                    Err(TryRecvError::Empty) => {
                        std::thread::sleep(step);
                        quiet += step;
                    }
                    Err(TryRecvError::Disconnected) => return,
                }
            }
        }

        fn demo() -> Self {
            let mut rig = rig(FakeBackend::demo_static, None);
            rig.hub.refresh();
            rig.settle();
            rig
        }

        /// Feeds events for `time`, whatever arrives (the live demo's replies), then
        /// settles.
        fn pump_for(&mut self, time: Duration) {
            let end = Instant::now() + time;
            while Instant::now() < end {
                match self.events.try_recv() {
                    Ok(event) => self.hub.apply_events(vec![event]),
                    Err(TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(5)),
                    Err(TryRecvError::Disconnected) => return,
                }
            }
            self.settle();
        }

        /// The chat-list row of `chat`.
        fn row(&self, chat: &str) -> ChatRow {
            self.models
                .chats
                .borrow()
                .iter()
                .find(|r| r.key == chat)
                .cloned()
                .unwrap_or_default()
        }

        /// (unread, badge) of `chat`'s row.
        fn badge(&self, chat: &str) -> (i32, String) {
            let row = self.row(chat);
            (row.unread, row.badge)
        }

        /// The mark_read requests waiting for an answer: (chat, up to).
        fn marks_pending(&self) -> Vec<(String, String)> {
            self.hub
                .pending
                .values()
                .filter_map(|p| match p {
                    Pending::MarkRead { chat, up_to } => {
                        Some((chat.as_str().to_owned(), up_to.as_str().to_owned()))
                    }
                    _ => None,
                })
                .collect()
        }

        /// The request id of the one mark_read waiting for an answer.
        fn mark_request(&self) -> RequestId {
            let ids: Vec<RequestId> = self
                .hub
                .pending
                .iter()
                .filter(|(_, p)| matches!(p, Pending::MarkRead { .. }))
                .map(|(id, _)| *id)
                .collect();
            assert_eq!(ids.len(), 1, "{:?}", self.hub.pending);
            ids[0]
        }

        fn marked(&self, chat: &str) -> Option<String> {
            self.hub
                .marked
                .get(&ChatId::try_from(chat).unwrap())
                .map(|id| id.as_str().to_owned())
        }

        /// The demo data behind the send allow-list `allow` (as in
        /// `LUNFA_SEND_ALLOW_LIST`), the way the window runs presage.
        fn on_staging(allow: &str) -> Self {
            let allow = SendAllowList::parse(allow).unwrap();
            let (core, events) =
                Core::spawn_with(allow, || OnStaging(FakeBackend::demo_static())).unwrap();
            let mut rig = wire(core, events, None);
            rig.hub.refresh();
            rig.settle();
            rig
        }

        fn account() -> AccountId {
            AccountId::try_from(DEMO_ACCOUNT).unwrap()
        }

        /// The notifications shown since the last call, as (title, body).
        fn take_shown(&self) -> Vec<(String, String)> {
            self.take_notes()
                .into_iter()
                .filter_map(|op| match op {
                    NotifyOp::Show(t) => Some((t.title, t.body)),
                    NotifyOp::Close(_) => None,
                })
                .collect()
        }

        fn take_notes(&self) -> Vec<NotifyOp> {
            std::mem::take(&mut *self.notes.borrow_mut())
        }

        /// Delivers `message` as if it had just arrived.
        fn arrive(&mut self, message: Message) {
            self.hub.apply_events(vec![Event::MessageAdded {
                account: Rig::account(),
                message,
            }]);
        }

        fn finish(self) {
            self.core.shutdown().unwrap();
        }
    }

    #[test]
    fn refresh_sends_commands_whose_answers_fill_the_window() {
        let mut rig = rig(FakeBackend::new, None);
        rig.hub.refresh();
        rig.settle();
        assert_eq!(rig.hub.backend, "fake (no Signal connection)");
        assert_eq!(rig.hub.server, "", "the fake talks to no servers");
        assert_eq!(rig.hub.startup_state, StartupState::Ready.as_str());
        assert_eq!(rig.hub.accounts, "none linked");
        assert_eq!(rig.hub.chat_count, 0);
        assert_eq!(rig.hub.last_error, "");
        rig.finish();
    }

    #[test]
    fn the_first_account_s_chats_fill_the_list() {
        let rig = Rig::demo();
        assert_eq!(
            rig.models.chat_titles(),
            [
                "Martín",
                "Ana",
                "Asado del domingo",
                "Note to Self",
                "Sofía"
            ]
        );
        assert_eq!(rig.hub.chat_count, 5);
        let martin = rig.models.chats.borrow()[0].clone();
        assert_eq!(martin.unread, 2);
        assert_eq!(martin.preview, "Si hay, llevo el vino 🍷");
        assert!(rig.hub.current_chat_id.is_empty(), "nothing open yet");
        rig.finish();
    }

    #[test]
    fn opening_a_chat_shows_its_header_and_newest_messages() {
        let mut rig = Rig::demo();
        rig.hub.open_chat(DEMO_EXAMPLE_CHAT.to_owned());
        assert_eq!(
            rig.hub.current_chat_title, "Ana",
            "the header shows at once"
        );
        rig.settle();
        assert_eq!(rig.models.message_count(), 50);
        assert!(rig.hub.has_older);
        assert!(rig.hub.at_latest);
        assert_eq!(rig.hub.current_chat_kind, "direct");
        assert_eq!(rig.hub.current_chat_initials, "A");
        rig.finish();
    }

    #[test]
    fn a_jump_to_an_old_message_loads_around_it_then_pages_down_to_the_newest() {
        let mut rig = Rig::demo();
        rig.hub.open_chat(DEMO_EXAMPLE_CHAT.to_owned());
        rig.settle();
        let target = format!("{DEMO_EXAMPLE_CHAT}-0100");
        rig.hub.jump_to_message(target.clone());
        rig.settle();
        let keys = |rig: &Rig| -> Vec<String> {
            rig.models
                .messages
                .borrow()
                .iter()
                .map(|r| r.key.clone())
                .collect()
        };
        assert!(keys(&rig).contains(&target), "the quoted message is loaded");
        assert!(!rig.hub.at_latest);
        assert!(rig.hub.has_older);
        let mut pages = 0;
        while !rig.hub.at_latest {
            rig.hub.load_newer();
            let before = rig.hub.next_request;
            rig.hub.load_newer();
            assert_eq!(
                rig.hub.next_request, before,
                "no second request while loading"
            );
            rig.settle();
            pages += 1;
            assert!(pages < 10, "paging down never ends");
        }
        let keys = keys(&rig);
        let unique: std::collections::HashSet<&String> = keys.iter().collect();
        assert_eq!(unique.len(), keys.len(), "no message shows twice");
        assert_eq!(keys.first(), Some(&format!("{DEMO_EXAMPLE_CHAT}-0299")));
        rig.finish();
    }

    #[test]
    fn the_down_button_goes_back_to_the_reply_we_jumped_from() {
        let mut rig = Rig::demo();
        rig.hub.open_chat(String::from("group-asado"));
        rig.settle();
        let (reply, quoted) = rig
            .models
            .messages
            .borrow()
            .iter()
            .find_map(|r| {
                let extras: serde_json::Value = serde_json::from_str(&r.extras).ok()?;
                let key = extras["quote"]["key"].as_str()?.to_owned();
                (!key.is_empty()).then(|| (r.key.clone(), key))
            })
            .expect("the demo group has a reply");
        assert!(!rig.hub.can_jump_back);
        rig.hub.jump_to_quote(quoted, reply);
        assert!(rig.hub.can_jump_back);
        assert!(rig.hub.jump_back());
        assert!(!rig.hub.can_jump_back);
        assert!(!rig.hub.jump_back(), "then the button goes to the bottom");
        rig.hub
            .jump_to_quote(String::from("x"), String::from("not-loaded"));
        assert!(!rig.hub.can_jump_back, "only a reply on screen is kept");
        rig.finish();
    }

    #[test]
    fn a_jump_to_a_message_not_in_the_chat_says_so() {
        let mut rig = Rig::demo();
        rig.hub.open_chat(DEMO_EXAMPLE_CHAT.to_owned());
        rig.settle();
        rig.hub.jump_to_message(String::from("no-such-message"));
        rig.settle();
        assert_eq!(
            rig.hub.last_error,
            "That message is no longer in this chat."
        );
        assert!(rig.hub.at_latest, "the view stays where it was");
        rig.finish();
    }

    #[test]
    fn up_edits_our_last_message_and_enter_saves_it() {
        let mut rig = Rig::demo();
        rig.hub.open_chat(String::from("group-asado"));
        rig.settle();
        let text = rig.hub.edit_last();
        assert_eq!(text, "Yo voy");
        assert_eq!(rig.hub.editing_text, "Yo voy");
        // Saved unchanged: nothing to send.
        let before = rig.hub.next_request;
        assert!(rig.hub.send_text(String::from("Yo voy ")));
        assert_eq!(rig.hub.next_request, before);
        assert_eq!(rig.hub.editing_text, "");
        let count = rig.models.message_count();
        rig.hub.edit_last();
        assert!(rig.hub.send_text(String::from("Yo voy, llevo hielo")));
        assert_eq!(
            rig.hub.editing_text, "",
            "the composer is free again at once"
        );
        rig.settle();
        assert_eq!(rig.models.message_count(), count, "an edit adds no message");
        let row = rig
            .models
            .messages
            .borrow()
            .iter()
            .find(|r| r.text == "Yo voy, llevo hielo")
            .cloned()
            .expect("the row shows the new text");
        assert!(row.time.starts_with("edited"), "{}", row.time);
        assert!(rig.hub.pending.is_empty(), "the answer cleared the request");
        rig.finish();
    }

    #[test]
    fn switching_chats_or_esc_ends_an_edit() {
        let mut rig = Rig::demo();
        rig.hub.open_chat(String::from("group-asado"));
        rig.settle();
        rig.hub.edit_last();
        rig.hub.cancel_edit();
        assert_eq!(rig.hub.editing_text, "");
        rig.hub.edit_last();
        rig.hub.open_chat(DEMO_EXAMPLE_CHAT.to_owned());
        assert_eq!(
            rig.hub.editing_text, "",
            "the edit stays behind with its chat"
        );
        rig.settle();
        assert!(rig.hub.editing.is_none());
        rig.finish();
    }

    #[test]
    fn scrolling_up_pages_through_all_300_messages_one_request_at_a_time() {
        let mut rig = Rig::demo();
        rig.hub.open_chat(DEMO_EXAMPLE_CHAT.to_owned());
        rig.settle();
        let mut pages = 0;
        while rig.hub.has_older {
            rig.hub.load_older();
            assert!(rig.hub.loading_older);
            let before = rig.hub.next_request;
            rig.hub.load_older();
            assert_eq!(
                rig.hub.next_request, before,
                "no second request while loading"
            );
            rig.settle();
            assert!(!rig.hub.loading_older);
            pages += 1;
            assert!(pages < 10, "paging never ends");
        }
        assert_eq!(pages, 5);
        assert_eq!(rig.models.message_count(), 300);
        let ids: std::collections::HashSet<String> = rig
            .models
            .messages
            .borrow()
            .iter()
            .map(|r| r.key.clone())
            .collect();
        assert_eq!(ids.len(), 300, "no duplicates");
        rig.finish();
    }

    #[test]
    fn group_chats_name_their_senders() {
        let mut rig = Rig::demo();
        rig.hub.open_chat("group-asado".to_owned());
        rig.settle();
        assert_eq!(rig.hub.current_chat_kind, "group");
        let rows = rig.models.messages.borrow().clone();
        let newest = rows.first().unwrap();
        assert_eq!(
            (newest.sender.as_str(), newest.show_sender),
            ("Lucía", true)
        );
        assert!(rows.iter().filter(|r| r.mine).all(|r| !r.show_sender));
        rig.finish();
    }

    #[test]
    fn a_stale_answer_for_the_previous_chat_is_dropped() {
        let mut rig = Rig::demo();
        rig.hub.open_chat(DEMO_EXAMPLE_CHAT.to_owned());
        rig.hub.open_chat("chat-martin".to_owned());
        rig.settle();
        assert_eq!(rig.hub.current_chat_title, "Martín");
        assert_eq!(
            rig.models.message_count(),
            5,
            "Martín's five, not Ana's fifty"
        );
        rig.finish();
    }

    #[test]
    fn open_on_start_opens_the_chat_once_the_list_arrives() {
        let mut rig = rig(FakeBackend::demo_static, Some("chat-martin"));
        rig.hub.refresh();
        rig.settle();
        assert_eq!(rig.hub.current_chat_title, "Martín");
        assert_eq!(rig.models.message_count(), 5);
        rig.finish();
    }

    #[test]
    fn a_sent_message_shows_at_once_then_as_stored() {
        let mut rig = Rig::demo();
        rig.hub.open_chat("chat-martin".to_owned());
        rig.settle();
        assert!(rig.hub.send_text("  Dale, nos vemos\n".to_owned()));
        let echo = rig.models.newest();
        assert_eq!(
            (echo.text.as_str(), echo.status.as_str()),
            ("Dale, nos vemos", "sending")
        );
        assert!(echo.mine);
        rig.settle();
        let stored = rig.models.newest();
        assert_eq!(stored.status, "sent");
        assert!(!stored.key.starts_with("local-"), "{}", stored.key);
        assert_eq!(rig.models.message_count(), 6);
        // The chat list row follows (Martín was already on top).
        let row = rig.models.chats.borrow()[0].clone();
        assert_eq!(
            (row.title.as_str(), row.preview.as_str()),
            ("Martín", "Dale, nos vemos")
        );
        rig.finish();
    }

    #[test]
    fn send_text_refuses_what_it_cannot_send() {
        let mut rig = Rig::demo();
        assert!(!rig.hub.send_text("hola".to_owned()), "no chat open");
        rig.hub.open_chat("chat-martin".to_owned());
        rig.settle();
        assert!(!rig.hub.send_text(" \n\t".to_owned()));
        assert!(!rig.hub.send_text("a".repeat(TEXT_MAX_CHARS + 1)));
        assert!(
            rig.hub.last_error.contains("too long"),
            "{}",
            rig.hub.last_error
        );
        assert_eq!(rig.models.message_count(), 5);
        rig.finish();
    }

    #[test]
    fn a_failed_send_is_marked_failed() {
        let mut rig = Rig::demo();
        rig.hub.open_chat("chat-martin".to_owned());
        rig.settle();
        assert!(rig.hub.send_text("hola".to_owned()));
        let request = RequestId(rig.hub.next_request - 1);
        // Drop the real answer and fail the request instead.
        rig.hub.pending.retain(|id, _| *id == request);
        rig.hub.apply_events(vec![Event::Error {
            request_id: Some(request),
            code: ErrorCode::Backend,
            message: "no network".into(),
        }]);
        assert_eq!(rig.models.newest().status, "failed");
        assert_eq!(rig.hub.last_error, "no network");
        rig.finish();
    }

    fn incoming(id: &str, chat: &str) -> Message {
        Message {
            id: MessageId::try_from(id).unwrap(),
            chat: ChatId::try_from(chat).unwrap(),
            from_me: false,
            sender_name: Some("Martín".into()),
            text: "¿y?".into(),
            sent_at_ms: crate::format::tests::NOW,
            status: None,
            attachments: Vec::new(),
            extras: lunfa_core::MessageExtras::default(),
        }
    }

    #[test]
    fn opening_a_chat_marks_it_read_and_the_badge_follows_chat_updated() {
        let mut rig = Rig::demo();
        assert_eq!(rig.badge("chat-martin"), (2, "2".into()));
        rig.hub.set_viewing(false);
        rig.hub.open_chat("chat-martin".to_owned());
        rig.settle();
        assert!(rig.marks_pending().is_empty(), "not on screen: not marked");
        assert_eq!(rig.marked("chat-martin"), None);

        rig.hub.set_viewing(true);
        assert_eq!(
            rig.marks_pending(),
            [("chat-martin".into(), "chat-martin-0004".into())],
            "marked up to the newest message"
        );
        assert_eq!(
            rig.badge("chat-martin"),
            (2, "2".into()),
            "never cleared before the core says so"
        );
        rig.settle();
        assert_eq!(rig.badge("chat-martin"), (0, String::new()));
        assert!(rig.hub.pending.is_empty(), "marked_read clears it");
        assert_eq!(rig.hub.last_error, "");

        // Nothing new: the same mark is not sent again.
        rig.hub.set_viewing(false);
        rig.hub.set_viewing(true);
        assert!(rig.marks_pending().is_empty());
        rig.finish();
    }

    #[test]
    fn opening_a_chat_while_viewing_marks_it_once_its_messages_arrive() {
        let mut rig = Rig::demo();
        rig.hub.set_viewing(true);
        rig.hub.open_chat("group-asado".to_owned());
        assert!(rig.marks_pending().is_empty(), "no messages loaded yet");
        rig.settle();
        assert_eq!(rig.badge("group-asado"), (0, String::new()));
        assert!(rig.marked("group-asado").is_some());
        rig.finish();
    }

    #[test]
    fn a_chat_with_nothing_unread_is_not_marked() {
        let mut rig = Rig::demo();
        rig.hub.set_viewing(true);
        rig.hub.open_chat("chat-sofia".to_owned());
        rig.settle();
        assert_eq!(rig.marked("chat-sofia"), None);
        rig.finish();
    }

    #[test]
    fn a_reply_is_marked_read_only_while_the_newest_messages_are_on_screen() {
        // The live demo: Martín replies 3 s after each send.
        let mut rig = rig(FakeBackend::demo, None);
        rig.hub.refresh();
        rig.settle();
        rig.hub.set_viewing(true);
        rig.hub.open_chat("chat-martin".to_owned());
        rig.settle();
        assert_eq!(rig.badge("chat-martin").0, 0);

        // Scrolled up, or the window inactive: QML reports both as not viewing.
        rig.hub.set_viewing(false);
        assert!(rig.hub.send_text("¿venís?".to_owned()));
        rig.pump_for(Duration::from_millis(3_500));
        let reply = rig.models.newest();
        assert!(!reply.mine, "Martín replied");
        assert_eq!(rig.badge("chat-martin"), (1, "1".into()), "left unread");
        assert_ne!(
            rig.marked("chat-martin").as_deref(),
            Some(reply.key.as_str())
        );

        // Back at the bottom of the active window: marked.
        rig.hub.set_viewing(true);
        rig.settle();
        assert_eq!(rig.badge("chat-martin").0, 0);
        assert_eq!(rig.marked("chat-martin"), Some(reply.key));

        // Viewing while the reply comes in: marked as it arrives.
        assert!(rig.hub.send_text("dale".to_owned()));
        rig.pump_for(Duration::from_millis(3_500));
        let reply = rig.models.newest();
        assert!(!reply.mine);
        assert_eq!(rig.marked("chat-martin"), Some(reply.key));
        assert_eq!(rig.badge("chat-martin").0, 0);
        assert_eq!(rig.hub.last_error, "");
        rig.finish();
    }

    #[test]
    fn not_found_is_quiet() {
        let mut rig = Rig::demo();
        rig.hub.set_viewing(true);
        rig.hub.open_chat("chat-martin".to_owned());
        rig.settle();
        // A message the demo backend does not know: the core answers not_found.
        rig.hub.apply_events(vec![Event::MessageAdded {
            account: Rig::account(),
            message: incoming("x-1", "chat-martin"),
        }]);
        assert_eq!(rig.marks_pending(), [("chat-martin".into(), "x-1".into())]);
        rig.settle();
        assert!(rig.hub.pending.is_empty(), "not_found clears it");
        assert_eq!(rig.hub.last_error, "", "no toast");
        rig.finish();
    }

    #[test]
    fn unsupported_is_quiet_and_not_asked_again() {
        let mut rig = Rig::demo();
        rig.hub.open_chat("chat-martin".to_owned());
        rig.settle();
        rig.hub.set_viewing(true);
        let request = rig.mark_request();
        // Answer as presage did before it could mark chats read.
        rig.hub.pending.retain(|id, _| *id == request);
        rig.hub.apply_events(vec![Event::Error {
            request_id: Some(request),
            code: ErrorCode::Unsupported,
            message: "not yet".into(),
        }]);
        assert!(rig.hub.pending.is_empty());
        assert_eq!(rig.hub.last_error, "", "no toast");
        rig.hub.apply_events(vec![Event::MessageAdded {
            account: Rig::account(),
            message: incoming("x-1", "chat-martin"),
        }]);
        assert!(rig.marks_pending().is_empty(), "not asked again");
        rig.finish();
    }

    #[test]
    fn other_mark_read_failures_show_and_are_tried_again() {
        let mut rig = Rig::demo();
        rig.hub.open_chat("chat-martin".to_owned());
        rig.settle();
        rig.hub.set_viewing(true);
        let request = rig.mark_request();
        rig.hub.pending.retain(|id, _| *id == request);
        rig.hub.apply_events(vec![Event::Error {
            request_id: Some(request),
            code: ErrorCode::Backend,
            message: "no network".into(),
        }]);
        assert_eq!(rig.hub.last_error, "no network");
        assert_eq!(rig.marked("chat-martin"), None, "forgotten, to try again");
        rig.hub.set_viewing(false);
        rig.hub.set_viewing(true);
        assert_eq!(rig.marks_pending().len(), 1, "tried again");
        rig.finish();
    }

    #[test]
    fn a_send_the_allow_list_refuses_says_so_and_is_marked_not_sent() {
        let mut rig = Rig::on_staging("");
        assert_eq!(rig.hub.server, "staging");
        rig.hub.open_chat("chat-martin".to_owned());
        rig.settle();
        assert!(rig.hub.send_text("hola".to_owned()));
        rig.settle();
        let refused = rig.models.newest();
        assert!(refused.mine);
        assert_eq!(refused.status, "failed", "the bubble shows it was not sent");
        assert!(
            refused.key.starts_with("local-"),
            "never stored: {}",
            refused.key
        );
        assert_eq!(
            rig.hub.last_error,
            "Not sent: this chat isn't on the send allow-list (LUNFA_SEND_ALLOW_LIST)."
        );
        assert!(rig.hub.pending.is_empty());
        // The chat list did not move: nothing was sent.
        let row = rig.models.chats.borrow()[0].clone();
        assert_eq!(row.preview, "Si hay, llevo el vino 🍷");
        rig.finish();
    }

    #[test]
    fn a_chat_on_the_allow_list_sends_as_usual() {
        let mut rig = Rig::on_staging("note-to-self, chat-martin");
        rig.hub.open_chat("chat-martin".to_owned());
        rig.settle();
        assert!(rig.hub.send_text("hola".to_owned()));
        rig.settle();
        assert_eq!(rig.models.newest().status, "sent");
        assert_eq!(rig.hub.last_error, "");
        rig.finish();
    }

    #[test]
    fn other_send_failures_keep_the_core_s_words() {
        assert_eq!(
            send_failure_text(ErrorCode::Backend, "no network".into()),
            "no network"
        );
        assert!(
            send_failure_text(ErrorCode::NotAllowed, "add it with --allow-send".into())
                .starts_with("Not sent: ")
        );
    }

    #[test]
    fn the_history_banner_follows_the_account_on_screen() {
        let mut rig = Rig::demo();
        let account = rig.hub.account.clone().unwrap();
        let other = AccountId::try_from("someone-else").unwrap();
        let push = |account: &AccountId, progress| Event::HistoryImport {
            account: account.clone(),
            progress,
        };
        rig.hub
            .apply_events(vec![push(&other, HistoryImport::WaitingForPhone)]);
        assert_eq!(rig.hub.history_kind, "", "not the account on screen");
        rig.hub.apply_events(vec![push(
            &account,
            HistoryImport::Downloading {
                received_bytes: 1024,
                total_bytes: Some(4096),
            },
        )]);
        assert_eq!(rig.hub.history_kind, "working");
        assert!((rig.hub.history_progress - 0.25).abs() < 1e-9);
        rig.hub.dismiss_history();
        assert_eq!(
            rig.hub.history_kind, "working",
            "can't close it while it runs"
        );
        let lists_before = rig
            .hub
            .pending
            .values()
            .filter(|p| matches!(p, Pending::ListChats))
            .count();
        rig.hub.apply_events(vec![push(
            &account,
            HistoryImport::Done {
                chats: 2,
                messages: 30,
                skipped: 0,
            },
        )]);
        assert_eq!(rig.hub.history_kind, "done");
        assert_eq!(
            rig.hub
                .pending
                .values()
                .filter(|p| matches!(p, Pending::ListChats))
                .count(),
            lists_before + 1,
            "the imported chats are read again"
        );
        rig.hub.dismiss_history();
        assert_eq!(rig.hub.history_kind, "");
        assert_eq!(rig.hub.history_text, "");
        rig.settle();
        rig.finish();
    }

    #[test]
    fn startup_steps_and_failures_reach_the_startup_screen() {
        // Nothing applied yet: the core's own startup events wait in the queue.
        let mut rig = rig(FakeBackend::demo_static, None);
        rig.hub.apply_events(vec![Event::StartupState {
            request_id: None,
            account: None,
            state: StartupState::Keyring,
            elapsed_ms: 0,
            failure: None,
        }]);
        assert_eq!(rig.hub.startup_step, 0);
        assert!(
            rig.hub.startup_blocking,
            "nothing to show while the keyring answers"
        );
        // An account that didn't open: an error with no request id, while starting.
        rig.hub.apply_events(vec![
            Event::Error {
                request_id: None,
                code: ErrorCode::Timeout,
                message: "account 1: the keyring didn't answer".into(),
            },
            Event::StartupState {
                request_id: None,
                account: None,
                state: StartupState::Ready,
                elapsed_ms: 0,
                failure: None,
            },
        ]);
        assert_eq!(
            rig.hub.startup_errors,
            ["account 1: the keyring didn't answer"]
        );
        assert!(
            rig.hub.last_error.is_empty(),
            "not the conversation's error bar"
        );
        assert!(
            rig.hub.startup_blocking,
            "the failure stays until the person carries on"
        );
        rig.hub.continue_startup();
        assert!(!rig.hub.startup_blocking);
        // After startup, an error with no id is the window's again.
        rig.hub.apply_events(vec![Event::Error {
            request_id: None,
            code: ErrorCode::Backend,
            message: "later".into(),
        }]);
        assert_eq!(rig.hub.last_error, "later");
        assert_eq!(rig.hub.startup_errors.len(), 1);
        rig.finish();
    }

    #[test]
    fn a_failed_step_shows_its_reason_and_show_log_asks_the_core() {
        let mut rig = rig(FakeBackend::demo_static, None);
        let connect = |failure| Event::StartupState {
            request_id: None,
            account: None,
            state: StartupState::Connect,
            elapsed_ms: 12_000,
            failure,
        };
        rig.hub.apply_events(vec![connect(None)]);
        assert!(!rig.hub.startup_blocking);
        rig.hub
            .apply_events(vec![connect(Some(lunfa_core::api::StartupFailure {
                code: ErrorCode::Backend,
                account: Some(Rig::account()),
                reason: "no network".into(),
            }))]);
        assert!(rig.hub.startup_failed);
        assert!(!rig.hub.startup_blocking, "the chats stay on screen");
        assert_eq!(rig.hub.connection, "failed");
        assert_eq!(
            rig.hub.startup_errors,
            [format!("Account {}: no network", Rig::account())]
        );
        assert_eq!(rig.hub.startup_step_ms[3], 12_000);
        // Retry: the step starts over, with no failure.
        rig.hub.apply_events(vec![connect(None)]);
        assert!(!rig.hub.startup_failed);
        assert!(rig.hub.startup_errors.is_empty());
        // Show log: the core answers with this run's lines (none kept in tests).
        rig.hub.show_log();
        rig.settle();
        assert!(!rig.hub.startup_log.is_empty());
        rig.finish();
    }

    #[test]
    fn connecting_shows_in_the_header_until_ready() {
        // Nothing applied yet: the core's own startup events wait in the queue.
        let mut rig = rig(FakeBackend::demo_static, None);
        let push = |state| Event::StartupState {
            request_id: None,
            account: None,
            state,
            elapsed_ms: 0,
            failure: None,
        };
        rig.hub.apply_events(vec![push(StartupState::ShowCachedUi)]);
        assert!(!rig.hub.startup_blocking, "chats show from the database");
        assert_eq!(rig.hub.connection, "");
        rig.hub.apply_events(vec![push(StartupState::Connect)]);
        assert_eq!(rig.hub.connection, "connecting");
        rig.hub.apply_events(vec![push(StartupState::DrainQueue)]);
        assert_eq!(rig.hub.connection, "catching_up");
        rig.hub.apply_events(vec![push(StartupState::Ready)]);
        assert_eq!(rig.hub.connection, "");
        rig.finish();
    }

    #[test]
    fn keyboard_chat_navigation_follows_the_list_and_recent_chats() {
        let mut rig = Rig::demo();
        let order = rig.hub.chats.ids();
        assert!(order.len() >= 3);
        let at = |i: usize| order.get(i).unwrap().as_str().to_owned();
        // Alt+Down with nothing open opens the first chat, then walks down; Alt+Up back.
        rig.hub.open_adjacent_chat(1);
        assert_eq!(rig.hub.current_chat_id, at(0));
        rig.hub.open_adjacent_chat(1);
        rig.hub.open_adjacent_chat(1);
        assert_eq!(rig.hub.current_chat_id, at(2));
        rig.hub.open_adjacent_chat(-1);
        assert_eq!(rig.hub.current_chat_id, at(1));
        // Ctrl+Tab: back to the chat before (the third), and again further back.
        rig.hub.walk_recent_chats(false);
        assert_eq!(rig.hub.current_chat_id, at(2));
        rig.hub.walk_recent_chats(false);
        assert_eq!(rig.hub.current_chat_id, at(0), "a quick second press");
        // Esc's last layer closes the chat.
        rig.hub.close_chat();
        assert_eq!(rig.hub.current_chat_id, "");
        rig.settle();
        rig.finish();
    }

    #[test]
    fn type_to_search_filters_the_list_and_enter_opens_the_first() {
        let mut rig = Rig::demo();
        rig.hub.set_chat_filter("MAR".to_owned());
        assert_eq!(rig.models.chat_titles(), ["Martín"]);
        assert_eq!(rig.hub.chat_filter, "MAR");
        assert!(rig.hub.open_first_match());
        assert_eq!(rig.hub.current_chat_id, "chat-martin");
        rig.hub.set_chat_filter("nobody".to_owned());
        assert!(rig.models.chat_titles().is_empty());
        assert!(!rig.hub.open_first_match());
        rig.hub.set_chat_filter(String::new());
        assert_eq!(rig.models.chat_titles().len(), rig.hub.chats.len());
        rig.settle();
        rig.finish();
    }

    #[test]
    fn a_chat_reopens_where_it_was_left() {
        let mut rig = Rig::demo();
        rig.hub.open_chat("chat-ana".to_owned());
        rig.settle();
        rig.hub.set_scroll_anchor("chat-ana-0275".to_owned(), 12.0);
        rig.hub.open_chat("chat-martin".to_owned());
        rig.hub.set_scroll_anchor(String::new(), 0.0);
        rig.settle();
        rig.hub.open_chat("chat-ana".to_owned());
        assert_eq!(
            rig.hub.restore_scroll,
            Some((MessageId::try_from("chat-ana-0275").unwrap(), 12.0)),
            "waits for the page"
        );
        rig.settle();
        assert_eq!(rig.hub.restore_scroll, None, "used once the page arrived");
        // At the bottom: nothing to go back to.
        rig.hub.set_scroll_anchor(String::new(), 0.0);
        rig.hub.open_chat("chat-martin".to_owned());
        rig.hub.open_chat("chat-ana".to_owned());
        assert_eq!(rig.hub.restore_scroll, None);
        rig.settle();
        rig.finish();
    }

    #[test]
    fn shortcuts_change_from_the_settings_screen_and_are_saved() {
        let mut rig = Rig::demo();
        let saved = Rc::new(RefCell::new(Vec::new()));
        let log = Rc::clone(&saved);
        rig.hub.on_settings_changed(Box::new(move |change| {
            if let Change::Shortcuts(overrides) = change {
                log.borrow_mut().push(overrides);
            }
        }));
        let (ctrl, shift) = (0x0400_0000, 0x0200_0000);
        let next = rig
            .hub
            .shortcut_ids
            .iter()
            .position(|id| id == "next_chat")
            .unwrap();
        // Ctrl held alone: still waiting.
        assert!(
            !rig.hub
                .press_shortcut_keys("next_chat".into(), 0x0100_0021, ctrl)
        );
        // A plain letter would type: refused, with why.
        assert!(rig.hub.press_shortcut_keys("next_chat".into(), 0x4b, shift));
        assert!(rig.hub.shortcut_note.contains("Ctrl or Alt"));
        assert!(saved.borrow().is_empty());
        // Ctrl+K: taken from search, which says so.
        assert!(rig.hub.press_shortcut_keys("next_chat".into(), 0x4b, ctrl));
        assert_eq!(rig.hub.shortcut_keys[next], "Ctrl+K");
        assert!(
            rig.hub.shortcut_note.contains("Search chats"),
            "{}",
            rig.hub.shortcut_note
        );
        assert_eq!(
            saved
                .borrow()
                .last()
                .unwrap()
                .get("next_chat")
                .map(String::as_str),
            Some("Ctrl+K")
        );
        rig.hub.turn_off_shortcut("close".into());
        assert_eq!(
            saved
                .borrow()
                .last()
                .unwrap()
                .get("close")
                .map(String::as_str),
            Some("")
        );
        rig.hub.reset_all_shortcuts();
        assert!(saved.borrow().last().unwrap().is_empty());
        assert_eq!(rig.hub.shortcut_keys, rig.hub.shortcut_defaults);
        rig.settle();
        rig.finish();
    }

    #[test]
    fn each_chat_keeps_its_draft() {
        let mut rig = Rig::demo();
        rig.hub.open_chat("chat-martin".to_owned());
        rig.hub.set_draft("hola, llev".to_owned(), 7);
        rig.hub.open_chat("chat-sofia".to_owned());
        // QML clears the field on a switch; that's no draft for the new chat.
        rig.hub.set_draft(String::new(), 0);
        rig.hub.open_chat("chat-martin".to_owned());
        assert_eq!(
            rig.hub
                .drafts
                .get(&ChatId::try_from("chat-martin").unwrap()),
            Some(&("hola, llev".to_owned(), 7))
        );
        assert!(
            !rig.hub
                .drafts
                .contains_key(&ChatId::try_from("chat-sofia").unwrap())
        );
        rig.settle();
        rig.finish();
    }

    #[test]
    fn pushed_messages_reach_only_the_open_chat() {
        let mut rig = Rig::demo();
        rig.hub.open_chat("chat-martin".to_owned());
        rig.settle();
        let incoming = |id: &str, chat: &str| Message {
            id: MessageId::try_from(id).unwrap(),
            chat: ChatId::try_from(chat).unwrap(),
            from_me: false,
            sender_name: Some("Martín".into()),
            text: "¿y?".into(),
            sent_at_ms: crate::format::tests::NOW,
            status: None,
            attachments: Vec::new(),
            extras: lunfa_core::MessageExtras::default(),
        };
        rig.hub.apply_events(vec![
            Event::MessageAdded {
                account: Rig::account(),
                message: incoming("x-1", "chat-martin"),
            },
            Event::MessageAdded {
                account: Rig::account(),
                message: incoming("x-2", DEMO_EXAMPLE_CHAT),
            },
        ]);
        assert_eq!(rig.models.message_count(), 6);
        assert_eq!(rig.models.newest().key, "x-1");
        rig.finish();
    }

    #[test]
    fn chat_updates_reorder_the_list_and_refresh_the_header() {
        let mut rig = Rig::demo();
        rig.hub.open_chat("chat-sofia".to_owned());
        rig.settle();
        rig.hub.apply_events(vec![Event::ChatUpdated {
            account: Rig::account(),
            chat: ChatSummary {
                id: ChatId::try_from("chat-sofia").unwrap(),
                kind: ChatKind::Direct,
                title: "Sofía R.".into(),
                last_message_preview: Some("¡Hola!".into()),
                last_activity_ms: crate::format::tests::NOW + 1,
                unread_count: 1,
                muted_until_ms: None,
                draft: None,
                scroll_anchor: None,
            },
        }]);
        assert_eq!(rig.models.chat_titles()[0], "Sofía R.");
        assert_eq!(rig.hub.current_chat_title, "Sofía R.");
        assert_eq!(rig.hub.current_chat_initials, "SR");
        rig.finish();
    }

    #[test]
    fn ping_records_a_round_trip_only_for_its_own_request() {
        let mut rig = rig(FakeBackend::new, None);
        rig.hub.ping();
        // Startup's steps arrive too, before or after the pong, as the core gets to them.
        let pong = std::iter::from_fn(|| rig.events.blocking_recv())
            .find(|event| matches!(event, Event::Pong { .. }))
            .expect("the core answers the ping");

        rig.hub.apply_events(vec![Event::Pong {
            request_id: RequestId(999),
        }]);
        assert_eq!(
            rig.hub.last_ping, "never",
            "a pong nobody asked for is ignored"
        );

        rig.hub.apply_events(vec![pong]);
        assert!(
            rig.hub.last_ping.starts_with("answered in "),
            "{}",
            rig.hub.last_ping
        );
        rig.finish();
    }

    #[test]
    fn a_stopped_core_shows_an_error_instead_of_panicking() {
        let mut rig = rig(FakeBackend::new, None);
        drop(rig.events);
        rig.core.shutdown().unwrap();
        rig.hub.ping();
        assert_eq!(rig.hub.last_error, "the core has stopped");
        assert!(rig.hub.pending.is_empty());
    }

    #[test]
    fn server_comes_from_info() {
        let mut rig = rig(FakeBackend::new, None);
        rig.hub.apply_events(vec![Event::Info {
            request_id: RequestId(1),
            core_version: "0".into(),
            api_version: 2,
            backend: "presage".into(),
            server: Some(lunfa_core::Server::Staging),
        }]);
        assert_eq!(rig.hub.server, "staging");
        rig.finish();
    }

    #[test]
    fn account_count_text_and_errors() {
        let mut rig = rig(FakeBackend::new, None);
        let accounts = vec![AccountSummary {
            id: AccountId::try_from("acc-1").unwrap(),
            name: None,
        }];
        rig.hub.apply_events(vec![Event::Accounts {
            request_id: RequestId(1),
            accounts,
        }]);
        assert_eq!(rig.hub.accounts, "1");
        // Once started: an error with no request id while starting belongs to the
        // startup screen instead (startup_steps_and_failures_reach_the_startup_screen).
        rig.hub.apply_events(vec![Event::StartupState {
            request_id: None,
            account: None,
            state: StartupState::Ready,
            elapsed_ms: 0,
            failure: None,
        }]);
        rig.hub.apply_events(vec![Event::Error {
            request_id: None,
            code: ErrorCode::Backend,
            message: "boom".into(),
        }]);
        assert_eq!(rig.hub.last_error, "boom");
        rig.finish();
    }

    fn from(id: &str, chat: &str, sender: &str, text: &str) -> Message {
        Message {
            sender_name: Some(sender.into()),
            text: text.into(),
            ..incoming(id, chat)
        }
    }

    #[test]
    fn nothing_notifies_before_the_queue_is_drained() {
        let mut rig = rig(FakeBackend::demo_static, None);
        // By hand, before the core's own events: the account is known, `ready` is not.
        rig.hub.apply_events(vec![Event::Accounts {
            request_id: RequestId(999),
            accounts: vec![AccountSummary {
                id: Rig::account(),
                name: None,
            }],
        }]);
        rig.arrive(from("n-1", "chat-martin", "Martín", "backlog"));
        assert_eq!(rig.take_notes(), Vec::new(), "still draining");
        rig.hub.apply_events(vec![Event::StartupState {
            request_id: None,
            state: StartupState::DrainQueue,
            account: None,
            elapsed_ms: 0,
            failure: None,
        }]);
        rig.arrive(from("n-2", "chat-martin", "Martín", "backlog"));
        assert_eq!(rig.take_notes(), Vec::new(), "still draining");
        rig.hub.apply_events(vec![Event::StartupState {
            request_id: None,
            state: StartupState::Ready,
            account: None,
            elapsed_ms: 0,
            failure: None,
        }]);
        rig.arrive(from("n-3", "chat-martin", "Martín", "¿venís?"));
        assert_eq!(rig.take_shown(), [("Martín".into(), "¿venís?".into())]);
        rig.finish();
    }

    #[test]
    fn a_reconnect_shows_in_the_header_and_its_backlog_does_not_notify() {
        let mut rig = rig(FakeBackend::demo_static, None);
        rig.hub.apply_events(vec![
            Event::Accounts {
                request_id: RequestId(999),
                accounts: vec![AccountSummary {
                    id: Rig::account(),
                    name: None,
                }],
            },
            Event::StartupState {
                request_id: None,
                state: StartupState::Ready,
                account: None,
                elapsed_ms: 0,
                failure: None,
            },
        ]);
        assert_eq!(rig.hub.connection, "");
        let connection = |state| Event::ConnectionState {
            request_id: None,
            account: Rig::account(),
            state,
        };
        rig.hub
            .apply_events(vec![connection(ConnectionState::Offline)]);
        assert_eq!(rig.hub.connection, "offline");
        rig.hub
            .apply_events(vec![connection(ConnectionState::Connecting)]);
        assert_eq!(rig.hub.connection, "connecting");
        rig.hub
            .apply_events(vec![connection(ConnectionState::CatchingUp)]);
        assert_eq!(rig.hub.connection, "catching_up");
        rig.arrive(from("r-1", "chat-martin", "Martín", "backlog"));
        assert_eq!(rig.take_notes(), Vec::new(), "the reconnect's backlog");
        rig.hub
            .apply_events(vec![connection(ConnectionState::Connected)]);
        assert_eq!(rig.hub.connection, "");
        rig.arrive(from("r-2", "chat-martin", "Martín", "¿venís?"));
        assert_eq!(rig.take_shown(), [("Martín".into(), "¿venís?".into())]);
        // Another account's connection isn't this window's.
        rig.hub.apply_events(vec![Event::ConnectionState {
            request_id: None,
            account: AccountId::try_from("someone-else").unwrap(),
            state: ConnectionState::Offline,
        }]);
        assert_eq!(rig.hub.connection, "");
        rig.finish();
    }

    #[test]
    fn messages_notify_unless_ours_or_on_screen() {
        let mut rig = Rig::demo();
        assert!(rig.hub.notifications.live(), "the demo core reported ready");
        rig.hub.open_chat("chat-martin".to_owned());
        rig.settle();
        rig.take_notes();

        // Ours (sent from the phone, say): never.
        let mine = Message {
            from_me: true,
            sender_name: None,
            ..incoming("n-1", "group-asado")
        };
        rig.arrive(mine);
        assert_eq!(rig.take_notes(), Vec::new());

        // The open chat while it's on screen: no; scrolled up or the window inactive: yes.
        rig.hub.set_viewing(true);
        rig.arrive(from("n-2", "chat-martin", "Martín", "uno"));
        assert_eq!(rig.take_shown(), Vec::<(String, String)>::new());
        rig.hub.set_viewing(false);
        rig.arrive(from("n-3", "chat-martin", "Martín", "dos"));
        assert_eq!(rig.take_shown(), [("Martín".into(), "dos".into())]);

        // Another chat: yes, titled from the chat list, with the sender in groups.
        rig.hub.set_viewing(true);
        rig.arrive(from("n-4", "group-asado", "Lucía", "Llevo el vino"));
        assert_eq!(
            rig.take_shown(),
            [("Asado del domingo".into(), "Lucía: Llevo el vino".into())]
        );
        rig.finish();
    }

    #[test]
    fn reading_the_chat_closes_its_notification() {
        let mut rig = Rig::demo();
        rig.arrive(from("n-1", "chat-martin", "Martín", "uno"));
        rig.arrive(from("n-2", "chat-martin", "Martín", "dos"));
        assert_eq!(
            rig.take_shown(),
            [
                ("Martín".into(), "uno".into()),
                ("Martín (2)".into(), "dos".into())
            ]
        );
        // Read here: open it on screen; the core marks it read and sends unread 0.
        rig.hub.set_viewing(true);
        rig.hub.open_chat("chat-martin".to_owned());
        rig.settle();
        assert_eq!(rig.badge("chat-martin"), (0, String::new()));
        let martin = ChatId::try_from("chat-martin").unwrap();
        assert_eq!(
            rig.take_notes(),
            [NotifyOp::Close(Group::Chat(Rig::account(), martin))]
        );
        rig.finish();
    }

    #[test]
    fn clicking_a_notification_opens_its_chat_and_restarts_the_count() {
        let mut rig = Rig::demo();
        rig.arrive(from("n-1", "group-asado", "Lucía", "uno"));
        let asado = Group::Chat(Rig::account(), ChatId::try_from("group-asado").unwrap());
        rig.take_notes();
        rig.hub.notification_activated(&asado);
        assert_eq!(rig.hub.current_chat_title, "Asado del domingo");
        assert_eq!(rig.take_notes(), [NotifyOp::Close(asado.clone())]);
        rig.settle();
        rig.take_notes();
        rig.arrive(from("n-2", "group-asado", "Lucía", "dos"));
        assert_eq!(
            rig.take_shown(),
            [("Asado del domingo".into(), "Lucía: dos".into())],
            "not (2): the clicked one is gone"
        );
        rig.finish();
    }

    #[test]
    fn the_privacy_level_changes_the_text_and_is_saved() {
        let mut rig = Rig::demo();
        let saved = Rc::new(RefCell::new(Vec::new()));
        let log = Rc::clone(&saved);
        rig.hub.on_settings_changed(Box::new(move |change| {
            if let Change::Prefs(p) = change {
                log.borrow_mut().push(p.privacy);
            }
        }));
        assert_eq!(rig.hub.notification_privacy, "name_and_message");
        rig.arrive(from("n-1", "chat-martin", "Martín", "secreto"));
        rig.take_notes();

        rig.hub.set_notification_privacy("name_only".into());
        assert_eq!(rig.hub.notification_privacy, "name_only");
        let martin = ChatId::try_from("chat-martin").unwrap();
        assert_eq!(
            rig.take_notes(),
            [NotifyOp::Close(Group::Chat(Rig::account(), martin))],
            "the old text goes"
        );
        rig.arrive(from("n-2", "chat-martin", "Martín", "secreto"));
        assert_eq!(rig.take_shown(), [("Martín".into(), "New message".into())]);

        rig.hub.set_notification_privacy("nothing".into());
        rig.take_notes();
        rig.arrive(from("n-3", "chat-martin", "Martín", "secreto"));
        assert_eq!(rig.take_shown(), [("Lunfa".into(), "New message".into())]);

        rig.hub.set_notification_privacy("loud".into());
        rig.hub.set_notification_privacy("nothing".into());
        assert_eq!(rig.hub.notification_privacy, "nothing");
        assert_eq!(
            *saved.borrow(),
            [Privacy::NameOnly, Privacy::Nothing],
            "saved once per real change"
        );
        rig.finish();
    }

    #[test]
    fn notifications_can_be_turned_off_and_the_switches_are_saved() {
        let mut rig = Rig::demo();
        let saved = Rc::new(RefCell::new(Vec::new()));
        let log = Rc::clone(&saved);
        rig.hub.on_settings_changed(Box::new(move |change| {
            if let Change::Prefs(p) = change {
                log.borrow_mut().push(p);
            }
        }));
        assert!(rig.hub.notifications_enabled);
        assert!(
            !rig.hub.draw_attention,
            "off by default, as in Signal Desktop"
        );
        rig.arrive(from("n-1", "chat-martin", "Martín", "uno"));
        rig.take_notes();

        rig.hub.set_notifications_enabled(false);
        rig.hub.set_notifications_enabled(false);
        assert!(!rig.hub.notifications_enabled);
        let martin = ChatId::try_from("chat-martin").unwrap();
        assert_eq!(
            rig.take_notes(),
            [NotifyOp::Close(Group::Chat(Rig::account(), martin))],
            "what was shown goes"
        );
        rig.arrive(from("n-2", "chat-martin", "Martín", "dos"));
        assert_eq!(rig.take_notes(), [], "nothing new shows");

        rig.hub.set_draw_attention(true);
        rig.arrive(from("n-2b", "chat-martin", "Martín", "dos y medio"));
        assert_eq!(
            rig.take_notes(),
            [],
            "attention alone shows no notification"
        );
        rig.hub.set_notifications_enabled(true);
        rig.arrive(from("n-3", "chat-martin", "Martín", "tres"));
        assert_eq!(rig.take_shown(), [("Martín".into(), "tres".into())]);
        let on = Prefs {
            draw_attention: true,
            ..Prefs::default()
        };
        assert_eq!(
            *saved.borrow(),
            [
                Prefs {
                    enabled: false,
                    ..Prefs::default()
                },
                Prefs {
                    enabled: false,
                    ..on
                },
                on
            ],
            "saved once per real change"
        );
        rig.finish();
    }

    #[test]
    fn the_unread_total_follows_the_chat_list() {
        let mut rig = Rig::demo();
        let sum: i32 = rig.models.chats.borrow().iter().map(|r| r.unread).sum();
        assert!(sum > 0);
        assert_eq!(rig.hub.unread_total, sum);
        rig.hub.set_viewing(true);
        rig.hub.open_chat("chat-martin".to_owned());
        rig.settle();
        assert_eq!(rig.hub.unread_total, sum - 2, "Martín's 2 were read");
        let total = u32::try_from(sum - 2).unwrap();
        assert_eq!(rig.hub.tray_icon, crate::tray::icon_file(total));
        rig.finish();
    }

    #[test]
    fn the_badge_can_count_chats_and_the_choice_is_saved() {
        let mut rig = Rig::demo();
        let saved = Rc::new(RefCell::new(Vec::new()));
        let log = Rc::clone(&saved);
        rig.hub.on_settings_changed(Box::new(move |change| {
            if let Change::Prefs(p) = change {
                log.borrow_mut().push(p.badge);
            }
        }));
        assert_eq!(rig.hub.badge_count, "messages", "Signal Desktop's default");
        let rows = rig.models.chats.borrow().clone();
        let messages: i32 = rows.iter().map(|r| r.unread).sum();
        let chats = i32::try_from(rows.iter().filter(|r| r.unread > 0).count()).unwrap();
        assert!(messages > chats, "the demo has a chat with several unread");
        rig.hub.set_badge_count("chats".into());
        assert_eq!(rig.hub.badge_count, "chats");
        assert_eq!(rig.hub.unread_total, chats);
        assert_eq!(
            rig.hub.tray_icon,
            crate::tray::icon_file(u32::try_from(chats).unwrap())
        );
        rig.hub.set_badge_count("muted".into());
        rig.hub.set_badge_count("chats".into());
        rig.hub.set_badge_count("messages".into());
        assert_eq!(rig.hub.unread_total, messages);
        assert_eq!(
            *saved.borrow(),
            [BadgeCount::Chats, BadgeCount::Messages],
            "saved once per real change"
        );
        rig.finish();
    }

    #[test]
    fn the_sound_switch_reaches_the_notifications_and_is_saved() {
        let mut rig = Rig::demo();
        let saved = Rc::new(RefCell::new(Vec::new()));
        let log = Rc::clone(&saved);
        rig.hub.on_settings_changed(Box::new(move |change| {
            if let Change::Prefs(p) = change {
                log.borrow_mut().push(p.sound);
            }
        }));
        assert!(!rig.hub.notification_sound, "off, as in Signal Desktop");
        assert!(
            !rig.hub.sound_available,
            "the test notifier can't play sounds"
        );
        let sounds = |rig: &Rig| -> Vec<bool> {
            rig.take_notes()
                .into_iter()
                .filter_map(|op| match op {
                    NotifyOp::Show(t) => Some(t.sound),
                    NotifyOp::Close(_) => None,
                })
                .collect()
        };
        rig.arrive(from("n-1", "chat-martin", "Martín", "uno"));
        assert_eq!(sounds(&rig), [false]);
        rig.hub.set_notification_sound(true);
        rig.hub.set_notification_sound(true);
        rig.arrive(from("n-2", "chat-martin", "Martín", "dos"));
        assert_eq!(sounds(&rig), [true]);
        assert_eq!(*saved.borrow(), [true]);
        rig.finish();
    }

    // ---------------------------------------------------------------- attachments (#33)

    /// The demo's attachment chat, open, its messages loaded.
    fn sofia() -> Rig {
        let mut rig = Rig::demo();
        rig.hub.open_chat(DEMO_ATTACHMENT_CHAT.to_owned());
        rig.settle();
        rig
    }

    /// The demo answers a first load after 400 ms.
    const FIRST_LOAD: Duration = Duration::from_millis(700);

    fn attachment_requests(rig: &Rig) -> usize {
        rig.hub
            .pending
            .values()
            .filter(|p| matches!(p, Pending::Attachment { .. }))
            .count()
    }

    #[test]
    fn rows_describe_their_attachments() {
        let rig = sofia();
        let rows = rig.models.messages.borrow().clone();
        let with = |key: &str| rows.iter().find(|r| r.key == key).cloned().unwrap();
        let first: serde_json::Value =
            serde_json::from_str(&with(DEMO_ATTACHMENT_MESSAGE).attachments).unwrap();
        assert_eq!(first["album"]["tiles"][0]["key"], DEMO_ATTACHMENT);
        assert!(
            rows.iter().any(|r| r.attachments.is_empty()),
            "a text message has none"
        );
        assert!(
            rows.iter()
                .any(|r| r.attachments.contains("receta-empanadas.txt"))
        );
        assert!(rows.iter().any(|r| r.attachments.contains("\"voice\"")));
        rig.finish();
    }

    #[test]
    fn the_sound_switch_shows_only_with_a_notifier_that_controls_sound() {
        #[derive(Debug)]
        struct Loud;
        impl Notifier for Loud {
            fn apply(&self, _ops: Vec<NotifyOp>) {}
            fn controls_sound(&self) -> bool {
                true
            }
        }
        let mut rig = Rig::demo();
        rig.hub.set_notifier(Box::new(Loud));
        assert!(rig.hub.sound_available);
        rig.hub.set_notifier(Box::new(NoNotifier));
        assert!(!rig.hub.sound_available);
        rig.finish();
    }

    #[test]
    fn a_thumbnail_is_asked_for_once_and_then_comes_from_memory() {
        let mut rig = sofia();
        let (m, a) = (
            DEMO_ATTACHMENT_MESSAGE.to_owned(),
            DEMO_ATTACHMENT.to_owned(),
        );
        assert_eq!(rig.hub.attachment_thumbnail(m.clone(), a.clone()), "");
        assert_eq!(rig.hub.attachment_thumbnail(m.clone(), a.clone()), "");
        assert_eq!(
            attachment_requests(&rig),
            1,
            "one request, however often QML asks"
        );
        rig.pump_for(FIRST_LOAD);
        let url = rig.hub.attachment_thumbnail(m.clone(), a.clone());
        assert!(
            url.starts_with("data:image/png;base64,iVBORw0KGgo"),
            "{}",
            url.chars().take(40).collect::<String>()
        );
        assert_eq!(attachment_requests(&rig), 0, "answered from memory");
        assert_eq!(rig.hub.attachment_problem(m, a), "");
        rig.finish();
    }

    #[test]
    fn only_pictures_of_loaded_messages_are_asked_for() {
        let mut rig = sofia();
        let rows = rig.models.messages.borrow().clone();
        let file = rows
            .iter()
            .find(|r| r.attachments.contains("receta"))
            .unwrap()
            .key
            .clone();
        assert_eq!(
            rig.hub
                .attachment_thumbnail(file, "sofia-receta".to_owned()),
            ""
        );
        assert_eq!(
            rig.hub
                .attachment_thumbnail("not-loaded".to_owned(), DEMO_ATTACHMENT.to_owned()),
            ""
        );
        assert_eq!(
            rig.hub
                .attachment_thumbnail(DEMO_ATTACHMENT_MESSAGE.to_owned(), "nope".to_owned()),
            ""
        );
        assert_eq!(attachment_requests(&rig), 0);
        rig.finish();
    }

    #[test]
    fn a_failed_thumbnail_says_so_quietly_and_waits_for_a_retry() {
        let mut rig = sofia();
        // The demo's panorama fails its first fetch: it is in the newest message.
        let m = rig.models.newest().key;
        let a = String::from("sofia-panorama");
        assert_eq!(rig.hub.attachment_thumbnail(m.clone(), a.clone()), "");
        rig.pump_for(FIRST_LOAD);
        assert_eq!(
            rig.hub.attachment_problem(m.clone(), a.clone()),
            "Couldn't load"
        );
        assert!(
            rig.hub.last_error.is_empty(),
            "the tile says it, not the error bar"
        );
        assert_eq!(rig.hub.attachment_thumbnail(m.clone(), a.clone()), "");
        assert_eq!(attachment_requests(&rig), 0, "no retry until asked");
        rig.hub.retry_attachment(m.clone(), a.clone());
        assert_eq!(rig.hub.attachment_problem(m.clone(), a.clone()), "");
        rig.pump_for(FIRST_LOAD);
        assert!(
            rig.hub
                .attachment_thumbnail(m, a)
                .starts_with("data:image/png")
        );
        rig.finish();
    }

    #[test]
    fn the_viewer_shows_the_thumbnail_then_the_whole_picture() {
        let mut rig = sofia();
        let (m, a) = (
            DEMO_ATTACHMENT_MESSAGE.to_owned(),
            DEMO_ATTACHMENT.to_owned(),
        );
        let _ = rig.hub.attachment_thumbnail(m.clone(), a.clone());
        rig.pump_for(FIRST_LOAD);
        rig.hub.open_picture(m.clone(), a.clone());
        assert!(rig.hub.viewer_open);
        assert!(
            rig.hub.viewer_preview.starts_with("data:image/png"),
            "the thumbnail at once"
        );
        assert!(rig.hub.viewer_source.is_empty());
        assert_eq!((rig.hub.viewer_width, rig.hub.viewer_height), (480, 320));
        assert!(rig.hub.viewer_color.starts_with('#'));
        rig.pump_for(FIRST_LOAD);
        assert!(rig.hub.viewer_source.starts_with("data:image/png"));
        assert!(
            rig.hub.viewer_source.len() > rig.hub.viewer_preview.len(),
            "the whole picture is bigger than its thumbnail"
        );
        rig.hub.close_viewer();
        assert!(!rig.hub.viewer_open);
        assert!(rig.hub.viewer_source.is_empty() && rig.hub.viewer_preview.is_empty());
        rig.finish();
    }

    #[test]
    fn a_late_picture_for_a_closed_viewer_is_dropped() {
        let mut rig = sofia();
        rig.hub.open_picture(
            DEMO_ATTACHMENT_MESSAGE.to_owned(),
            DEMO_ATTACHMENT.to_owned(),
        );
        rig.hub.close_viewer();
        rig.pump_for(FIRST_LOAD);
        assert!(!rig.hub.viewer_open);
        assert!(rig.hub.viewer_source.is_empty());
        rig.finish();
    }

    #[test]
    fn switching_chats_closes_the_viewer() {
        let mut rig = sofia();
        rig.hub.open_picture(
            DEMO_ATTACHMENT_MESSAGE.to_owned(),
            DEMO_ATTACHMENT.to_owned(),
        );
        assert!(rig.hub.viewer_open);
        rig.hub.open_chat(DEMO_EXAMPLE_CHAT.to_owned());
        assert!(!rig.hub.viewer_open);
        rig.settle();
        rig.finish();
    }

    #[test]
    fn a_failed_whole_picture_shows_in_the_viewer() {
        let mut rig = sofia();
        let m = rig.models.newest().key;
        rig.hub.open_picture(m, "sofia-panorama".to_owned());
        rig.pump_for(FIRST_LOAD);
        assert!(rig.hub.viewer_open);
        assert_eq!(rig.hub.viewer_problem, "Couldn't load");
        assert!(rig.hub.last_error.is_empty());
        rig.finish();
    }

    /// Decrypted attachments never touch the disk (SPEC.md, Storage and secrets): the
    /// code that handles them in this crate has no file I/O at all.
    #[test]
    fn attachment_code_writes_no_files() {
        for (name, source) in [
            ("attachments.rs", include_str!("attachments.rs")),
            ("hub.rs", include_str!("hub.rs")),
        ] {
            for banned in [
                "std::fs",
                "fs::write",
                "File::create",
                "tempfile::",
                "OpenOptions",
            ] {
                let code = source.split("#[cfg(test)]").next().unwrap_or_default();
                assert!(!code.contains(banned), "{name} uses {banned}");
            }
        }
    }

    // ---------------------------------------------------------------- several accounts

    fn second() -> AccountId {
        AccountId::try_from(DEMO_SECOND_ACCOUNT).unwrap()
    }

    fn two_accounts() -> Rig {
        let mut rig = rig(FakeBackend::demo_static_two_accounts, None);
        rig.hub.refresh();
        rig.settle();
        rig
    }

    fn account_list(rig: &Rig) -> Vec<serde_json::Value> {
        serde_json::from_str(&rig.hub.account_list).unwrap()
    }

    #[test]
    fn one_account_lists_one_entry_and_no_label() {
        let rig = Rig::demo();
        let list = account_list(&rig);
        assert_eq!(list.len(), 1, "QML shows the rail only from two");
        assert_eq!(list[0]["id"], DEMO_ACCOUNT);
        assert_eq!(list[0]["current"], true);
        assert_eq!(rig.hub.account_label(&Rig::account()), None);
        rig.finish();
    }

    #[test]
    fn every_account_s_unread_count_shows_and_the_tray_sums_them() {
        let rig = two_accounts();
        let list = account_list(&rig);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["current"], true, "the first is shown");
        assert_eq!(list[1]["label"], "Club", "the profile name (#109)");
        assert_eq!(list[1]["initials"], "C");
        assert_eq!(list[1]["unread"], 8);
        let first: i64 = rig
            .models
            .chats
            .borrow()
            .iter()
            .map(|r| i64::from(r.unread))
            .sum();
        assert_eq!(list[0]["unread"], first);
        assert_eq!(i64::from(rig.hub.unread_total), first + 8);
        assert_eq!(rig.hub.current_account, DEMO_ACCOUNT);
        rig.finish();
    }

    #[test]
    fn switching_shows_the_other_account_s_chats_at_once_and_back() {
        let mut rig = two_accounts();
        rig.hub.open_chat("chat-martin".to_owned());
        rig.settle();
        let firsts = rig.models.chat_titles();
        rig.hub.switch_account(DEMO_SECOND_ACCOUNT.to_owned());
        assert_eq!(
            rig.models.chat_titles(),
            ["Fútbol de los sábados", "Lucas", "Note to Self"],
            "from what was already loaded, before any answer"
        );
        assert_eq!(rig.models.message_count(), 0, "no chat open");
        assert!(rig.hub.current_chat_id.is_empty());
        assert_eq!(rig.hub.current_account, DEMO_SECOND_ACCOUNT);
        rig.settle();
        rig.hub.open_chat("two-lucas".to_owned());
        rig.settle();
        assert!(rig.models.message_count() > 0);
        rig.hub.switch_account(DEMO_ACCOUNT.to_owned());
        assert_eq!(rig.models.chat_titles(), firsts);
        rig.hub.switch_account("nobody".to_owned());
        assert_eq!(
            rig.hub.current_account, DEMO_ACCOUNT,
            "unknown ids are ignored"
        );
        rig.settle();
        rig.finish();
    }

    #[test]
    fn a_message_to_the_other_account_notifies_and_its_click_switches_there() {
        let mut rig = two_accounts();
        rig.take_notes();
        let shown_before = rig.models.chat_titles();
        rig.hub.apply_events(vec![Event::MessageAdded {
            account: second(),
            message: from("w-1", "two-lucas", "Lucas", "¿Y?"),
        }]);
        let notes = rig.take_notes();
        let [NotifyOp::Show(toast)] = notes.as_slice() else {
            panic!("one notification, got {notes:?}");
        };
        assert_eq!(toast.title, "Lucas · Club");
        assert_eq!(toast.body, "¿Y?");
        assert_eq!(
            rig.models.chat_titles(),
            shown_before,
            "the shown list is untouched"
        );
        rig.hub.notification_activated(&toast.group);
        assert_eq!(rig.hub.current_account, DEMO_SECOND_ACCOUNT);
        assert_eq!(rig.hub.current_chat_title, "Lucas");
        rig.settle();
        rig.finish();
    }

    #[test]
    fn the_other_account_s_reads_update_its_badge_and_close_its_notification() {
        let mut rig = two_accounts();
        rig.hub.apply_events(vec![Event::MessageAdded {
            account: second(),
            message: from("w-1", "two-lucas", "Lucas", "¿Y?"),
        }]);
        rig.take_notes();
        let mut lucas = rig
            .hub
            .others
            .get(&second())
            .and_then(|l| l.get(&ChatId::try_from("two-lucas").unwrap()))
            .cloned()
            .unwrap();
        lucas.unread_count = 0;
        rig.hub.apply_events(vec![Event::ChatUpdated {
            account: second(),
            chat: lucas,
        }]);
        assert_eq!(
            account_list(&rig)[1]["unread"],
            5,
            "only the group's 5 are left"
        );
        let notes = rig.take_notes();
        assert!(
            matches!(notes.as_slice(), [NotifyOp::Close(Group::Chat(a, c))] if *a == second() && c.as_str() == "two-lucas"),
            "{notes:?}"
        );
        rig.finish();
    }

    #[test]
    fn open_chat_finds_a_chat_in_any_account() {
        let mut rig = rig(FakeBackend::demo_static_two_accounts, Some("two-futbol"));
        rig.hub.refresh();
        rig.settle();
        assert_eq!(rig.hub.current_account, DEMO_SECOND_ACCOUNT);
        assert_eq!(rig.hub.current_chat_title, "Fútbol de los sábados");
        rig.finish();
    }
}
