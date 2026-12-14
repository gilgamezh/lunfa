//! The shortcut registry and chat navigation (#41, `SPEC.md` "The Telegram feel").
//!
//! - [`ACTIONS`] is the one list of keyboard actions: id, label and default keys. QML binds
//!   its `Shortcut`s from it and draws the cheat sheet from it; no key is hard-coded there.
//! - [`Shortcuts`] is that list with the person's overrides from `ui-settings.json`
//!   applied (`{"shortcuts": {"next_chat": "Ctrl+J"}}`; an empty string turns one off).
//! - [`Recent`] remembers the order chats were opened in, for Ctrl+Tab.
//!
//! Keys use Qt's portable text ("Ctrl+Tab", "Alt+Down"), which Qt maps to Cmd on macOS.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use lunfa_core::ChatId;

/// One keyboard action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Action {
    /// Stable, for overrides and for QML.
    pub(crate) id: &'static str,
    /// What the cheat sheet says it does.
    pub(crate) label: &'static str,
    /// The default keys, in Qt's portable text. The first is the one shown.
    pub(crate) keys: &'static [&'static str],
}

/// Every keyboard action, in cheat-sheet order.
pub(crate) const ACTIONS: &[Action] = &[
    Action {
        id: "next_chat",
        label: "Next chat in the list",
        keys: &["Alt+Down", "Ctrl+PgDown"],
    },
    Action {
        id: "previous_chat",
        label: "Previous chat in the list",
        keys: &["Alt+Up", "Ctrl+PgUp"],
    },
    Action {
        id: "recent_chat",
        label: "Back to the chat you had open before (again to go further back)",
        keys: &["Ctrl+Tab"],
    },
    Action {
        id: "recent_chat_forward",
        label: "Forward again through recent chats",
        keys: &["Ctrl+Shift+Tab", "Ctrl+Backtab"],
    },
    Action {
        id: "search",
        label: "Search chats (or just start typing)",
        keys: &["Ctrl+F", "Ctrl+K"],
    },
    Action {
        id: "close",
        label: "Close one layer: this list, an error, the search, then the chat",
        keys: &["Esc"],
    },
    Action {
        id: "shortcuts",
        label: "Show the keyboard shortcuts (also ? when not typing)",
        keys: &["Ctrl+/", "F1"],
    },
];

/// The longest key text an override may have.
const KEYS_MAX_CHARS: usize = 40;

/// The registry with the person's overrides applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Shortcuts {
    /// For each of [`ACTIONS`], in order, its keys; empty when turned off.
    keys: Vec<Vec<String>>,
}

impl Default for Shortcuts {
    fn default() -> Self {
        Self::with_overrides(&BTreeMap::new())
    }
}

impl Shortcuts {
    /// The defaults, with `overrides` (action id → keys) replacing an action's keys. An
    /// empty value turns the action off. Unknown ids and keys that can't be keys are
    /// ignored, with a warning, so a bad settings file never stops the window.
    pub(crate) fn with_overrides(overrides: &BTreeMap<String, String>) -> Self {
        for id in overrides.keys() {
            if !ACTIONS.iter().any(|a| a.id == id) {
                tracing::warn!(id, "unknown shortcut in the settings; ignoring it");
            }
        }
        let keys = ACTIONS
            .iter()
            .map(|action| match overrides.get(action.id) {
                Some(keys) if keys.trim().is_empty() => Vec::new(),
                Some(keys) if plausible_keys(keys) => vec![keys.trim().to_owned()],
                Some(_) => {
                    tracing::warn!(
                        id = action.id,
                        "a shortcut in the settings can't be keys; using the default"
                    );
                    defaults(action)
                }
                None => defaults(action),
            })
            .collect();
        Self { keys }
    }

    /// The action ids, in cheat-sheet order.
    pub(crate) fn ids(&self) -> Vec<String> {
        ACTIONS.iter().map(|a| a.id.to_owned()).collect()
    }

    /// The labels, in the same order.
    pub(crate) fn labels(&self) -> Vec<String> {
        ACTIONS.iter().map(|a| a.label.to_owned()).collect()
    }

    /// Each action's keys, joined with [`KEYS_SEPARATOR`]; "" for one turned off.
    pub(crate) fn keys(&self) -> Vec<String> {
        self.keys.iter().map(|k| k.join(KEYS_SEPARATOR)).collect()
    }

    /// One action's keys.
    #[cfg(test)]
    fn keys_of(&self, id: &str) -> Option<&[String]> {
        let index = ACTIONS.iter().position(|a| a.id == id)?;
        self.keys.get(index).map(Vec::as_slice)
    }
}

/// Between two key sequences of one action, as QML reads them. A comma alone can be a key
/// ("Ctrl+,"), a comma and a space can't.
pub(crate) const KEYS_SEPARATOR: &str = ", ";

fn defaults(action: &Action) -> Vec<String> {
    action.keys.iter().map(|k| (*k).to_owned()).collect()
}

/// Whether `keys` looks like Qt key text: short, one sequence, no empty part. Qt itself
/// ignores what it can't parse; this only keeps nonsense out of the cheat sheet.
fn plausible_keys(keys: &str) -> bool {
    let keys = keys.trim();
    !keys.is_empty()
        && keys.chars().count() <= KEYS_MAX_CHARS
        && !keys.contains(KEYS_SEPARATOR)
        && !keys.chars().any(char::is_control)
        // "Ctrl++" is Ctrl and the plus key; "Ctrl+" alone is nothing.
        && !(keys.ends_with('+') && !keys.ends_with("++"))
}

/// The chat `step` places away from `current` in `order` (the chat list's order),
/// stopping at either end; the first chat when none is open.
pub(crate) fn adjacent(order: &[ChatId], current: Option<&ChatId>, step: i32) -> Option<ChatId> {
    let Some(current) = current.and_then(|c| order.iter().position(|o| o == c)) else {
        return order.first().cloned();
    };
    let last = order.len().saturating_sub(1);
    let target = if step < 0 {
        current.saturating_sub(usize::try_from(step.unsigned_abs()).unwrap_or(usize::MAX))
    } else {
        current
            .saturating_add(usize::try_from(step).unwrap_or(usize::MAX))
            .min(last)
    };
    (target != current)
        .then(|| order.get(target).cloned())
        .flatten()
}

/// How long after one Ctrl+Tab the next one keeps walking back instead of starting over.
pub(crate) const WALK_WINDOW: Duration = Duration::from_millis(1500);
/// How many chats Ctrl+Tab remembers.
const RECENT_MAX: usize = 20;

/// The chats in the order they were opened, newest first, for Ctrl+Tab.
///
/// Like Alt+Tab: one press goes back to the chat before; presses in quick succession walk
/// further back, and the walk only reorders the list when it settles, so walking doesn't
/// shuffle what it walks through.
#[derive(Debug, Clone, Default)]
pub(crate) struct Recent {
    /// Newest first.
    chats: Vec<ChatId>,
    /// While walking: how far back, and when the last press was.
    walk: Option<(usize, Instant)>,
}

impl Recent {
    /// `chat` was opened, other than by walking.
    pub(crate) fn opened(&mut self, chat: &ChatId) {
        self.settle();
        self.chats.retain(|c| c != chat);
        self.chats.insert(0, chat.clone());
        self.chats.truncate(RECENT_MAX);
    }

    /// `chat` is gone from the list.
    pub(crate) fn forget(&mut self, keep: impl Fn(&ChatId) -> bool) {
        let before = self.chats.len();
        self.chats.retain(|c| keep(c));
        if self.chats.len() != before {
            // The walk's place may point elsewhere now: start over.
            self.walk = None;
        }
    }

    /// One press at `now`: back (`forward` false) or forward through the recent chats.
    /// Returns the chat to open, if there is one to go to.
    pub(crate) fn walk(&mut self, forward: bool, now: Instant) -> Option<ChatId> {
        if self.chats.len() < 2 {
            return None;
        }
        let at = match self.walk {
            Some((at, last)) if now.saturating_duration_since(last) <= WALK_WINDOW => at,
            // A new walk: settle the last one first, so the chat it ended on is newest.
            _ => {
                self.settle();
                0
            }
        };
        let last = self.chats.len().saturating_sub(1);
        let next = if forward {
            if at == 0 { last } else { at.saturating_sub(1) }
        } else if at >= last {
            0
        } else {
            at.saturating_add(1)
        };
        self.walk = Some((next, now));
        self.chats.get(next).cloned()
    }

    /// Ends a walk: the chat it stopped on becomes the newest.
    fn settle(&mut self) {
        if let Some((at, _)) = self.walk.take()
            && at < self.chats.len()
        {
            let chat = self.chats.remove(at);
            self.chats.insert(0, chat);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(s: &str) -> ChatId {
        ChatId::try_from(s).unwrap()
    }

    #[test]
    fn every_action_has_a_unique_id_and_keys() {
        let mut ids: Vec<_> = ACTIONS.iter().map(|a| a.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), ACTIONS.len());
        for action in ACTIONS {
            assert!(!action.keys.is_empty(), "{}", action.id);
            assert!(
                action.keys.iter().all(|k| plausible_keys(k)),
                "{}",
                action.id
            );
        }
        let s = Shortcuts::default();
        assert_eq!(s.ids().len(), s.keys().len());
        assert_eq!(s.keys_of("next_chat").unwrap(), ["Alt+Down", "Ctrl+PgDown"]);
    }

    #[test]
    fn overrides_replace_turn_off_or_are_ignored() {
        let overrides: BTreeMap<String, String> = [
            ("next_chat", "Ctrl+J"),
            ("close", ""),
            ("recent_chat", "Ctrl+"),
            ("no_such_action", "Ctrl+Q"),
        ]
        .into_iter()
        .map(|(a, b)| (a.to_owned(), b.to_owned()))
        .collect();
        let s = Shortcuts::with_overrides(&overrides);
        assert_eq!(s.keys_of("next_chat").unwrap(), ["Ctrl+J"]);
        assert!(s.keys_of("close").unwrap().is_empty(), "turned off");
        assert_eq!(
            s.keys_of("recent_chat").unwrap(),
            ["Ctrl+Tab"],
            "not keys: the default stays"
        );
        assert_eq!(s.ids().len(), ACTIONS.len(), "unknown ids add nothing");
        assert!(plausible_keys("Ctrl++"));
        assert!(!plausible_keys("Ctrl+J, Ctrl+K"));
    }

    #[test]
    fn adjacent_chats_stop_at_the_ends() {
        let order = [id("a"), id("b"), id("c")];
        assert_eq!(adjacent(&order, None, 1), Some(id("a")));
        assert_eq!(adjacent(&order, Some(&id("a")), 1), Some(id("b")));
        assert_eq!(adjacent(&order, Some(&id("b")), -1), Some(id("a")));
        assert_eq!(adjacent(&order, Some(&id("a")), -1), None);
        assert_eq!(adjacent(&order, Some(&id("c")), 1), None);
        assert_eq!(adjacent(&[], None, 1), None);
        assert_eq!(
            adjacent(&order, Some(&id("gone")), 1),
            Some(id("a")),
            "a chat not in the list counts as none"
        );
    }

    #[test]
    fn ctrl_tab_walks_back_then_settles() {
        let t = Instant::now();
        let later = |ms| t + Duration::from_millis(ms);
        let mut r = Recent::default();
        for chat in ["a", "b", "c"] {
            r.opened(&id(chat));
        }
        // Newest first: c, b, a.
        assert_eq!(r.walk(false, t), Some(id("b")), "the chat before");
        assert_eq!(
            r.walk(false, later(300)),
            Some(id("a")),
            "quick: further back"
        );
        assert_eq!(r.walk(false, later(600)), Some(id("c")), "wraps around");
        assert_eq!(r.walk(true, later(900)), Some(id("a")), "and forward");
        // A pause ends the walk on a: now a, c, b.
        assert_eq!(r.walk(false, later(5000)), Some(id("c")));
        // Opening a chat by other means ends a walk too.
        r.opened(&id("b"));
        assert_eq!(r.walk(false, later(5100)), Some(id("c")));
    }

    #[test]
    fn ctrl_tab_needs_two_chats() {
        let mut r = Recent::default();
        assert_eq!(r.walk(false, Instant::now()), None);
        r.opened(&id("a"));
        assert_eq!(r.walk(false, Instant::now()), None);
        r.opened(&id("b"));
        r.forget(|c| c != &id("a"));
        assert_eq!(r.walk(false, Instant::now()), None);
    }
}
