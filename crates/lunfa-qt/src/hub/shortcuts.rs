//! Changing keyboard shortcuts from the settings screen.

use super::*;

pub(super) fn press_shortcut_keys(hub: &mut UiHub, id: String, key: i32, modifiers: i32) -> bool {
    match crate::shortcuts::key_text(key, modifiers) {
        Pressed::Modifier => false,
        Pressed::Refused(why) => {
            update!(hub.shortcut_note = why.to_owned(), shortcuts_changed);
            true
        }
        Pressed::Keys(keys) => {
            match hub.shortcuts.assign(&id, &keys) {
                Some(moved) => {
                    let note = UiHub::moved_note(&keys, &moved);
                    hub.shortcuts_edited(note);
                }
                None => tracing::warn!(id, "no such shortcut action"),
            }
            true
        }
    }
}

pub(super) fn turn_off_shortcut(hub: &mut UiHub, id: String) {
    if hub.shortcuts.turn_off(&id) {
        hub.shortcuts_edited(String::new());
    }
}

pub(super) fn reset_shortcut(hub: &mut UiHub, id: String) {
    let Some(moved) = hub.shortcuts.reset(&id) else {
        tracing::warn!(id, "no such shortcut action");
        return;
    };
    let keys = crate::shortcuts::ACTIONS
        .iter()
        .find(|a| a.id == id)
        .map(|a| a.keys.join(crate::shortcuts::KEYS_SEPARATOR))
        .unwrap_or_default();
    let note = UiHub::moved_note(&keys, &moved);
    hub.shortcuts_edited(note);
}

pub(super) fn reset_all_shortcuts(hub: &mut UiHub) {
    hub.shortcuts = Shortcuts::default();
    hub.shortcuts_edited(String::new());
}

pub(super) fn clear_shortcut_note(hub: &mut UiHub) {
    update!(hub.shortcut_note = String::new(), shortcuts_changed);
}

impl UiHub {
    /// Uses these shortcuts (the defaults with the person's overrides), before QML loads.
    pub(crate) fn set_shortcuts(&mut self, shortcuts: &Shortcuts) {
        self.shortcut_ids = shortcuts.ids();
        self.shortcut_labels = shortcuts.labels();
        self.shortcut_keys = shortcuts.keys();
        self.shortcuts = shortcuts.clone();
    }

    /// The shortcuts changed: tells QML, which rebinds them, and saves them.
    pub(super) fn shortcuts_edited(&mut self, note: String) {
        self.shortcut_keys = self.shortcuts.keys();
        self.shortcut_note = note;
        self.shortcuts_changed();
        (self.save_settings)(Change::Shortcuts(self.shortcuts.overrides()));
    }

    /// What the settings screen says after a change took keys from other actions.
    pub(super) fn moved_note(keys: &str, moved: &[&str]) -> String {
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
