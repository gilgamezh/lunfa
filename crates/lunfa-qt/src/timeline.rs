//! The open chat's messages: a window of them, and what each bubble shows.
//!
//! [`Timeline`] holds a window of at most [`WINDOW_MAX`] messages, **newest first**: the
//! view draws bottom to top, so a new message is an insert at row 0 and an older page is
//! a run of appends, which Qt Bridges does one row at a time without moving what is on
//! screen. Scrolling far up drops the newest rows; scrolling back down reloads them
//! (`at_latest` is false until then).
//!
//! A bubble's decoration (day header, sender name, grouping) depends only on the message
//! and the one just older than it, so a change touches at most two rows.

use lunfa_core::{ChatId, Message, MessageId, MessageStatus};
use qtbridge::QModelItem;

use crate::attachments;
use crate::format::{self, Clock};
use crate::models::ModelOp;

/// The most messages the model holds at once.
pub(crate) const WINDOW_MAX: usize = 1_000;
/// How the ids of local echoes start: messages shown before the core stored them
/// (`UiHub::send_text`). The core never makes such ids, so they never reach it.
pub(crate) const LOCAL_ID_PREFIX: &str = "local-";

/// Messages from one sender this close together share one group of bubbles.
const GROUP_GAP_MS: u64 = 5 * 60_000;

/// One message bubble, as QML draws it. Each field is a role.
#[derive(Debug, Clone, Default, PartialEq, Eq, QModelItem)]
pub(crate) struct MessageRow {
    /// The message id. (QML reserves `id`.)
    pub(crate) key: String,
    /// Ours (right side) or theirs.
    pub(crate) mine: bool,
    /// The sender's name; empty for ours.
    pub(crate) sender: String,
    pub(crate) text: String,
    /// `14:05`.
    pub(crate) time: String,
    /// For ours: `sending`, `sent`, `delivered`, `read` or `failed`. Empty for theirs.
    pub(crate) status: String,
    /// Draw the sender's name above the bubble (groups, first of a run).
    pub(crate) show_sender: bool,
    /// A day header to draw above this message, or empty.
    pub(crate) day: String,
    /// Same sender as the message above, close in time: draw them tight together.
    pub(crate) grouped: bool,
    /// Colour for the sender's name, an index into QML's `Theme.tints`.
    pub(crate) tint: i32,
    /// The attachments as JSON (`attachments::describe`), or empty when there are none.
    pub(crate) attachments: String,
}

fn status_name(status: Option<MessageStatus>) -> &'static str {
    match status {
        None => "",
        Some(MessageStatus::Sending) => "sending",
        Some(MessageStatus::Sent) => "sent",
        Some(MessageStatus::Delivered) => "delivered",
        Some(MessageStatus::Read) => "read",
        Some(MessageStatus::Failed) => "failed",
    }
}

fn same_author(a: &Message, b: &Message) -> bool {
    a.from_me == b.from_me && a.sender_name == b.sender_name
}

/// The row for `message`, given the message just older than it.
fn decorate(
    clock: &dyn Clock,
    group: bool,
    message: &Message,
    older: Option<&Message>,
) -> MessageRow {
    let new_day = older.is_none_or(|o| {
        format::day_of(clock, o.sent_at_ms) != format::day_of(clock, message.sent_at_ms)
    });
    let author_continues = older.is_some_and(|o| same_author(o, message));
    let close =
        older.is_some_and(|o| message.sent_at_ms.saturating_sub(o.sent_at_ms) <= GROUP_GAP_MS);
    let sender = message.sender_name.clone().unwrap_or_default();
    MessageRow {
        key: message.id.as_str().to_owned(),
        mine: message.from_me,
        show_sender: group && !message.from_me && (new_day || !author_continues),
        tint: format::tint(&sender),
        sender,
        text: message.text.clone(),
        time: format::message_time(clock, message.sent_at_ms),
        status: status_name(message.status).to_owned(),
        day: if new_day {
            format::day_label(clock, message.sent_at_ms)
        } else {
            String::new()
        },
        grouped: !new_day && author_continues && close,
        attachments: attachments::describe(&message.attachments),
    }
}

#[derive(Debug, Clone)]
struct Entry {
    message: Message,
    row: MessageRow,
}

/// The open chat's message window.
#[derive(Debug)]
pub(crate) struct Timeline {
    chat: Option<ChatId>,
    group: bool,
    /// Newest first; the rows match the model's.
    entries: Vec<Entry>,
    /// Older messages exist before the oldest one here.
    has_older: bool,
    /// The window reaches the newest message.
    at_latest: bool,
    window_max: usize,
}

impl Default for Timeline {
    fn default() -> Self {
        Self {
            chat: None,
            group: false,
            entries: Vec::new(),
            has_older: false,
            at_latest: true,
            window_max: WINDOW_MAX,
        }
    }
}

impl Timeline {
    /// The open chat.
    pub(crate) fn chat(&self) -> Option<&ChatId> {
        self.chat.as_ref()
    }

    /// Whether older messages can be loaded.
    pub(crate) fn has_older(&self) -> bool {
        self.has_older
    }

    /// Whether the newest message is in the window.
    pub(crate) fn at_latest(&self) -> bool {
        self.at_latest
    }

    /// A loaded message of the open chat.
    pub(crate) fn find(&self, id: &MessageId) -> Option<&Message> {
        self.entries
            .iter()
            .map(|e| &e.message)
            .find(|m| &m.id == id)
    }

    /// The oldest loaded message: the `before` for the next older page.
    pub(crate) fn oldest(&self) -> Option<&MessageId> {
        self.entries.last().map(|e| &e.message.id)
    }

    /// The newest message the core has stored (not a local echo), if the window reaches
    /// the newest messages.
    pub(crate) fn newest_stored(&self) -> Option<&Message> {
        if !self.at_latest {
            return None;
        }
        self.entries
            .iter()
            .map(|e| &e.message)
            .find(|m| !m.id.as_str().starts_with(LOCAL_ID_PREFIX))
    }

    /// Switches to `chat` (or to none), empty until its messages arrive.
    pub(crate) fn open(&mut self, chat: Option<ChatId>, group: bool) -> Vec<ModelOp<MessageRow>> {
        self.chat = chat;
        self.group = group;
        self.entries.clear();
        self.has_older = false;
        self.at_latest = true;
        vec![ModelOp::Reset(Vec::new())]
    }

    /// Shows the newest messages (oldest first, as the core sends them).
    pub(crate) fn show_latest(
        &mut self,
        clock: &dyn Clock,
        messages: Vec<Message>,
        has_more: bool,
    ) -> Vec<ModelOp<MessageRow>> {
        self.entries.clear();
        let mut older: Option<&Message> = None;
        let mut rows = Vec::with_capacity(messages.len());
        for message in &messages {
            rows.push(decorate(clock, self.group, message, older));
            older = Some(message);
        }
        self.entries = messages
            .into_iter()
            .zip(rows)
            .rev()
            .map(|(message, row)| Entry { message, row })
            .collect();
        self.has_older = has_more;
        self.at_latest = true;
        let mut ops = vec![ModelOp::Reset(
            self.entries.iter().map(|e| e.row.clone()).collect(),
        )];
        ops.extend(self.trim_newest());
        ops
    }

    /// Adds a page of older messages (oldest first) above the window.
    pub(crate) fn add_older(
        &mut self,
        clock: &dyn Clock,
        messages: Vec<Message>,
        has_more: bool,
    ) -> Vec<ModelOp<MessageRow>> {
        let previous_oldest = self.entries.len().checked_sub(1);
        for message in messages.into_iter().rev() {
            if self.position(&message.id).is_none() {
                self.entries.push(Entry {
                    row: MessageRow::default(),
                    message,
                });
            }
        }
        self.has_older = has_more;
        let mut ops = Vec::new();
        let first_new = previous_oldest.map_or(0, |i| i.saturating_add(1));
        // The old oldest row now has a message above it: its header may go.
        if let Some(index) = previous_oldest {
            ops.extend(self.redecorate(clock, index));
        }
        for index in first_new..self.entries.len() {
            let row = self.decorated(clock, index);
            if let Some(entry) = self.entries.get_mut(index) {
                entry.row = row.clone();
                ops.push(ModelOp::Insert(index, row));
            }
        }
        ops.extend(self.trim_newest());
        ops
    }

    /// Adds a message that just arrived or was just sent. Ignored if it belongs to another
    /// chat, or while the window does not reach the newest messages.
    pub(crate) fn add_newest(
        &mut self,
        clock: &dyn Clock,
        message: Message,
    ) -> Vec<ModelOp<MessageRow>> {
        if self.chat.as_ref() != Some(&message.chat) {
            return Vec::new();
        }
        if self.position(&message.id).is_some() {
            return self.update(clock, message);
        }
        if !self.at_latest {
            return Vec::new();
        }
        let older = self.entries.first().map(|e| &e.message);
        let row = decorate(clock, self.group, &message, older);
        self.entries.insert(
            0,
            Entry {
                message,
                row: row.clone(),
            },
        );
        vec![ModelOp::Insert(0, row)]
    }

    /// Shows a message's new state (status ticks, edits).
    pub(crate) fn update(
        &mut self,
        clock: &dyn Clock,
        message: Message,
    ) -> Vec<ModelOp<MessageRow>> {
        let Some(index) = self.position(&message.id) else {
            return Vec::new();
        };
        if let Some(entry) = self.entries.get_mut(index) {
            entry.message = message;
        }
        let mut ops = self.redecorate(clock, index);
        // The row below (newer) is decorated against this one.
        if let Some(newer) = index.checked_sub(1) {
            ops.extend(self.redecorate(clock, newer));
        }
        ops
    }

    /// Replaces a message we showed before the core stored it (a local echo) with the
    /// stored one. If the stored one is already here, the echo goes.
    pub(crate) fn replace(
        &mut self,
        clock: &dyn Clock,
        local: &MessageId,
        stored: Message,
    ) -> Vec<ModelOp<MessageRow>> {
        let Some(index) = self.position(local) else {
            return self.add_newest(clock, stored);
        };
        if self.position(&stored.id).is_some() {
            self.entries.remove(index);
            let mut ops = vec![ModelOp::Remove(index)];
            if let Some(newer) = index.checked_sub(1) {
                ops.extend(self.redecorate(clock, newer));
            }
            return ops;
        }
        if let Some(entry) = self.entries.get_mut(index) {
            entry.message = stored;
        }
        self.redecorate(clock, index)
    }

    /// Marks a local echo as failed.
    pub(crate) fn fail(
        &mut self,
        clock: &dyn Clock,
        local: &MessageId,
    ) -> Vec<ModelOp<MessageRow>> {
        let Some(index) = self.position(local) else {
            return Vec::new();
        };
        if let Some(entry) = self.entries.get_mut(index) {
            entry.message.status = Some(MessageStatus::Failed);
        }
        self.redecorate(clock, index)
    }

    /// Re-labels times and day headers ("Today" becomes "Yesterday" after midnight).
    pub(crate) fn relabel(&mut self, clock: &dyn Clock) -> Vec<ModelOp<MessageRow>> {
        (0..self.entries.len())
            .flat_map(|index| self.redecorate(clock, index))
            .collect()
    }

    fn position(&self, id: &MessageId) -> Option<usize> {
        self.entries.iter().position(|e| &e.message.id == id)
    }

    fn decorated(&self, clock: &dyn Clock, index: usize) -> MessageRow {
        let Some(entry) = self.entries.get(index) else {
            return MessageRow::default();
        };
        let older = index.checked_add(1).and_then(|i| self.entries.get(i));
        decorate(clock, self.group, &entry.message, older.map(|e| &e.message))
    }

    /// Recomputes one row; a `Set` if it changed.
    fn redecorate(&mut self, clock: &dyn Clock, index: usize) -> Vec<ModelOp<MessageRow>> {
        let row = self.decorated(clock, index);
        match self.entries.get_mut(index) {
            Some(entry) if entry.row != row => {
                entry.row = row.clone();
                vec![ModelOp::Set(index, row)]
            }
            _ => Vec::new(),
        }
    }

    /// Keeps the window at most `window_max` rows by dropping the newest.
    fn trim_newest(&mut self) -> Vec<ModelOp<MessageRow>> {
        let mut ops = Vec::new();
        while self.entries.len() > self.window_max {
            self.entries.remove(0);
            self.at_latest = false;
            ops.push(ModelOp::Remove(0));
        }
        ops
    }

    #[cfg(test)]
    pub(crate) fn rows(&self) -> Vec<MessageRow> {
        self.entries.iter().map(|e| e.row.clone()).collect()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::chats::tests::play;
    use crate::format::tests::{CLOCK, DAY, HOUR, NOW};

    const MIN: u64 = 60_000;

    pub(crate) fn msg(id: &str, sender: Option<&str>, at: u64) -> Message {
        Message {
            id: MessageId::try_from(id).unwrap(),
            chat: ChatId::try_from("chat-1").unwrap(),
            from_me: sender.is_none(),
            sender_name: sender.map(str::to_owned),
            text: format!("text of {id}"),
            sent_at_ms: at,
            status: sender.is_none().then_some(MessageStatus::Sent),
            attachments: Vec::new(),
            extras: lunfa_core::MessageExtras::default(),
        }
    }

    fn opened(group: bool) -> (Timeline, Vec<MessageRow>) {
        let mut t = Timeline::default();
        let mut model = Vec::new();
        play(
            &mut model,
            t.open(Some(ChatId::try_from("chat-1").unwrap()), group),
        );
        (t, model)
    }

    fn ids(rows: &[MessageRow]) -> Vec<&str> {
        rows.iter().map(|r| r.key.as_str()).collect()
    }

    /// `n` messages one minute apart ending at NOW, oldest first, ids m0..m{n-1}.
    fn history(n: u64) -> Vec<Message> {
        (0..n)
            .map(|i| msg(&format!("m{i}"), Some("Ana"), NOW - (n - i) * MIN))
            .collect()
    }

    #[test]
    fn latest_page_is_stored_newest_first_with_one_day_header() {
        let (mut t, mut model) = opened(false);
        play(&mut model, t.show_latest(&CLOCK, history(3), true));
        assert_eq!(ids(&model), ["m2", "m1", "m0"]);
        assert_eq!(
            model[2].day, "Today",
            "the oldest loaded row carries the header"
        );
        assert!(model[0].day.is_empty() && model[1].day.is_empty());
        assert!(model[0].grouped && model[1].grouped && !model[2].grouped);
        assert!(t.has_older());
        assert_eq!(t.oldest().map(MessageId::as_str), Some("m0"));
        assert_eq!(model, t.rows());
    }

    #[test]
    fn older_pages_append_and_fix_the_old_boundary_row() {
        let (mut t, mut model) = opened(false);
        let all = history(6);
        play(&mut model, t.show_latest(&CLOCK, all[3..].to_vec(), true));
        assert_eq!(model[2].day, "Today");
        let ops = t.add_older(&CLOCK, all[..3].to_vec(), false);
        // One Set (m3 loses its header), then three appends in order.
        assert!(
            matches!(ops.first(), Some(ModelOp::Set(2, r)) if r.day.is_empty()),
            "{ops:?}"
        );
        let inserts: Vec<usize> = ops
            .iter()
            .filter_map(|op| match op {
                ModelOp::Insert(i, _) => Some(*i),
                _ => None,
            })
            .collect();
        assert_eq!(inserts, [3, 4, 5], "appends only: nothing on screen moves");
        play(&mut model, ops);
        assert_eq!(ids(&model), ["m5", "m4", "m3", "m2", "m1", "m0"]);
        assert_eq!(model[5].day, "Today");
        assert!(!t.has_older());
        assert_eq!(model, t.rows());
    }

    #[test]
    fn three_hundred_messages_page_in_without_duplicates() {
        let (mut t, mut model) = opened(false);
        let all = history(300);
        play(&mut model, t.show_latest(&CLOCK, all[250..].to_vec(), true));
        let mut end: usize = 250;
        while t.has_older() {
            let start = end.saturating_sub(50);
            play(
                &mut model,
                t.add_older(&CLOCK, all[start..end].to_vec(), start > 0),
            );
            end = start;
        }
        assert_eq!(model.len(), 300);
        assert_eq!(model.first().map(|r| r.key.as_str()), Some("m299"));
        assert_eq!(model.last().map(|r| r.key.as_str()), Some("m0"));
        assert_eq!(model, t.rows());
        // A page that overlaps what is loaded adds nothing twice.
        play(&mut model, t.add_older(&CLOCK, all[..10].to_vec(), false));
        assert_eq!(model.len(), 300);
    }

    #[test]
    fn day_headers_and_sender_names_in_groups() {
        let (mut t, mut model) = opened(true);
        let page = vec![
            msg("a", Some("Lucía"), NOW - DAY - HOUR),
            msg("b", Some("Lucía"), NOW - 2 * HOUR),
            msg("c", Some("Lucía"), NOW - 2 * HOUR + MIN),
            msg("d", Some("Tomás"), NOW - 2 * HOUR + 2 * MIN),
            msg("e", None, NOW - HOUR),
        ];
        play(&mut model, t.show_latest(&CLOCK, page, false));
        let by_id = |id: &str| model.iter().find(|r| r.key == id).unwrap().clone();
        assert_eq!(by_id("a").day, "Yesterday");
        assert_eq!(by_id("b").day, "Today");
        assert!(by_id("b").show_sender, "a new day shows the name again");
        assert!(!by_id("c").show_sender && by_id("c").grouped);
        assert!(by_id("d").show_sender && !by_id("d").grouped);
        let mine = by_id("e");
        assert!(mine.mine && !mine.show_sender && mine.sender.is_empty());
        assert_eq!(mine.status, "sent");
    }

    #[test]
    fn direct_chats_never_show_sender_names() {
        let (mut t, mut model) = opened(false);
        play(&mut model, t.show_latest(&CLOCK, history(2), false));
        assert!(model.iter().all(|r| !r.show_sender));
    }

    #[test]
    fn new_messages_go_to_row_zero_and_updates_are_sets() {
        let (mut t, mut model) = opened(false);
        play(&mut model, t.show_latest(&CLOCK, history(2), false));
        let mut mine = msg("new", None, NOW);
        let ops = t.add_newest(&CLOCK, mine.clone());
        assert!(matches!(ops.as_slice(), [ModelOp::Insert(0, _)]));
        play(&mut model, ops);
        mine.status = Some(MessageStatus::Delivered);
        let ops = t.update(&CLOCK, mine.clone());
        assert!(
            matches!(ops.as_slice(), [ModelOp::Set(0, r)] if r.status == "delivered"),
            "{ops:?}"
        );
        play(&mut model, ops);
        // The same message again (say, pushed after its answer) is an update, not a copy.
        mine.status = Some(MessageStatus::Read);
        play(&mut model, t.add_newest(&CLOCK, mine));
        assert_eq!(ids(&model), ["new", "m1", "m0"]);
        assert_eq!(model[0].status, "read");
        assert_eq!(model, t.rows());
    }

    #[test]
    fn messages_for_other_chats_are_ignored() {
        let (mut t, _) = opened(false);
        let mut other = msg("x", Some("Ana"), NOW);
        other.chat = ChatId::try_from("chat-2").unwrap();
        assert!(t.add_newest(&CLOCK, other).is_empty());
        assert!(t.update(&CLOCK, msg("unknown", None, NOW)).is_empty());
    }

    #[test]
    fn a_local_echo_becomes_the_stored_message() {
        let (mut t, mut model) = opened(false);
        play(&mut model, t.show_latest(&CLOCK, history(1), false));
        let local = MessageId::try_from("local-1").unwrap();
        let mut echo = msg("local-1", None, NOW);
        echo.status = Some(MessageStatus::Sending);
        play(&mut model, t.add_newest(&CLOCK, echo));
        assert_eq!(model[0].status, "sending");
        let stored = msg("m-77", None, NOW);
        play(&mut model, t.replace(&CLOCK, &local, stored));
        assert_eq!(ids(&model), ["m-77", "m0"]);
        assert_eq!(model[0].status, "sent");
        assert_eq!(model, t.rows());
    }

    #[test]
    fn an_echo_whose_message_already_arrived_is_removed() {
        let (mut t, mut model) = opened(false);
        let local = MessageId::try_from("local-1").unwrap();
        play(&mut model, t.add_newest(&CLOCK, msg("local-1", None, NOW)));
        play(&mut model, t.add_newest(&CLOCK, msg("m-77", None, NOW)));
        play(
            &mut model,
            t.replace(&CLOCK, &local, msg("m-77", None, NOW)),
        );
        assert_eq!(ids(&model), ["m-77"]);
        assert_eq!(model, t.rows());
    }

    #[test]
    fn a_failed_send_is_marked() {
        let (mut t, mut model) = opened(false);
        let local = MessageId::try_from("local-1").unwrap();
        play(&mut model, t.add_newest(&CLOCK, msg("local-1", None, NOW)));
        play(&mut model, t.fail(&CLOCK, &local));
        assert_eq!(model[0].status, "failed");
    }

    #[test]
    fn the_window_drops_the_newest_and_stops_taking_new_messages() {
        let (mut t, mut model) = opened(false);
        t.window_max = 4;
        let all = history(6);
        play(&mut model, t.show_latest(&CLOCK, all[3..].to_vec(), true));
        play(&mut model, t.add_older(&CLOCK, all[..3].to_vec(), false));
        assert_eq!(ids(&model), ["m3", "m2", "m1", "m0"]);
        assert!(!t.at_latest());
        assert!(
            t.add_newest(&CLOCK, msg("late", Some("Ana"), NOW))
                .is_empty()
        );
        // Back at the bottom, the hub reloads the newest page.
        play(&mut model, t.show_latest(&CLOCK, all[3..].to_vec(), true));
        assert!(t.at_latest());
        assert_eq!(model, t.rows());
    }

    #[test]
    fn opening_another_chat_empties_the_view() {
        let (mut t, mut model) = opened(false);
        play(&mut model, t.show_latest(&CLOCK, history(2), true));
        play(
            &mut model,
            t.open(Some(ChatId::try_from("chat-2").unwrap()), true),
        );
        assert!(model.is_empty());
        assert!(!t.has_older());
        assert!(t.oldest().is_none());
    }

    #[test]
    fn relabel_after_midnight() {
        let (mut t, mut model) = opened(false);
        play(&mut model, t.show_latest(&CLOCK, history(1), false));
        let tomorrow = crate::format::tests::FixedClock {
            now_ms: NOW + DAY,
            ..CLOCK
        };
        play(&mut model, t.relabel(&tomorrow));
        assert_eq!(model[0].day, "Yesterday");
    }

    #[test]
    fn newest_stored_skips_local_echoes_and_needs_the_newest_page() {
        let mut timeline = Timeline::default();
        let _ = timeline.open(Some(ChatId::try_from("chat-1").unwrap()), false);
        assert!(timeline.newest_stored().is_none(), "nothing loaded");
        let _ = timeline.show_latest(
            &CLOCK,
            vec![
                msg("m-1", Some("Ana"), NOW - HOUR),
                msg("m-2", None, NOW - MIN),
            ],
            false,
        );
        assert_eq!(timeline.newest_stored().map(|m| m.id.as_str()), Some("m-2"));
        let mut echo = msg(&format!("{LOCAL_ID_PREFIX}1"), None, NOW);
        echo.status = Some(MessageStatus::Sending);
        let _ = timeline.add_newest(&CLOCK, echo);
        assert_eq!(
            timeline.newest_stored().map(|m| m.id.as_str()),
            Some("m-2"),
            "the echo is not stored yet"
        );
        timeline.at_latest = false;
        assert!(
            timeline.newest_stored().is_none(),
            "the newest are not loaded"
        );
    }

    #[test]
    fn an_attachment_state_change_redraws_its_row() {
        let (mut t, mut model) = opened(false);
        let mut m = msg("m0", Some("Ana"), NOW);
        m.attachments = vec![crate::attachments::tests::picture("p", Some(4), Some(3))];
        play(&mut model, t.show_latest(&CLOCK, vec![m.clone()], false));
        assert!(model[0].attachments.contains("not_downloaded"));
        assert!(t.find(&m.id).is_some());
        if let Some(a) = m.attachments.first_mut() {
            a.state = lunfa_core::AttachmentState::Ready;
        }
        let ops = t.update(&CLOCK, m);
        assert!(
            matches!(ops.as_slice(), [ModelOp::Set(0, r)] if r.attachments.contains("\"ready\"")),
            "{ops:?}"
        );
    }
}
