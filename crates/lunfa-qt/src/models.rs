//! The two list models QML draws: the chat list and the open chat's messages.
//!
//! The models are dumb mirrors. [`crate::chats::ChatList`] and
//! [`crate::timeline::Timeline`] (plain Rust, owned by the hub) decide what changes and
//! say it as [`ModelOp`]s; a model only applies them, one row at a time, because Qt
//! Bridges has no range inserts (research/qt-bridges-best-practices.md §4).
//!
//! The hub never touches a model directly. It posts the ops to the Qt event loop
//! ([`QtSink`]), so they run after the hub's own borrow has ended. A view reacting to a
//! model change (a delegate binding, `onContentYChanged`) may then call a hub slot
//! without a `RefCell` borrow conflict, which would abort the app (§6).

use qtbridge::{QListModelBase, QThreadHandle};

pub(crate) use chat_list_model::ChatListModel;
pub(crate) use message_list_model::MessageListModel;

use crate::chats::ChatRow;
use crate::timeline::MessageRow;

/// One change to a list model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ModelOp<T> {
    /// Replace every row.
    Reset(Vec<T>),
    /// Insert a row at this index (`len` appends).
    Insert(usize, T),
    /// Replace the row at this index.
    Set(usize, T),
    /// Remove the row at this index.
    Remove(usize),
}

/// Where the hub sends its model changes.
pub(crate) trait ModelSink: std::fmt::Debug {
    /// Changes for the chat list.
    fn chats(&self, ops: Vec<ModelOp<ChatRow>>);
    /// Changes for the open chat's messages.
    fn messages(&self, ops: Vec<ModelOp<MessageRow>>);
}

/// Posts model changes to the Qt event loop.
pub(crate) struct QtSink {
    pub(crate) chats: QThreadHandle<ChatListModel>,
    pub(crate) messages: QThreadHandle<MessageListModel>,
}

impl std::fmt::Debug for QtSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QtSink").finish_non_exhaustive()
    }
}

impl ModelSink for QtSink {
    fn chats(&self, ops: Vec<ModelOp<ChatRow>>) {
        if !ops.is_empty() {
            self.chats.invoke_mut(move |model| model.apply(ops));
        }
    }

    fn messages(&self, ops: Vec<ModelOp<MessageRow>>) {
        if !ops.is_empty() {
            self.messages.invoke_mut(move |model| model.apply(ops));
        }
    }
}

/// What a model needs so [`apply_ops`] can reset it: somewhere to stage the new rows.
trait Staged: QListModelBase {
    fn stage(&mut self, rows: Vec<Self::Item>);
}

/// Applies ops through the notifying [`QListModelBase`] methods. An op that does not fit
/// the model (a bad index) is logged and skipped: never a panic, never a desync.
fn apply_ops<M: Staged>(model: &mut M, ops: Vec<ModelOp<M::Item>>) {
    for op in ops {
        match op {
            ModelOp::Reset(rows) => {
                model.stage(rows);
                model.reset();
            }
            ModelOp::Insert(index, row) if index <= model.len() => model.insert(index, row),
            ModelOp::Set(index, row) if index < model.len() => {
                model.set(index, row);
            }
            ModelOp::Remove(index) if index < model.len() => {
                model.remove(index);
            }
            ModelOp::Insert(index, _) | ModelOp::Set(index, _) | ModelOp::Remove(index) => {
                tracing::error!(index, len = model.len(), "model op out of range, skipped");
            }
        }
    }
}

impl ChatListModel {
    /// Applies the hub's changes.
    pub(crate) fn apply(&mut self, ops: Vec<ModelOp<ChatRow>>) {
        apply_ops(self, ops);
    }
}

impl MessageListModel {
    /// Applies the hub's changes.
    pub(crate) fn apply(&mut self, ops: Vec<ModelOp<MessageRow>>) {
        apply_ops(self, ops);
    }
}

impl Staged for ChatListModel {
    fn stage(&mut self, rows: Vec<ChatRow>) {
        self.staged = rows;
    }
}

impl Staged for MessageListModel {
    fn stage(&mut self, rows: Vec<MessageRow>) {
        self.staged = rows;
    }
}

/// Both models implement every `*_unnotified` method [`apply_ops`] reaches; the defaults
/// panic.
macro_rules! row_model_impl {
    ($model:ident, $row:ty) => {
        impl QListModel for $model {
            type Item = $row;

            fn len(&self) -> usize {
                self.rows.len()
            }

            fn get(&self, index: usize) -> Option<&$row> {
                self.rows.get(index)
            }

            fn set_unnotified(&mut self, index: usize, value: $row) -> bool {
                match self.rows.get_mut(index) {
                    Some(row) => {
                        *row = value;
                        true
                    }
                    None => false,
                }
            }

            fn insert_unnotified(&mut self, index: usize, value: $row) {
                // apply_ops checked the index; clamp anyway rather than panic.
                let index = index.min(self.rows.len());
                self.rows.insert(index, value);
            }

            fn push_unnotified(&mut self, value: $row) {
                self.rows.push(value);
            }

            fn remove_unnotified(&mut self, index: usize) -> $row {
                if index < self.rows.len() {
                    self.rows.remove(index)
                } else {
                    <$row>::default()
                }
            }

            fn reset_unnotified(&mut self) {
                self.rows = std::mem::take(&mut self.staged);
            }
        }
    };
}

#[qtbridge::qobject(Base = QListModel, NoQmlElement)]
mod chat_list_model {
    use qtbridge::QListModel;

    use crate::chats::ChatRow;

    /// The chat list, most recent first.
    #[derive(Debug, Default)]
    pub(crate) struct ChatListModel {
        pub(in crate::models) rows: Vec<ChatRow>,
        pub(in crate::models) staged: Vec<ChatRow>,
    }

    row_model_impl!(ChatListModel, ChatRow);
}

#[qtbridge::qobject(Base = QListModel, NoQmlElement)]
mod message_list_model {
    use qtbridge::QListModel;

    use crate::timeline::MessageRow;

    /// The open chat's loaded messages, newest first (the view draws bottom to top).
    #[derive(Debug, Default)]
    pub(crate) struct MessageListModel {
        pub(in crate::models) rows: Vec<MessageRow>,
        pub(in crate::models) staged: Vec<MessageRow>,
    }

    row_model_impl!(MessageListModel, MessageRow);
}

#[cfg(test)]
mod tests {
    use super::*;
    use qtbridge::QListModel;

    fn row(id: &str) -> ChatRow {
        ChatRow {
            key: id.to_owned(),
            ..ChatRow::default()
        }
    }

    fn ids(model: &ChatListModel) -> Vec<String> {
        (0..model.len())
            .filter_map(|i| model.get(i))
            .map(|r| r.key.clone())
            .collect()
    }

    #[test]
    fn ops_apply_in_order_without_a_qt_app() {
        let mut model = ChatListModel::default();
        model.apply(vec![
            ModelOp::Reset(vec![row("a"), row("b")]),
            ModelOp::Insert(0, row("c")),
            ModelOp::Insert(3, row("d")),
            ModelOp::Remove(1),
            ModelOp::Set(0, row("e")),
        ]);
        assert_eq!(ids(&model), ["e", "b", "d"]);
    }

    #[test]
    fn bad_indexes_are_skipped_not_panics() {
        let mut model = ChatListModel::default();
        model.apply(vec![
            ModelOp::Insert(5, row("a")),
            ModelOp::Set(0, row("b")),
            ModelOp::Remove(0),
            ModelOp::Insert(0, row("c")),
        ]);
        assert_eq!(ids(&model), ["c"]);
    }

    #[test]
    fn the_message_model_takes_the_same_ops() {
        let mut model = MessageListModel::default();
        model.apply(vec![ModelOp::Reset(vec![MessageRow::default()])]);
        assert_eq!(model.len(), 1);
        model.apply(vec![ModelOp::Reset(Vec::new())]);
        assert_eq!(model.len(), 0);
    }
}
